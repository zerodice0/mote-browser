use super::{Host, HostEvent};
use crate::dom::{
    Dom, Kind, MutKind, Mutation, NodeId, OBS_ALL, ShadowMode, SharedDom, UploadedFile,
    parse::{self, DocParser, Step},
    select::{SelError, SelectorCache},
    serialize,
    style::{Style, media_matches},
};
use html5ever::{LocalName, Namespace, Prefix, QualName, ns};
use rquickjs::{
    Array, ArrayBuffer, Ctx, Exception, FromJs, Function, IntoJs, Object, Persistent, Value, function::Opt,
    object::Property, qjs,
};
use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::{HashMap, HashSet},
    ffi::c_void,
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    rc::{Rc, Weak},
};

const VIEWPORT_WIDTH: f64 = 1280.0;
const ROW_HEIGHT: f64 = 20.0;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Id(Option<NodeId>);

impl<'js> FromJs<'js> for Id {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Self> {
        if value.is_null() || value.is_undefined() || value.as_number() == Some(0.0) {
            return Ok(Self(None));
        }
        let id = value.as_number().and_then(|number| {
            let integer = number as u32;
            (f64::from(integer) == number).then(|| NodeId::new(integer)).flatten()
        });
        id.map(|id| Self(Some(id))).ok_or_else(|| Exception::throw_type(ctx, "Expected a DOM node"))
    }
}

trait CheckArg {
    fn check_arg(&self, _: &Bindings, _: &Ctx<'_>) -> rquickjs::Result<()> {
        Ok(())
    }
}

impl CheckArg for Id {
    fn check_arg(&self, b: &Bindings, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
        if self.0.is_some_and(|id| !b.pinned.borrow().contains(&id)) {
            Err(Exception::throw_type(ctx, "Node does not belong to this realm"))
        } else {
            Ok(())
        }
    }
}

impl CheckArg for Ctx<'_> {}
impl CheckArg for Value<'_> {}
impl CheckArg for Array<'_> {}
impl CheckArg for Object<'_> {}
impl CheckArg for Text<'_> {}
impl CheckArg for bool {}
impl CheckArg for u32 {}
impl CheckArg for Opt<u8> {}

struct Text<'js> {
    bytes: rquickjs::CString<'js>,
    lossy: Option<String>,
}

impl Text<'_> {
    fn as_str(&self) -> &str {
        self.lossy.as_deref().unwrap_or_else(|| unsafe { std::str::from_utf8_unchecked(self.bytes.as_bytes()) })
    }
}

impl<'js> FromJs<'js> for Text<'js> {
    fn from_js(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Self> {
        let bytes = rquickjs::String::from_js(ctx, value)?.to_cstring()?;
        let lossy = match String::from_utf8_lossy(bytes.as_bytes()) {
            std::borrow::Cow::Borrowed(_) => None,
            std::borrow::Cow::Owned(text) => Some(text),
        };
        Ok(Self { bytes, lossy })
    }
}

#[derive(Default)]
struct Rects {
    version: u64,
    documents: HashSet<NodeId>,
    positions: HashMap<NodeId, f64>,
}

struct NodeBrands {
    put: Persistent<Function<'static>>,
    get: Persistent<Function<'static>>,
    document: Persistent<Function<'static>>,
}

type BrandScope = (*const RefCell<Dom>, *mut qjs::JSRuntime);

thread_local! {
    static NODE_BRANDS: RefCell<HashMap<BrandScope, Weak<NodeBrands>>> = RefCell::new(HashMap::new());
}

impl NodeBrands {
    fn scope(ctx: &Ctx<'_>, dom: &SharedDom) -> rquickjs::Result<Rc<Self>> {
        let key = (Rc::as_ptr(dom), unsafe { qjs::JS_GetRuntime(ctx.as_raw().as_ptr()) });
        if let Some(brands) = NODE_BRANDS.with_borrow(|map| map.get(&key).and_then(Weak::upgrade)) {
            return Ok(brands);
        }
        let pair: Array<'_> = ctx.eval("(() => { const map = new WeakMap(), get = map.get.bind(map), set = map.set.bind(map); \
            const docs = new Map(), lookup = docs.get.bind(docs), save = docs.set.bind(docs), erase = docs.delete.bind(docs); \
            const Ref = globalThis.WeakRef, Finalizer = globalThis.FinalizationRegistry; \
            const deref = Ref && Function.prototype.call.bind(Ref.prototype.deref); \
            const reaper = Ref && Finalizer && new Finalizer(erase), register = reaper && reaper.register.bind(reaper); \
            return [(node, doc, id) => { if (!get(node)) set(node, [doc,id]); \
              if (id === doc && register && !lookup(doc)) { save(doc, new Ref(node)); register(node, doc); } \
            }, get, id => { const ref = lookup(id); return ref ? deref(ref) ?? null : null; }]; })()")?;
        let brands = Rc::new(Self {
            put: Persistent::save(ctx, pair.get::<Function<'_>>(0)?),
            get: Persistent::save(ctx, pair.get::<Function<'_>>(1)?),
            document: Persistent::save(ctx, pair.get::<Function<'_>>(2)?),
        });
        NODE_BRANDS.with_borrow_mut(|map| {
            map.retain(|_, value| value.strong_count() != 0);
            map.insert(key, Rc::downgrade(&brands));
        });
        Ok(brands)
    }
}

pub(super) struct Bindings {
    dom: SharedDom,
    style: Rc<RefCell<Style>>,
    sel: Rc<RefCell<SelectorCache>>,
    doc: NodeId,
    pinned: RefCell<HashSet<NodeId>>,
    rects: RefCell<Rects>,
    brands: RefCell<Option<Rc<NodeBrands>>>,
    active: Cell<bool>,
    observing: Cell<Option<u8>>,
}

impl Bindings {
    pub(super) fn new(dom: SharedDom, style: Rc<RefCell<Style>>, sel: Rc<RefCell<SelectorCache>>, doc: NodeId) -> Self {
        Self {
            dom,
            style,
            sel,
            doc,
            pinned: RefCell::new(HashSet::new()),
            rects: RefCell::new(Rects::default()),
            brands: RefCell::new(None),
            active: Cell::new(true),
            observing: Cell::new(None),
        }
    }

    pub(super) fn pin_node(&self, id: Option<NodeId>) -> u32 {
        let Some(id) = id.filter(|_| self.active.get()) else { return 0 };
        let mut pinned = self.pinned.borrow_mut();
        if pinned.contains(&id) {
            return if self.dom.borrow().exists(id) { id.get() } else { 0 };
        }
        let mut dom = self.dom.borrow_mut();
        if !dom.exists(id) {
            return 0;
        }
        dom.pin(id);
        pinned.insert(id);
        id.get()
    }

    fn create(&self, ctx: &Ctx<'_>, init: impl FnOnce(&mut Dom) -> Option<NodeId>) -> rquickjs::Result<u32> {
        let mut dom = self.dom.borrow_mut();
        let id = dom.try_mutation(init).map_err(|e| Exception::throw_range(ctx, &e.to_string()))?;
        let Some(id) = id else {
            return Ok(0);
        };
        dom.set_owner_document(id, self.doc);
        drop(dom);
        Ok(self.pin_node(Some(id)))
    }

    fn mutate<T>(
        &self,
        ctx: &Ctx<'_>,
        id: Id,
        default: T,
        f: impl FnOnce(&mut Dom, NodeId) -> T,
    ) -> rquickjs::Result<T> {
        self.write(id, Ok(default), |d, id| {
            d.try_mutation(|d| f(d, id)).map_err(|e| Exception::throw_range(ctx, &e.to_string()))
        })
    }

    fn check_active(&self, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
        if self.active.get() { Ok(()) } else { Err(Exception::throw_type(ctx, "Inactive DOM realm")) }
    }

    pub(super) fn release_pins(&self) {
        self.observe(None);
        self.active.set(false);
        self.brands.borrow_mut().take();
        let mut dom = self.dom.borrow_mut();
        for id in self.pinned.borrow_mut().drain() {
            dom.unpin(id);
        }
    }

    fn observe(&self, mask: Option<u8>) {
        let mask = mask.filter(|_| self.active.get());
        if mask != self.observing.replace(mask) {
            self.dom.borrow_mut().observe_mask(self.doc, mask);
        }
    }

    fn read<T>(&self, id: Id, default: T, f: impl FnOnce(&Dom, NodeId) -> T) -> T {
        let Some(id) = id.0 else { return default };
        let d = self.dom.borrow();
        if self.active.get() && d.exists(id) { f(&d, id) } else { default }
    }

    fn write<T>(&self, id: Id, default: T, f: impl FnOnce(&mut Dom, NodeId) -> T) -> T {
        let Some(id) = id.0 else { return default };
        let mut d = self.dom.borrow_mut();
        if self.active.get() && d.exists(id) { f(&mut d, id) } else { default }
    }

    fn relation(&self, id: Id, f: impl FnOnce(&Dom, NodeId) -> Option<NodeId>) -> u32 {
        self.pin_node(self.read(id, None, f))
    }

    fn id_array<'js>(&self, ctx: &Ctx<'js>, ids: impl IntoIterator<Item = NodeId>) -> rquickjs::Result<Array<'js>> {
        let mut a = OutputArray::new(ctx)?;
        for id in ids {
            a.push(self.pin_node(Some(id)))?;
        }
        Ok(a.array)
    }

    fn selector<T>(
        &self,
        ctx: &Ctx<'_>,
        id: Id,
        text: &str,
        invalid: T,
        f: impl FnOnce(&mut SelectorCache, &Dom, NodeId, &str) -> Result<T, SelError>,
    ) -> rquickjs::Result<T> {
        let result = self.read(id, Ok(invalid), |d, id| f(&mut self.sel.borrow_mut(), d, id, text));
        result.map_err(|e| Exception::throw_syntax(ctx, &e.0))
    }

    fn rect(&self, id: Id) -> [f64; 4] {
        self.read(id, [0.0; 4], |d, id| {
            if d.el(id).is_none() {
                return [0.0; 4];
            }
            let mut cache = self.rects.borrow_mut();
            if cache.version != d.tree_version() {
                cache.version = d.tree_version();
                cache.documents.clear();
                cache.positions.clear();
            }
            if !cache.positions.contains_key(&id)
                && let Some(doc) = d.document_of(id)
                && cache.documents.insert(doc)
            {
                let mut next = Some(doc);
                let mut stack = Vec::new();
                let mut y = 0.0;
                while let Some(current) = next {
                    let element = d.el(current);
                    if element.is_some() {
                        cache.positions.insert(current, y);
                        y += ROW_HEIGHT;
                    }
                    if let Some(shadow) = element.and_then(|el| el.shadow) {
                        if let Some(sibling) = d.next(current) {
                            stack.push(sibling);
                        }
                        if let Some(child) = d.first_child(current) {
                            stack.push(child);
                        }
                        next = Some(shadow);
                    } else if let Some(child) = d.first_child(current) {
                        if let Some(sibling) = d.next(current) {
                            stack.push(sibling);
                        }
                        next = Some(child);
                    } else {
                        next = d.next(current).or_else(|| stack.pop());
                    }
                }
            }
            let Some(&y) = cache.positions.get(&id) else { return [0.0; 4] };
            drop(cache);
            if self.style.borrow_mut().hidden(d, id) { [0.0; 4] } else { [0.0, y, VIEWPORT_WIDTH, ROW_HEIGHT] }
        })
    }
}

struct OutputArray<'ctx, 'js> {
    ctx: &'ctx Ctx<'js>,
    array: Array<'js>,
    next: u32,
}

impl<'ctx, 'js> OutputArray<'ctx, 'js> {
    fn new(ctx: &'ctx Ctx<'js>) -> rquickjs::Result<Self> {
        Ok(Self { ctx, array: Array::new(ctx.clone())?, next: 0 })
    }

    fn push(&mut self, value: impl IntoJs<'js>) -> rquickjs::Result<()> {
        let value = value.into_js(self.ctx)?;
        let raw = self.ctx.as_raw().as_ptr();
        // Define an own property so a poisoned Array.prototype cannot reenter a binding.
        let result = unsafe {
            qjs::JS_DefinePropertyValueUint32(
                raw,
                self.array.as_value().as_raw(),
                self.next,
                qjs::JS_DupValue(raw, value.as_raw()),
                (qjs::JS_PROP_C_W_E | qjs::JS_PROP_THROW) as i32,
            )
        };
        if result < 0 {
            return Err(rquickjs::Error::Exception);
        }
        self.next += 1;
        Ok(())
    }
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    n: &Object<'js>,
    b: Rc<Bindings>,
    host: Rc<dyn Host>,
) -> rquickjs::Result<()> {
    *b.brands.borrow_mut() = Some(NodeBrands::scope(ctx, &b.dom)?);
    macro_rules! reg {
        ($name:expr, $b:ident, || $body:expr) => {{
            let $b = Rc::clone(&b);
            let function = Function::new(ctx.clone(), move |call_ctx: Ctx<'js>| {
                $b.check_active(&call_ctx)?;
                (|| $body)().into_js(&call_ctx)
            })?;
            n.prop($name, Property::from(function))?;
        }};
        ($name:expr, $b:ident, |$($arg:ident : $ty:ty),+| $body:expr) => {{
            let $b = Rc::clone(&b);
            let function = Function::new(ctx.clone(), move |call_ctx: Ctx<'js>, $($arg: $ty),*| {
                $b.check_active(&call_ctx)?;
                $($arg.check_arg(&$b, &call_ctx)?;)*
                (|| $body)().into_js(&call_ctx)
            })?;
            n.prop($name, Property::from(function))?;
        }};
        ($name:literal, $f:expr) => {
            n.prop($name, Property::from(Function::new(ctx.clone(), $f)?))?;
        };
    }
    reg!("doc", b, || b.pin_node(Some(b.doc)));
    reg!("domVersion", b, || b.dom.borrow().version() as f64);
    reg!("brandNode", b, |ctx: Ctx<'js>, node: Object<'js>, id: Id| {
        if let Some(id) = id.0 {
            let put = b.brands.borrow().as_ref().map(|brands| brands.put.clone());
            if let Some(put) = put {
                put.restore(&ctx)?.call::<_, ()>((node, b.doc.get(), id.get()))?;
            }
        }
        Ok::<_, rquickjs::Error>(())
    });
    let node_host = Rc::clone(&host);
    reg!("claimNode", b, |ctx: Ctx<'js>, node: Value<'js>| {
        if !node.is_object() {
            return Ok::<_, rquickjs::Error>(0);
        }
        let get = b.brands.borrow().as_ref().map(|brands| brands.get.clone());
        let Some(get) = get else {
            return Ok(0);
        };
        let record: Option<Array<'js>> = get.restore(&ctx)?.call((node,))?;
        let Some(record) = record else {
            return Ok(0);
        };
        let Some(doc) = NodeId::new(record.get(0)?) else {
            return Ok(0);
        };
        if doc != b.doc
            && !Rc::clone(&node_host)
                .any()
                .downcast::<crate::page::FrameHost>()
                .ok()
                .is_some_and(|host| host.can_access_dom_document(doc))
        {
            return Ok(0);
        }
        Ok(b.pin_node(NodeId::new(record.get(1)?)))
    });
    reg!("type", b, |id: Id| b.read(id, 0_i32, |d, i| match d.kind(i) {
        Kind::Element(_) => 1,
        Kind::Text(_) => 3,
        Kind::Cdata(_) => 4,
        Kind::Pi { .. } => 7,
        Kind::Comment(_) => 8,
        Kind::Document(_) => 9,
        Kind::Doctype { .. } => 10,
        Kind::Fragment { .. } => 11,
    }));
    reg!("name", b, |ctx: Ctx<'js>, id: Id| {
        let d = b.dom.borrow();
        let name = id.0.filter(|&i| d.exists(i)).map_or("", |i| match d.kind(i) {
            Kind::Element(el) => el.name.local.as_ref(),
            Kind::Text(_) => "#text",
            Kind::Cdata(_) => "#cdata-section",
            Kind::Pi { target, .. } => target,
            Kind::Comment(_) => "#comment",
            Kind::Document(_) => "#document",
            Kind::Doctype { name, .. } => name,
            Kind::Fragment { .. } => "#document-fragment",
        });
        js_text(&ctx, name)
    });
    reg!("ns", b, |ctx: Ctx<'js>, id: Id| b.read(id, Ok(Value::new_null(ctx.clone())), |d, i| {
        nullable_text(&ctx, d.el(i).and_then(|e| nonempty(e.name.ns.as_ref())))
    }));
    reg!("prefix", b, |ctx: Ctx<'js>, id: Id| b.read(id, Ok(Value::new_null(ctx.clone())), |d, i| {
        nullable_text(&ctx, d.el(i).and_then(|e| e.name.prefix.as_ref()).map(|p| p.as_ref()))
    }));
    reg!("par", b, |id: Id| b.relation(id, Dom::parent));
    reg!("fc", b, |id: Id| b.relation(id, Dom::first_child));
    reg!("lc", b, |id: Id| b.relation(id, Dom::last_child));
    reg!("ps", b, |id: Id| b.relation(id, Dom::prev));
    reg!("nx", b, |id: Id| b.relation(id, Dom::next));
    reg!("kids", b, |ctx: Ctx<'js>, id: Id| b.id_array(&ctx, b.read(id, Vec::new(), |d, i| d.children(i).collect())));
    reg!("els", b, |ctx: Ctx<'js>, id: Id| b
        .id_array(&ctx, b.read(id, Vec::new(), |d, i| d.children(i).filter(|&i| d.el(i).is_some()).collect())));
    reg!("scan", b, |ctx: Ctx<'js>, id: Id, mask: u32| {
        let entries = b.read(id, Vec::new(), |d, root| {
            let pinned = (mask & 64 != 0).then(|| b.pinned.borrow());
            let mut entries = Vec::new();
            let mut node = if mask & 128 != 0 {
                let Some(child) = d.first_child(root) else {
                    return entries;
                };
                child
            } else {
                root
            };
            loop {
                let el = d.el(node);
                let shadow = el.and_then(|el| el.shadow);
                let mut kind = 0;
                if let Some(el) = el.filter(|el| el.name.ns == ns!(html)) {
                    let local = el.name.local.as_ref();
                    kind = match local {
                        "script" => 1,
                        "style" => 2,
                        "link" => 4,
                        "iframe" => 8,
                        _ => 0,
                    };
                    if mask & 16 != 0 && (local.contains('-') || d.attr(node, "is").is_some()) {
                        kind |= 16;
                    }
                } else if matches!(d.kind(node), Kind::Fragment { shadow: Some(_), .. }) {
                    kind = 32;
                }
                if pinned.as_ref().is_some_and(|pinned| pinned.contains(&node)) {
                    kind |= 64;
                }
                kind &= mask;
                if kind != 0 {
                    entries.push((node, kind));
                }
                if let Some(child) = shadow.or_else(|| d.first_child(node)) {
                    node = child;
                    continue;
                }
                loop {
                    if node == root {
                        return entries;
                    }
                    if let Some(next) = d.next(node) {
                        node = next;
                        break;
                    }
                    if let Kind::Fragment { host: Some(host), shadow: Some(_) } = d.kind(node) {
                        if let Some(child) = d.first_child(*host) {
                            node = child;
                            break;
                        }
                        node = *host;
                    } else if let Some(parent) = d.parent(node) {
                        node = parent;
                    } else {
                        return entries;
                    }
                }
            }
        });
        if entries.is_empty() {
            return Ok(None);
        }
        let mut out = OutputArray::new(&ctx)?;
        for (id, kind) in entries {
            out.push(if kind == 64 { id.get() } else { b.pin_node(Some(id)) })?;
            out.push(kind)?;
        }
        Ok::<_, rquickjs::Error>(Some(out.array))
    });
    reg!("ins", b, |parent: Id, child: Id, before: Id| b.write(parent, (), |d, p| {
        if let Some(c) = child.0
            && d.exists(c)
            && before.0.is_none_or(|i| d.parent(i) == Some(p))
        {
            d.insert(p, c, before.0);
        }
    }));
    reg!("rm", b, |id: Id| b.write(id, (), Dom::remove));
    reg!("clone", b, |ctx: Ctx<'js>, id: Id, deep: bool| b
        .create(&ctx, |d| id.0.filter(|&i| d.exists(i)).map(|i| d.clone_node(i, deep))));

    reg!("mkEl", b, |ctx: Ctx<'js>, ns: Text<'js>, name: Text<'js>| {
        b.create(&ctx, |d| Some(d.new_element(qual_name(ns.as_str(), name.as_str()))))
    });
    reg!("mkText", b, |ctx: Ctx<'js>, s: Text<'js>| b.create(&ctx, |d| Some(d.new_text_str(s.as_str()))));
    reg!("mkComment", b, |ctx: Ctx<'js>, s: Text<'js>| b.create(&ctx, |d| Some(d.new_comment(s.as_str()))));
    reg!("mkFrag", b, |ctx: Ctx<'js>| b.create(&ctx, |d| Some(d.new_fragment())));
    reg!("mkDoc", b, |ctx: Ctx<'js>, url: Text<'js>, xml: bool| {
        b.create(&ctx, |d| {
            let id = d.new_document(url.as_str());
            if xml {
                set_content_type(d, id, "application/xml");
            }
            Some(id)
        })
    });
    reg!("mkPi", b, |ctx: Ctx<'js>, target: Text<'js>, data: Text<'js>| {
        b.create(&ctx, |d| Some(d.new_pi(target.as_str(), data.as_str())))
    });
    reg!("mkDoctype", b, |ctx: Ctx<'js>, name: Text<'js>, public: Text<'js>, system: Text<'js>| {
        b.create(&ctx, |d| Some(d.new_doctype(name.as_str(), public.as_str(), system.as_str())))
    });

    reg!("attr", b, |ctx: Ctx<'js>, id: Id, name: Text<'js>| b
        .read(id, Ok(Value::new_null(ctx.clone())), |d, i| nullable_text(&ctx, d.attr(i, name.as_str()))));
    reg!("setAttr", b, |ctx: Ctx<'js>, id: Id, name: Text<'js>, s: Text<'js>| b
        .mutate(&ctx, id, (), |d, i| d.set_attr(i, name.as_str(), s.as_str())));
    reg!("rmAttr", b, |id: Id, name: Text<'js>| b.write(id, (), |d, i| d.remove_attr(i, name.as_str())));
    reg!("attrNs", b, |ctx: Ctx<'js>, id: Id, ns: Text<'js>, local: Text<'js>| b.read(
        id,
        Ok(Value::new_null(ctx.clone())),
        |d, i| { nullable_text(&ctx, d.attr_ns(i, ns.as_str(), local.as_str())) }
    ));
    reg!("setAttrNs", b, |ctx: Ctx<'js>, id: Id, ns: Text<'js>, name: Text<'js>, s: Text<'js>| b.mutate(
        &ctx,
        id,
        (),
        |d, i| d.set_attr_ns(i, qual_name(ns.as_str(), name.as_str()), s.as_str())
    ));
    reg!("rmAttrNs", b, |id: Id, ns: Text<'js>, local: Text<'js>| b.write(id, (), |d, i| d.remove_attr_ns(
        i,
        ns.as_str(),
        local.as_str()
    )));
    reg!("handlers", b, |ctx: Ctx<'js>, id: Id| {
        b.read(id, Ok(None), |d, i| {
            let Some(el) = d.el(i) else {
                return Ok(None);
            };
            let mut attrs = el.attrs.iter().filter(|a| a.name.ns.is_empty() && a.name.local.starts_with("on"));
            let Some(first) = attrs.next() else {
                return Ok(None);
            };
            let mut out = OutputArray::new(&ctx)?;
            for a in std::iter::once(first).chain(attrs) {
                out.push(&*a.name.local)?;
                out.push(&*a.value)?;
            }
            Ok::<_, rquickjs::Error>(Some(out.array))
        })
    });
    reg!("attrs", b, |ctx: Ctx<'js>, id: Id| {
        let mut result = OutputArray::new(&ctx)?;
        b.read(id, Ok(()), |d, i| {
            if let Some(el) = d.el(i) {
                for a in &el.attrs {
                    result.push(nullable_text(&ctx, nonempty(&a.name.ns))?)?;
                    result.push(nullable_text(&ctx, a.name.prefix.as_deref())?)?;
                    result.push(&*a.name.local)?;
                    result.push(&*a.value)?;
                }
            }
            Ok::<_, rquickjs::Error>(())
        })?;
        Ok::<_, rquickjs::Error>(result.array)
    });

    reg!("data", b, |ctx: Ctx<'js>, id: Id| {
        let d = b.dom.borrow();
        let text = id.0.filter(|&i| d.exists(i)).map_or("", |i| match d.kind(i) {
            Kind::Text(s) | Kind::Comment(s) | Kind::Cdata(s) | Kind::Pi { data: s, .. } => s.as_str(),
            _ => "",
        });
        js_text(&ctx, text)
    });
    reg!("setData", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| b.mutate(&ctx, id, (), |d, i| d.set_text(i, s.as_str())));
    reg!("tc", b, |id: Id| b.read(id, String::new(), Dom::text_content));
    reg!("setTc", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| b
        .mutate(&ctx, id, (), |d, i| d.set_text_content(i, s.as_str())));
    reg!("html", b, |id: Id| b.read(id, String::new(), serialize::inner_html));
    reg!("outer", b, |id: Id| b.read(id, String::new(), serialize::outer_html));
    reg!("xml", b, |id: Id| b.read(id, String::new(), serialize::to_xml));
    reg!("frag", b, |ctx: Ctx<'js>, html: Text<'js>, id: Id| {
        let context =
            b.read(id, None, |d, i| Some(d.el(i).map_or_else(|| parse::html_name("div"), |el| el.name.clone())));
        let Some(context) = context else {
            return Ok(0);
        };
        let before = b.dom.borrow().limit_rejections();
        let fragment = parse::parse_fragment(&b.dom, html.as_str(), &context);
        if b.dom.borrow().limit_rejections() != before {
            b.dom.borrow_mut().remove(fragment);
            return Err(Exception::throw_range(&ctx, "DOM storage limit exceeded"));
        }
        b.create(&ctx, |_| Some(fragment))
    });
    reg!("parseDoc", b, |ctx: Ctx<'js>, text: Text<'js>, mime: Text<'js>| {
        let mime = mime.as_str();
        let before = b.dom.borrow().limit_rejections();
        let id = if mime == "text/html" {
            let id = b.dom.borrow_mut().new_document("about:blank");
            let mut parser = DocParser::new(Rc::clone(&b.dom), id, false);
            parser.feed(text.as_str());
            parser.end();
            while let Step::Script(_) = parser.step() {}
            id
        } else {
            parse::parse_xml(&b.dom, text.as_str())
        };
        if b.dom.borrow().limit_rejections() != before {
            b.dom.borrow_mut().drop_document(id);
            return Err(Exception::throw_range(&ctx, "DOM storage limit exceeded"));
        }
        set_content_type(&mut b.dom.borrow_mut(), id, mime);
        Ok(b.pin_node(Some(id)))
    });

    reg!("qs", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| b
        .selector(&ctx, id, s.as_str(), None, SelectorCache::query)
        .map(|id| b.pin_node(id)));
    reg!("qsa", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| {
        let ids = b.selector(&ctx, id, s.as_str(), Vec::new(), SelectorCache::query_all)?;
        b.id_array(&ctx, ids)
    });
    reg!("matches", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| b.selector(
        &ctx,
        id,
        s.as_str(),
        false,
        SelectorCache::matches
    ));
    reg!("closest", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| b
        .selector(&ctx, id, s.as_str(), None, SelectorCache::closest)
        .map(|id| b.pin_node(id)));
    reg!("byId", b, |id: Id, s: Text<'js>| b.relation(id, |d, i| d.by_id(i, s.as_str())));
    reg!("byTag", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| {
        let tag = s.as_str();
        let ids = b.read(id, Vec::new(), |d, i| {
            d.descendants(i).filter(|&el| d.el(el).is_some_and(|el| tag == "*" || tag_matches(&el.name, tag))).collect()
        });
        b.id_array(&ctx, ids)
    });
    reg!("byClass", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| {
        let names = s.as_str().split_ascii_whitespace();
        let ids = if names.clone().next().is_none() {
            Vec::new()
        } else {
            b.read(id, Vec::new(), |d, i| {
                d.descendants(i)
                    .filter(|&el| {
                        d.attr(el, "class").is_some_and(|classes| {
                            names.clone().all(|name| classes.split_ascii_whitespace().any(|c| c == name))
                        })
                    })
                    .collect()
            })
        };
        b.id_array(&ctx, ids)
    });

    reg!("contains", b, |a: Id, other: Id| b
        .read(a, false, |d, a| other.0.is_some_and(|id| d.exists(id) && d.contains(a, id))));
    reg!("cmp", b, |a: Id, other: Id| b.read(a, 0_i32, |d, a| {
        match other.0.filter(|&id| d.exists(id)).map(|id| d.compare(a, id)) {
            Some(Ordering::Less) => -1,
            Some(Ordering::Greater) => 1,
            _ => 0,
        }
    }));
    reg!("root", b, |id: Id| b.relation(id, |d, i| Some(d.root(i))));
    reg!("docOf", b, |id: Id| b.relation(id, Dom::document_of));
    reg!("setOwnerDoc", b, |id: Id, doc: Id| b.write(id, (), |d, id| {
        if let Some(doc) = doc.0 {
            d.set_owner_document(id, doc);
        }
    }));
    let document_host = Rc::clone(&host);
    reg!("ownerObject", b, |ctx: Ctx<'js>, id: Id| {
        let Some(doc) = b.read(id, None, Dom::owner_document) else {
            return Ok::<_, rquickjs::Error>(None);
        };
        if doc != b.doc
            && !Rc::clone(&document_host)
                .any()
                .downcast::<crate::page::FrameHost>()
                .ok()
                .is_some_and(|host| host.can_access_dom_document(doc))
        {
            return Ok(None);
        }
        let get = b.brands.borrow().as_ref().map(|brands| brands.document.clone());
        let Some(get) = get else {
            return Ok(None);
        };
        get.restore(&ctx)?.call::<_, Option<Object<'js>>>((doc.get(),))
    });
    reg!("conn", b, |id: Id| b.read(id, false, Dom::connected));
    reg!("shadow", b, |ctx: Ctx<'js>, id: Id, mode: Text<'js>| {
        let mode = match mode.as_str() {
            "open" => ShadowMode::Open,
            "closed" => ShadowMode::Closed,
            _ => return Ok::<_, rquickjs::Error>(0),
        };
        Ok(b.pin_node(b.mutate(&ctx, id, None, |d, i| d.attach_shadow(i, mode))?))
    });
    reg!("shadowOf", b, |id: Id| b.relation(id, |d, i| d.el(i).and_then(|el| el.shadow)));
    reg!("hostOf", b, |id: Id| b.relation(id, |d, i| match d.kind(i) {
        Kind::Fragment { host, shadow: Some(_) } => *host,
        _ => None,
    }));
    reg!("shadowMode", b, |ctx: Ctx<'js>, id: Id| {
        let mode = b.read(id, None, |d, i| match d.kind(i) {
            Kind::Fragment { shadow: Some(ShadowMode::Open), .. } => Some("open"),
            Kind::Fragment { shadow: Some(ShadowMode::Closed), .. } => Some("closed"),
            _ => None,
        });
        nullable_text(&ctx, mode)
    });
    reg!("assigned", b, |ctx: Ctx<'js>, id: Id| b.id_array(&ctx, b.read(id, Vec::new(), Dom::assigned)));
    reg!("slotOf", b, |id: Id| b.relation(id, Dom::slot_of));
    reg!("tmpl", b, |id: Id| b.relation(id, |d, i| d.el(i).and_then(|el| el.template)));

    reg!("val", b, |id: Id| b.read(id, String::new(), Dom::value));
    reg!("setVal", b, |ctx: Ctx<'js>, id: Id, s: Text<'js>| b.mutate(&ctx, id, (), |d, i| d.set_value(i, s.as_str())));
    reg!("chk", b, |id: Id| b.read(id, false, Dom::checked));
    reg!("setChk", b, |id: Id, on: bool| b.write(id, (), |d, i| d.set_checked(i, on)));
    reg!("optSel", b, |id: Id| b.read(id, false, Dom::option_selected));
    reg!("setOptSel", b, |id: Id, on: bool| b.write(id, (), |d, i| d.select_option(i, on)));
    reg!("indet", b, |id: Id| b
        .read(id, false, |d, i| d.el(i).and_then(|e| e.form.as_ref()).is_some_and(|f| f.indeterminate)));
    reg!("setIndet", b, |id: Id, on: bool| b.write(id, (), |d, i| {
        if d.is_html(i, "input") {
            d.form_mut(i).indeterminate = on;
        }
    }));
    reg!("formOwner", b, |id: Id| b.relation(id, Dom::form_owner));
    reg!("disabled", b, |id: Id| b.read(id, false, Dom::disabled));
    reg!("files", b, |ctx: Ctx<'js>, id: Id| {
        let uploads = b.read(id, Vec::new(), |d, i| {
            d.el(i).and_then(|el| el.form.as_ref()).map_or_else(Vec::new, |f| f.files.clone())
        });
        let mut array = OutputArray::new(&ctx)?;
        for (index, upload) in uploads.iter().enumerate() {
            let file = Object::new(ctx.clone())?;
            let name = upload.path.file_name().unwrap_or_default().to_string_lossy();
            define(&file, "name", &*name)?;
            define(&file, "size", upload.len as f64)?;
            define(&file, "type", mime_type(&upload.path))?;
            define(&file, "path", index as u32)?;
            array.push(file)?;
        }
        Ok::<_, rquickjs::Error>(array.array)
    });
    reg!("resetForm", b, |id: Id| b.write(id, (), Dom::reset_form));
    reg!("readFile", b, |ctx: Ctx<'js>, id: Id, index: Value<'js>| {
        let index = index.as_number().filter(|&n| f64::from(n as u32) == n).map(|n| n as usize);
        let upload = b.read(id, None, |d, i| d.el(i)?.form.as_ref()?.files.get(index?).cloned());
        let Some(upload) = upload else {
            return Err(Exception::throw_type(&ctx, "upload is no longer available"));
        };
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&upload.path)
            .map_err(|_| Exception::throw_message(&ctx, "upload is no longer accessible"))?;
        read_buffer(&ctx, file, &upload)
    });

    reg!("focus", b, |id: Id| {
        let mut d = b.dom.borrow_mut();
        if let Some(id) = id.0 {
            if d.el(id).is_some() {
                d.set_focus(Some(id));
            }
        } else if d.focus.and_then(|id| d.document_of(id)) == Some(b.doc) {
            d.set_focus(None);
        }
    });
    reg!("focused", b, || {
        let id = {
            let d = b.dom.borrow();
            d.focus.filter(|&id| d.document_of(id) == Some(b.doc))
        };
        b.pin_node(id)
    });
    reg!("cs", b, |id: Id, p: Text<'js>| b.read(id, String::new(), |d, i| b.style.borrow_mut().computed(
        d,
        i,
        p.as_str()
    )));
    reg!("hidden", b, |id: Id| b.read(id, false, |d, i| b.style.borrow_mut().hidden(d, i)));
    reg!("hiddenContent", b, |id: Id| b.read(id, false, |d, i| b.style.borrow_mut().hidden_content(d, i)));
    reg!("media", |q: Text<'js>| media_matches(q.as_str()));
    reg!("sheet", b, |owner: Id, css: Text<'js>, media: Text<'js>| b.write(owner, (), |d, i| {
        let doc = d.document_of(i).unwrap_or(b.doc);
        b.style.borrow_mut().set_sheet(i, doc, css.as_str(), media.as_str());
        d.bump();
    }));
    reg!("sheetOpaque", b, |owner: Id| b.read(owner, false, |_, i| b.style.borrow().is_opaque(i)));
    reg!("ruleCount", b, |ctx: Ctx<'js>, owner: Id| {
        b.read(owner, Ok(0), |_, i| {
            let style = b.style.borrow();
            if style.is_opaque(i) {
                return Err(Exception::throw_dom(&ctx, "SecurityError", "Stylesheet rules are not origin-clean"));
            }
            Ok(style.rule_count(i) as u32)
        })
    });
    reg!("ruleAt", b, |ctx: Ctx<'js>, owner: Id, index: u32| {
        b.read(owner, Ok(None), |d, i| {
            let style = b.style.borrow();
            if style.is_opaque(i) {
                return Err(Exception::throw_dom(&ctx, "SecurityError", "Stylesheet rules are not origin-clean"));
            }
            Ok(style.rule_at(d, i, index as usize))
        })
    });
    reg!("ruleIns", b, |ctx: Ctx<'js>, owner: Id, index: u32, css: Text<'js>| {
        if b.read(owner, false, |_, i| b.style.borrow().is_opaque(i)) {
            return Err(Exception::throw_dom(&ctx, "SecurityError", "Stylesheet rules are not origin-clean"));
        }
        let result = b.write(owner, Ok(0), |d, i| {
            let result = b.style.borrow_mut().insert_rule(i, index as usize, css.as_str());
            if result.is_ok() {
                d.bump();
            }
            result
        });
        result.map(|n| n as u32).map_err(|e| Exception::throw_syntax(&ctx, &e))
    });
    reg!("ruleDel", b, |ctx: Ctx<'js>, owner: Id, index: u32| {
        if b.read(owner, false, |_, i| b.style.borrow().is_opaque(i)) {
            return Err(Exception::throw_dom(&ctx, "SecurityError", "Stylesheet rules are not origin-clean"));
        }
        let result = b.write(owner, Ok(()), |d, i| {
            let result = b.style.borrow_mut().delete_rule(i, index as usize);
            if result.is_ok() {
                d.bump();
            }
            result
        });
        result.map_err(|e| Exception::throw_range(&ctx, &e))
    });
    reg!("rules", b, |ctx: Ctx<'js>, owner: Id| {
        let rules = b.read(owner, Ok(Vec::new()), |d, i| {
            let style = b.style.borrow();
            if style.is_opaque(i) {
                return Err(Exception::throw_dom(&ctx, "SecurityError", "Stylesheet rules are not origin-clean"));
            }
            Ok(style.rules(d, i))
        })?;
        array_of(&ctx, rules)
    });
    reg!("rect", b, |ctx: Ctx<'js>, id: Id| array_of(&ctx, b.rect(id)));

    reg!("observe", b, |on: bool, mask: Opt<u8>| b.observe(on.then(|| mask.0.unwrap_or(OBS_ALL))));
    reg!("mutations", b, |ctx: Ctx<'js>| {
        let records = b.dom.borrow_mut().take_mutations(b.doc);
        let result = (|| {
            let mut result = OutputArray::new(&ctx)?;
            for m in &records {
                result.push(mutation(&ctx, &b, m)?)?;
            }
            Ok::<_, rquickjs::Error>(result.array)
        })();
        b.dom.borrow_mut().finish_mutations(&records);
        result
    });
    reg!("unpin", b, |ctx: Ctx<'js>, ids: Array<'js>| {
        for index in 0..ids.len() {
            let id = ids.get::<Id>(index)?;
            if let Some(id) = id.0 {
                if !b.pinned.borrow_mut().remove(&id) {
                    return Err(Exception::throw_type(&ctx, "Node does not belong to this realm"));
                }
                b.dom.borrow_mut().unpin(id);
            }
        }
        Ok::<_, rquickjs::Error>(())
    });
    reg!("detached", b, |ctx: Ctx<'js>| {
        let ids = b.dom.borrow().detached_pinned();
        let pinned = b.pinned.borrow();
        array_of(&ctx, ids.into_iter().filter(|id| pinned.contains(id)).map(NodeId::get))
    });
    reg!("mark", b, |id: Id| b.write(id, (), Dom::set_clickable));
    reg!("defineMark", b, |id: Id| b.write(id, (), Dom::set_defined));
    reg!("setModal", b, |id: Id, on: bool| b.write(id, (), |d, i| d.set_modal(i, on)));
    reg!("setPopoverOpen", b, |id: Id, on: bool| b.write(id, (), |d, i| d.set_popover_open(i, on)));
    reg!("markUserInteraction", b, |id: Id| b.write(id, (), Dom::mark_user_interaction));
    reg!("setCustomValidity", b, |ctx: Ctx<'js>, id: Id, message: Text<'js>| b
        .mutate(&ctx, id, (), |d, i| d.set_custom_validity(i, message.as_str())));
    reg!("setFocusVisible", b, |on: bool| {
        let mut d = b.dom.borrow_mut();
        if d.focus.and_then(|id| d.document_of(id)).is_none_or(|doc| doc == b.doc) {
            d.set_focus_visible(on);
        }
    });

    for (name, event) in [
        ("script", HostEvent::Script as fn(NodeId) -> HostEvent),
        ("link", HostEvent::Link),
        ("frame", HostEvent::Frame),
    ] {
        let host = Rc::clone(&host);
        reg!(name, b, |id: Id| {
            if let Some(id) = b.read(id, None, |_, id| Some(id)) {
                host.dom_event(event(id));
            }
        });
    }
    Ok(())
}

fn js_text<'js>(ctx: &Ctx<'js>, s: &str) -> rquickjs::Result<rquickjs::String<'js>> {
    rquickjs::String::from_str(ctx.clone(), s)
}

fn array_of<'js, T: IntoJs<'js>>(ctx: &Ctx<'js>, values: impl IntoIterator<Item = T>) -> rquickjs::Result<Array<'js>> {
    let mut out = OutputArray::new(ctx)?;
    for val in values {
        out.push(val)?;
    }
    Ok(out.array)
}

fn nonempty(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fn qual_name(uri: &str, qname: &str) -> QualName {
    let (prefix, local) = if uri.is_empty() {
        (None, qname)
    } else {
        qname.split_once(':').map_or((None, qname), |(p, l)| (Some(Prefix::from(p)), l))
    };
    QualName::new(prefix, Namespace::from(uri), LocalName::from(local))
}

fn tag_matches(name: &QualName, tag: &str) -> bool {
    let local: &str = &name.local;
    if name.ns == ns!(html) {
        return name.prefix.is_none() && local.eq_ignore_ascii_case(tag);
    }
    match name.prefix.as_deref() {
        Some(prefix) => tag.split_once(':').is_some_and(|(p, l)| p == prefix && l == local),
        None => tag == local,
    }
}

fn set_content_type(dom: &mut Dom, doc: NodeId, mime: &str) {
    if let Some(data) = dom.document_data_mut(doc) {
        data.content_type.clear();
        data.content_type.push_str(mime);
    }
}

fn read_buffer<'js>(ctx: &Ctx<'js>, mut file: File, upload: &UploadedFile) -> rquickjs::Result<ArrayBuffer<'js>> {
    if !file.metadata().is_ok_and(|meta| upload.unchanged(&meta)) {
        return Err(Exception::throw_type(ctx, "upload changed; select it again"));
    }
    if upload.len > MAX_FILE_BYTES {
        return Err(Exception::throw_range(ctx, "file exceeds the read limit"));
    }
    let raw = ctx.as_raw().as_ptr();
    let len = upload.len as usize;
    unsafe {
        // Allocate in QuickJS so retained file buffers count toward the tab limit.
        let ptr = qjs::js_calloc(raw, 1, len.max(1) as _).cast::<u8>();
        if ptr.is_null() {
            return Err(rquickjs::Error::Exception);
        }
        let bytes = std::slice::from_raw_parts_mut(ptr, len);
        if let Err(e) = file.read_exact(bytes) {
            qjs::js_free(raw, ptr.cast());
            return Err(Exception::throw_message(ctx, &e.to_string()));
        }
        if !file.metadata().is_ok_and(|meta| upload.unchanged(&meta)) {
            qjs::js_free(raw, ptr.cast());
            return Err(Exception::throw_type(ctx, "upload changed; select it again"));
        }
        let value =
            qjs::JS_NewArrayBuffer(raw, ptr, len as _, 0, Some(realloc_file_buffer), std::ptr::null_mut(), false);
        if qjs::JS_IsException(value) {
            qjs::js_free(raw, ptr.cast());
            return Err(rquickjs::Error::Exception);
        }
        ArrayBuffer::from_value(Value::from_raw(ctx.clone(), value)).ok_or(rquickjs::Error::Unknown)
    }
}

unsafe extern "C" fn realloc_file_buffer(
    rt: *mut qjs::JSRuntime,
    _: *mut c_void,
    ptr: *mut c_void,
    size: qjs::size_t,
) -> *mut c_void {
    unsafe { qjs::js_realloc_rt(rt, ptr, size) }
}

fn mime_type(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    for (suffix, mime) in [
        ("txt", "text/plain"),
        ("html", "text/html"),
        ("csv", "text/csv"),
        ("json", "application/json"),
        ("pdf", "application/pdf"),
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
        ("svg", "image/svg+xml"),
        ("zip", "application/zip"),
    ] {
        if ext.eq_ignore_ascii_case(suffix) {
            return mime;
        }
    }
    ""
}

fn mutation<'js>(ctx: &Ctx<'js>, b: &Bindings, m: &Mutation) -> rquickjs::Result<Object<'js>> {
    let record = Object::new(ctx.clone())?;
    let kind = match m.kind {
        MutKind::Attr => "attributes",
        MutKind::Text => "characterData",
        MutKind::Child => "childList",
    };
    let (name, ns) = m.attr.as_ref().map_or((None, None), |(name, ns)| (Some(name.as_str()), nonempty(ns)));
    define(&record, "type", kind)?;
    define(&record, "target", b.pin_node(Some(m.target)))?;
    define(&record, "added", b.id_array(ctx, m.added.iter().copied())?)?;
    define(&record, "removed", b.id_array(ctx, m.removed.iter().copied())?)?;
    define(&record, "prev", b.pin_node(m.prev))?;
    define(&record, "next", b.pin_node(m.next))?;
    define(&record, "name", nullable_text(ctx, name)?)?;
    define(&record, "ns", nullable_text(ctx, ns)?)?;
    define(&record, "old", nullable_text(ctx, m.old.as_deref())?)?;
    Ok(record)
}

fn nullable_text<'js>(ctx: &Ctx<'js>, text: Option<&str>) -> rquickjs::Result<Value<'js>> {
    text.map_or_else(|| Ok(Value::new_null(ctx.clone())), |s| s.into_js(ctx))
}

fn define<'js>(obj: &Object<'js>, key: &str, value: impl IntoJs<'js>) -> rquickjs::Result<()> {
    use rquickjs::object::Property;
    obj.prop(key, Property::from(value).enumerable().writable().configurable())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::js::{
        Js,
        tests::{TestHost, setup},
    };

    const INIT: &str = "(function (n,g,S) { g.checkNative = f => f(n); })";
    const URL: &str = "https://test.invalid/check.js";

    #[test]
    fn tree_and_namespace_calls_recover_after_selector_errors() {
        let js = Js::new();
        let dom = Rc::new(RefCell::new(Dom::new()));
        let host = Rc::new(TestHost { dom: Some(dom.clone()), ..Default::default() });
        let realm = setup(&js, host.clone(), dom, INIT);
        realm
            .eval_script(
                r#"checkNative(n => {
            const verify = (ok, what) => { if (!ok) throw Error(what); };
            const doc = n.doc(), host = n.mkEl('http://www.w3.org/1999/xhtml', 'div');
            const child = n.mkEl('urn:test', 't:child');
            n.ins(doc, host, 0);
            n.ins(host, child, 0);
            n.setAttrNs(child, 'urn:test', 't:key', 'value');
            n.setAttr(child, 'id', 'has-id');
            verify(n.type(doc) === 9 && n.par(child) === host && n.fc(host) === child, 'tree');
            verify(n.name(child) === 'child' && n.prefix(child) === 't' && n.ns(child) === 'urn:test', 'names');
            verify(n.attrNs(child, 'urn:test', 'key') === 'value' && n.attr(child, 'missing') === null, 'attributes');
            for (const id of [-1,1.25,4294967297]) {
                try { n.type(id); throw Error('accepted malformed id'); }
                catch (e) { verify(e instanceof TypeError, 'invalid ids'); }
            }
            for (const invoke of [() => n.matches(child, '['), () => n.qsa(host, '[')]) {
                try { invoke(); throw Error('expected syntax error'); }
                catch (e) { verify(e instanceof SyntaxError, 'selector syntax'); }
                n.setAttr(child, 'class', 'after-error');
                verify(n.qs(host, '.after-error') === child, 'DOM borrow after throw');
            }
            const text = n.mkText('content');
            n.ins(child, text, 0);
            verify(n.tc(child) === 'content' && n.data(text) === 'content', 'text');
            n.script(child);  // The test host writes the same DOM synchronously.
            n.rm(child);
            verify(n.par(child) === 0 && n.type(child) === 1, 'detached wrapper is pinned');
            n.unpin([child, text]);
            for (const id of [child,text]) {
                try { n.type(id); throw Error('accepted released id'); }
                catch (e) { verify(e instanceof TypeError, 'released subtree'); }
            }
        });"#,
                URL,
            )
            .unwrap();
        assert!(matches!(host.events.borrow().as_slice(), [HostEvent::Script(_)]));
    }

    #[test]
    fn mutations_keep_removed_nodes_alive_until_released() {
        let js = Js::new();
        let realm = setup(&js, Rc::new(TestHost::default()), Rc::new(RefCell::new(Dom::new())), INIT);
        realm
            .eval_script(
                r#"checkNative(n => {
            const root = n.mkEl('http://www.w3.org/1999/xhtml', 'main');
            n.ins(n.doc(), root, 0);
            n.setTc(root, 'old');
            n.observe(true);
            n.setTc(root, 'new');
            const mutation = n.mutations().find(m => m.target === root && m.removed.length);
            const removed = mutation?.removed[0];
            if (!removed || n.type(removed) !== 3 || n.data(removed) !== 'old') {
                throw Error('record lost its removed node');
            }
            n.unpin([removed]);
            try { n.type(removed); throw Error('record still holds a pin'); }
            catch (e) { if (!(e instanceof TypeError)) throw e; }
        });"#,
                URL,
            )
            .unwrap();
    }

    #[test]
    fn mutations_stay_in_the_owning_realm_even_for_detached_nodes() {
        let js = Js::new();
        let dom = Rc::new(RefCell::new(Dom::new()));
        let first = setup(&js, Rc::new(TestHost::default()), dom.clone(), INIT);
        let second = setup(&js, Rc::new(TestHost::default()), dom, INIT);
        first.eval_script("checkNative(n => n.observe(true))", URL).unwrap();
        second
            .eval_script(
                r#"checkNative(n => {
            n.observe(true);
            const node = n.mkEl('http://www.w3.org/1999/xhtml', 'main');
            n.setAttr(node, 'data-change', 'second');
        });"#,
                URL,
            )
            .unwrap();
        first
            .eval_script(
                r#"checkNative(n => {
            const node = n.mkEl('http://www.w3.org/1999/xhtml', 'main');
            n.setAttr(node, 'data-change', 'first');
            const records = n.mutations();
            if (records.length !== 1 || records[0].target !== node) throw Error('foreign mutation');
        });"#,
                URL,
            )
            .unwrap();
        second
            .eval_script(
                r#"checkNative(n => {
            const records = n.mutations();
            if (records.length !== 1 || n.attr(records[0].target, 'data-change') !== 'second') {
                throw Error('lost mutation');
            }
        });"#,
                URL,
            )
            .unwrap();
    }

    #[test]
    fn another_realm_cannot_read_write_move_or_dispatch_for_ungranted_nodes() {
        let js = Js::new();
        let dom = Rc::new(RefCell::new(Dom::new()));
        let source = setup(&js, Rc::new(TestHost::default()), dom.clone(), INIT);
        let host = Rc::new(TestHost::default());
        let other = setup(&js, host.clone(), dom, INIT);
        source
            .eval_script(
                r#"checkNative(n => {
            const doc = n.doc(), input = n.mkEl('http://www.w3.org/1999/xhtml', 'input');
            n.ins(doc, input, 0);
            n.setAttr(input, 'id', 'source');
            n.focus(input);
        });"#,
                URL,
            )
            .unwrap();
        other.eval_script(r#"checkNative(n => {
            const local = n.doc();
            function deny(f) {
                for (let id=1; id<=500; id++) {
                    if (id === local) continue;
                    try { f(id); } catch (e) {
                        if (e instanceof TypeError && e.message === 'Node does not belong to this realm') continue;
                        throw e;
                    }
                    throw Error('expected denial');
                }
            }
            for (const name of ['type','name','ns','prefix','par','fc','lc','ps','nx','kids','els','rm','attrs','handlers','data','tc',
                'html','outer','xml','root','docOf','ownerObject','conn','shadowOf','hostOf','shadowMode','assigned','slotOf','tmpl',
                'val','chk','optSel','indet','formOwner','disabled','files','resetForm','focus','hidden','hiddenContent','sheetOpaque','rules','ruleCount','rect',
                'mark','defineMark','markUserInteraction','script','link','frame']) deny(n[name]);
            for (const [name,args] of [
                ['attr',['id']],['attrNs',['','id']],['byId',['source']],['byTag',['input']],['byClass',['x']],
                ['setAttr',['id','changed']],['rmAttr',['id']],['setAttrNs',['','id','changed']],['rmAttrNs',['','id']],
                ['scan',[127]],['qs',['input']],['qsa',['input']],['matches',['input']],['closest',['input']],
                ['clone',[true]],['shadow',['open']],['setData',['changed']],['setTc',['changed']],['setVal',['changed']],
                ['setChk',[true]],['setOptSel',[true]],['setIndet',[true]],['readFile',[0]],['cs',['display']],
                ['sheet',['','']],['ruleIns',[0,'* {}']],['ruleDel',[0]],['ruleAt',[0]],['setModal',[true]],
                ['setPopoverOpen',[true]],['setCustomValidity',['changed']]
            ]) deny(id => n[name](id,...args));
            deny(id => n.frag('',id)); deny(id => n.unpin([id]));
            deny(id => n.ins(id,local,0)); deny(id => n.ins(local,id,0)); deny(id => n.ins(local,local,id));
            deny(id => n.contains(id,local)); deny(id => n.contains(local,id));
            deny(id => n.cmp(id,local)); deny(id => n.cmp(local,id));
            deny(id => n.setOwnerDoc(id,local)); deny(id => n.setOwnerDoc(local,id));
            deny(id => n.brandNode({},id));
            if (n.claimNode({}) || n.focused() !== 0 || n.fc(local) !== 0) throw Error('foreign state escaped');
        });"#, URL).unwrap();
        assert!(host.events.borrow().is_empty());
        source
            .eval_script(
                "checkNative(n => { if (n.byId(n.doc(),'source') !== n.focused()) throw Error('foreign write'); })",
                URL,
            )
            .unwrap();
    }

    #[test]
    fn same_origin_iframe_can_pass_a_node_for_adoption() {
        use crate::{
            net,
            page::{Page, Profile},
        };
        use std::{
            sync::{Arc, mpsc},
            time::Duration,
        };
        let (tx, rx) = mpsc::channel();
        let profile = Profile::new(net::Client::new(Arc::default()), Arc::default());
        let mut page = Page::new(Arc::new(profile), tx, rx);
        let result = page.eval(r#"
            const frame = document.createElement('iframe');
            document.body.append(frame);
            const child = frame.contentDocument.createElement('span');
            child.textContent = 'moved';
            frame.contentDocument.body.append(child);
            const adopted = document.adoptNode(child);
            const ownerBeforeInsertion = adopted.ownerDocument;
            document.body.append(adopted);
            adopted === child && ownerBeforeInsertion === document && adopted.ownerDocument === document
                && frame.contentDocument.body.children.length === 0 && document.body.lastElementChild.textContent === 'moved'
        "#, Duration::from_secs(2)).unwrap();
        assert_eq!(result, "true");
    }

    #[test]
    fn rects_update_on_reorder_or_style_change_and_ignore_prototype_indices() {
        let js = Js::new();
        let realm = setup(&js, Rc::new(TestHost::default()), Rc::new(RefCell::new(Dom::new())), INIT);
        realm
            .eval_script(
                r#"checkNative(n => {
            const el = name => n.mkEl('http://www.w3.org/1999/xhtml', name);
            const doc = n.doc(), root = el('main'), first = el('div'), second = el('section');
            n.ins(doc, root, 0); n.ins(root, first, 0); n.ins(root, second, 0);
            Object.defineProperty(Array.prototype, '0', {
                configurable: true, set() { throw Error('inherited setter'); }
            });
            try {
                if (n.kids(root)[0] !== first) throw Error('array property');
                const a = n.rect(first), b = n.rect(second);
                if (!(a[1] < b[1] && a[2] === 1280 && a[3] > 0)) throw Error('rect order');
                n.ins(root, second, first);
                if (n.rect(second)[1] >= n.rect(first)[1]) throw Error('stale order');
                n.setAttr(second, 'hidden', '');
                if (n.rect(second)[2] !== 0 || n.rect(second)[3] !== 0) throw Error('stale style');
                n.rmAttr(second, 'hidden');
                const sheet = el('style');
                n.ins(root, sheet, 0);
                n.sheet(sheet, '', '');
                const y = n.rect(second)[1];
                n.ruleIns(sheet, 0, 'section { display: none }');
                if (n.rect(second)[2] !== 0) throw Error('stale CSSOM visibility');
                n.ruleDel(sheet, 0);
                if (n.rect(second)[1] !== y || n.rect(second)[2] !== 1280) throw Error('stale CSSOM position');
            } finally {
                delete Array.prototype[0];
            }
        });"#,
                URL,
            )
            .unwrap();
    }
}
