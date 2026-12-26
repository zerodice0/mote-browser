use super::{Attr, Dom, INVALID_ID, Kind, NodeId, ShadowMode, SharedDom, serialize::is_void_name};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts, states::RawKind,
};
use html5ever::tree_builder::{
    ElemName, ElementFlags, NodeOrText, QuirksMode, Tracer, TreeBuilder, TreeBuilderOpts, TreeSink,
};
use html5ever::{Attribute, LocalName, Namespace, QualName, TokenizerResult, ns};
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{NamespaceResolver, QName, ResolveResult};
use quick_xml::reader::NsReader;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

pub fn html_name(local: &str) -> QualName {
    QualName::new(None, ns!(html), local.into())
}
pub fn attr_name(local: &str) -> QualName {
    QualName::new(None, ns!(), local.into())
}

#[derive(Debug)]
struct Name(QualName);

impl ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }
    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

struct HtmlSink {
    dom: SharedDom,
    doc: NodeId,
    fragment: bool,
    orphaned: RefCell<Vec<NodeId>>,
    declarative: RefCell<HashMap<NodeId, NodeId>>,
    started: RefCell<HashSet<NodeId>>,
}

impl HtmlSink {
    fn new(dom: SharedDom, doc: NodeId, fragment: bool) -> Self {
        Self {
            dom,
            doc,
            fragment,
            orphaned: RefCell::new(Vec::new()),
            declarative: RefCell::new(HashMap::new()),
            started: RefCell::new(HashSet::new()),
        }
    }

    fn add(d: &mut Dom, parent: NodeId, before: Option<NodeId>, child: NodeOrText<NodeId>) {
        match child {
            NodeOrText::AppendNode(n) => {
                let prev = match before {
                    Some(n) => d.prev(n),
                    None => d.last_child(parent),
                };
                if let Some(prev) = prev.filter(|&prev| prev != n && matches!(d.kind(prev), Kind::Text(_)))
                    && let Kind::Text(data) = d.kind(n)
                {
                    let data = data.clone();
                    d.remove(n);
                    d.append_text(prev, &data);
                    return;
                }
                d.insert(parent, n, before);
            }
            NodeOrText::AppendText(text) => {
                if text.is_empty() || !d.exists(parent) {
                    return;
                }
                let prev = match before {
                    Some(n) => d.prev(n),
                    None => d.last_child(parent),
                };
                if let Some(n) = prev.filter(|&n| matches!(d.kind(n), Kind::Text(_))) {
                    d.append_text(n, &text);
                } else {
                    let n = d.new_text_str(text.as_ref());
                    d.insert(parent, n, before);
                }
            }
        }
    }
}

impl TreeSink for HtmlSink {
    type Handle = NodeId;
    type Output = NodeId;
    type ElemName<'a> = Name;

    fn finish(self) -> NodeId {
        let mut d = self.dom.borrow_mut();
        for n in self.orphaned.into_inner() {
            if d.parent(n).is_none() {
                d.reclaim_detached(n);
            }
        }
        self.doc
    }

    fn get_document(&self) -> NodeId {
        self.doc
    }
    fn parse_error(&self, _msg: Cow<'static, str>) {}

    fn elem_name(&self, target: &NodeId) -> Name {
        Name(self.dom.borrow().el(*target).map_or_else(|| html_name(""), |el| el.name.clone()))
    }

    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _flags: ElementFlags) -> NodeId {
        let mut dom = self.dom.borrow_mut();
        let id = dom.new_element(name);
        if !dom.exists(id) {
            return INVALID_ID;
        }
        let before = dom.limit_rejections();
        dom.init_attrs(id, attrs.into_iter().map(|a| Attr { name: a.name, value: a.value.as_ref().into() }).collect());
        if before == dom.limit_rejections() {
            id
        } else {
            dom.remove(id);
            INVALID_ID
        }
    }

    fn create_comment(&self, text: StrTendril) -> NodeId {
        self.dom.borrow_mut().new_comment(text.as_ref())
    }
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> NodeId {
        self.dom.borrow_mut().new_pi(target.as_ref(), data.as_ref())
    }

    fn append(&self, parent: &NodeId, child: NodeOrText<NodeId>) {
        Self::add(&mut self.dom.borrow_mut(), *parent, None, child);
    }

    fn append_based_on_parent_node(&self, element: &NodeId, prev_element: &NodeId, child: NodeOrText<NodeId>) {
        let mut d = self.dom.borrow_mut();
        if let Some(p) = d.parent(*element) {
            Self::add(&mut d, p, Some(*element), child);
        } else {
            Self::add(&mut d, *prev_element, None, child);
        }
    }

    fn append_doctype_to_document(&self, name: StrTendril, public_id: StrTendril, system_id: StrTendril) {
        let mut d = self.dom.borrow_mut();
        let n = d.new_doctype(name.as_ref(), public_id.as_ref(), system_id.as_ref());
        d.append(self.doc, n);
    }

    fn mark_script_already_started(&self, node: &NodeId) {
        self.started.borrow_mut().insert(*node);
    }

    fn get_template_contents(&self, target: &NodeId) -> NodeId {
        if let Some(&root) = self.declarative.borrow().get(target) {
            return root;
        }
        self.dom.borrow().el(*target).and_then(|el| el.template).unwrap_or(*target)
    }

    fn same_node(&self, x: &NodeId, y: &NodeId) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, mode: QuirksMode) {
        if let Some(data) = self.dom.borrow_mut().document_data_mut(self.doc) {
            data.quirks = mode == QuirksMode::Quirks;
        }
    }

    fn append_before_sibling(&self, sibling: &NodeId, child: NodeOrText<NodeId>) {
        let mut d = self.dom.borrow_mut();
        if let Some(p) = d.parent(*sibling) {
            Self::add(&mut d, p, Some(*sibling), child);
        }
    }

    fn add_attrs_if_missing(&self, target: &NodeId, attrs: Vec<Attribute>) {
        let mut d = self.dom.borrow_mut();
        for attr in attrs {
            if d.attr_ns(*target, &attr.name.ns, &attr.name.local).is_none() {
                d.set_attr_ns(*target, attr.name, &attr.value);
            }
        }
    }

    fn associate_with_form(&self, target: &NodeId, form: &NodeId, _nodes: (&NodeId, Option<&NodeId>)) {
        self.dom.borrow_mut().associate_form(*target, *form);
    }

    fn remove_from_parent(&self, target: &NodeId) {
        self.dom.borrow_mut().detach_for_parser(*target);
        self.orphaned.borrow_mut().push(*target);
    }

    fn reparent_children(&self, node: &NodeId, new_parent: &NodeId) {
        let mut d = self.dom.borrow_mut();
        while let Some(child) = d.first_child(*node) {
            Self::add(&mut d, *new_parent, None, NodeOrText::AppendNode(child));
            if d.parent(child) == Some(*node) {
                break;
            }
        }
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &NodeId) -> bool {
        self.dom
            .borrow()
            .attr(*handle, "encoding")
            .is_some_and(|v| v.eq_ignore_ascii_case("text/html") || v.eq_ignore_ascii_case("application/xhtml+xml"))
    }

    fn allow_declarative_shadow_roots(&self, _intended_parent: &NodeId) -> bool {
        !self.fragment
    }

    fn attach_declarative_shadow(&self, location: &NodeId, template: &NodeId, attrs: &[Attribute]) -> bool {
        self.orphaned.borrow_mut().push(*template);
        let mode = match attrs
            .iter()
            .find(|a| a.name.ns == ns!() && &*a.name.local == "shadowrootmode")
            .map(|a| a.value.as_ref())
        {
            Some("open") => ShadowMode::Open,
            Some("closed") => ShadowMode::Closed,
            _ => return false,
        };
        let Some(root) = self.dom.borrow_mut().promote_template(*location, *template, mode) else {
            return false;
        };
        self.declarative.borrow_mut().insert(*template, root);
        true
    }
}

const MAX_OPEN_HANDLES: usize = 512;
const PROBE_INTERVAL: usize = 16;

struct BoundedTree {
    tree: TreeBuilder<NodeId, HtmlSink>,
    probe_after: Cell<usize>,
    overdeep_names: RefCell<Option<HashSet<LocalName>>>,
    skip_raw_end: Cell<bool>,
    rejections: Cell<u64>,
    stopped: Cell<bool>,
}

impl BoundedTree {
    fn new(tree: TreeBuilder<NodeId, HtmlSink>) -> Self {
        let rejections = tree.sink.dom.borrow().limit_rejections();
        Self {
            tree,
            probe_after: Cell::new(PROBE_INTERVAL),
            overdeep_names: RefCell::new(None),
            skip_raw_end: Cell::new(false),
            rejections: Cell::new(rejections),
            stopped: Cell::new(false),
        }
    }

    fn probe_depth(&self) {
        struct Count(Cell<usize>);
        impl Tracer for Count {
            type Handle = NodeId;
            fn trace_handle(&self, _: &NodeId) {
                self.0.set(self.0.get() + 1);
            }
        }
        let count = Count(Cell::new(0));
        self.tree.trace_handles(&count);
        // The traced handles include the formatting list and document as well as the open stack.
        if count.0.get() >= MAX_OPEN_HANDLES - PROBE_INTERVAL {
            let mut names = self.overdeep_names.borrow_mut();
            let open = names.get_or_insert_with(HashSet::new);
            open.clear();
            let held = Handles::default();
            self.tree.trace_handles(&held);
            let dom = self.tree.sink.dom.borrow();
            open.extend(held.0.into_inner().iter().filter_map(|&id| dom.el(id).map(|el| el.name.local.clone())));
        } else {
            self.overdeep_names.borrow_mut().take();
        }
        self.probe_after.set(PROBE_INTERVAL);
    }
}

impl TokenSink for BoundedTree {
    type Handle = NodeId;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<NodeId> {
        if self.stopped.get() {
            return TokenSinkResult::Continue;
        }
        let mut refresh = false;
        if let Token::TagToken(tag) = &token {
            if tag.kind == TagKind::StartTag {
                if self.overdeep_names.borrow().is_none() {
                    let until = self.probe_after.get();
                    if until == 0 {
                        self.probe_depth();
                    } else {
                        self.probe_after.set(until - 1);
                    }
                }
                if self.overdeep_names.borrow().is_some()
                    && (!is_void_name(&tag.name) || self.tree.adjusted_current_node_present_but_not_in_html_namespace())
                {
                    let raw = match tag.name.as_ref() {
                        "script" => Some(RawKind::ScriptData),
                        "title" | "textarea" => Some(RawKind::Rcdata),
                        "style" | "iframe" | "xmp" | "noembed" | "noframes" => Some(RawKind::Rawtext),
                        "plaintext" => return TokenSinkResult::Plaintext,
                        _ => None,
                    };
                    self.skip_raw_end.set(raw.is_some());
                    return raw.map_or(TokenSinkResult::Continue, TokenSinkResult::RawData);
                }
            } else {
                if self.skip_raw_end.replace(false) {
                    return TokenSinkResult::Continue;
                }
                if let Some(names) = self.overdeep_names.borrow().as_ref() {
                    if !names.contains(&tag.name) {
                        return TokenSinkResult::Continue;
                    }
                    refresh = true;
                }
            }
        }
        let result = self.tree.process_token(token, line);
        if self.tree.sink.dom.borrow().limit_rejections() != self.rejections.get() {
            self.stopped.set(true);
            return TokenSinkResult::Continue;
        }
        if refresh {
            self.probe_depth();
        }
        result
    }

    fn end(&self) {
        self.tree.end();
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.tree.adjusted_current_node_present_but_not_in_html_namespace()
    }
}

#[derive(Default)]
struct Handles(RefCell<HashSet<NodeId>>);

impl Tracer for Handles {
    type Handle = NodeId;
    fn trace_handle(&self, node: &NodeId) {
        self.0.borrow_mut().insert(*node);
    }
}

pub struct DocParser {
    tokenizer: Tokenizer<BoundedTree>,
    input: BufferQueue,
    writes: Vec<StrTendril>,
    held: HashSet<NodeId>,
    ended: bool,
    done: bool,
    scripting: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    NeedInput,
    Script(NodeId),
    Done,
}

impl DocParser {
    pub fn new(dom: SharedDom, doc: NodeId, scripting: bool) -> DocParser {
        let done = !dom.borrow().exists(doc);
        let opts = TreeBuilderOpts { scripting_enabled: scripting, ..TreeBuilderOpts::default() };
        let tokenizer = Tokenizer::new(
            BoundedTree::new(TreeBuilder::new(HtmlSink::new(dom, doc, false), opts)),
            TokenizerOpts::default(),
        );
        Self {
            tokenizer,
            input: BufferQueue::default(),
            writes: Vec::new(),
            held: HashSet::new(),
            ended: false,
            done,
            scripting,
        }
    }

    pub fn feed(&mut self, s: &str) {
        if !self.ended && !self.done {
            self.input.push_back(StrTendril::from(s));
        }
    }

    pub fn write(&mut self, s: &str) {
        if !self.done && !s.is_empty() {
            self.writes.push(StrTendril::from(s));
        }
    }

    pub fn end(&mut self) {
        self.ended = true;
    }

    pub fn step(&mut self) -> Step {
        if self.done {
            return Step::Done;
        }
        while let Some(text) = self.writes.pop() {
            self.input.push_front(text);
        }
        if !self.ended && self.input.is_empty() {
            return Step::NeedInput;
        }
        let bounded = &self.tokenizer.sink;
        let sink = &bounded.tree.sink;
        bounded.rejections.set(sink.dom.borrow().limit_rejections());
        loop {
            let result = self.tokenizer.feed(&self.input);
            if bounded.stopped.get() {
                self.input = BufferQueue::default();
                bounded.end();
                self.done = true;
                self.update_holds(None);
                return Step::Done;
            }
            match result {
                TokenizerResult::Script(id) => {
                    if self.scripting && !sink.started.borrow_mut().remove(&id) && sink.dom.borrow().connected(id) {
                        self.update_holds(Some(id));
                        return Step::Script(id);
                    }
                }
                TokenizerResult::EncodingIndicator(_) => {}
                TokenizerResult::Done if self.ended => {
                    self.tokenizer.end();
                    self.done = true;
                    self.update_holds(None);
                    return Step::Done;
                }
                TokenizerResult::Done => {
                    self.update_holds(None);
                    return Step::NeedInput;
                }
            }
        }
    }

    fn update_holds(&mut self, script: Option<NodeId>) {
        let sink = &self.tokenizer.sink.tree.sink;
        let mut d = sink.dom.borrow_mut();
        let mut next = HashSet::new();
        if !self.done {
            let handles = Handles::default();
            self.tokenizer.sink.tree.trace_handles(&handles);
            next = handles.0.into_inner();
            if let Some(script) = script {
                next.insert(script);
            }
            // A declarative template is a parser-only handle for its live shadow root.
            for (template, root) in &*sink.declarative.borrow() {
                if next.contains(template) {
                    next.insert(*root);
                }
            }
            for n in next.difference(&self.held) {
                d.hold_parser_node(*n);
            }
        }
        for n in self.held.difference(&next) {
            d.release_parser_node(*n);
        }
        for n in self.held.difference(&next) {
            if d.parent(*n).is_none() && !d.connected(*n) {
                d.reclaim_detached(*n);
            }
        }
        sink.orphaned.borrow_mut().retain(|&n| {
            if d.parent(n).is_none() {
                d.reclaim_detached(n);
            }
            d.exists(n) && d.parent(n).is_none() && !self.done
        });
        self.held = next;
    }
}

impl Drop for DocParser {
    fn drop(&mut self) {
        if !self.done {
            self.done = true;
            self.update_holds(None);
        }
    }
}

pub fn parse_fragment(dom: &SharedDom, html: &str, context: &QualName) -> NodeId {
    let (doc, fake_context, suspended) = {
        let mut d = dom.borrow_mut();
        let suspended = std::mem::replace(&mut d.mutations_suspended, true);
        let doc = d.new_document("about:blank");
        let fake_context = d.new_element(context.clone());
        if !d.exists(doc) || !d.exists(fake_context) {
            d.drop_document(doc);
            d.remove(fake_context);
            d.mutations_suspended = suspended;
            return INVALID_ID;
        }
        (doc, fake_context, suspended)
    };
    let sink = HtmlSink::new(dom.clone(), doc, true);
    let tree = TreeBuilder::new_for_fragment(sink, fake_context, None, TreeBuilderOpts::default());
    let options =
        TokenizerOpts { initial_state: Some(tree.tokenizer_state_for_context_elem(true)), ..TokenizerOpts::default() };
    let tokenizer = Tokenizer::new(BoundedTree::new(tree), options);
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    while !matches!(tokenizer.feed(&input), TokenizerResult::Done) {}
    if tokenizer.sink.stopped.get() {
        tokenizer.sink.end();
    } else {
        tokenizer.end();
    }
    tokenizer.sink.tree.sink.finish();
    let mut d = dom.borrow_mut();
    let fragment = d.new_fragment();
    if let Some(root) = d.document_element(doc) {
        while let Some(n) = d.first_child(root) {
            d.append(fragment, n);
            if d.parent(n) == Some(root) {
                break;
            }
        }
    }
    d.remove(fake_context);
    d.drop_document(doc);
    d.mutations_suspended = suspended;
    fragment
}

fn xml_name(resolver: &NamespaceResolver, name: QName<'_>, element: bool) -> Result<QualName, String> {
    let (resolved, local) = resolver.resolve(name, element);
    let local = local.as_ref();
    let prefix = name.prefix().map(|p| p.as_ref().into());
    if local.is_empty() || local.contains(':') {
        return Err("Invalid XML name".into());
    }
    let namespace = match resolved {
        ResolveResult::Unbound if !element && local == "xmlns" && prefix.is_none() => ns!(xmlns),
        ResolveResult::Unbound => ns!(),
        ResolveResult::Bound(uri) => uri.as_ref().into(),
        ResolveResult::Unknown(prefix) => return Err(format!("Unbound XML prefix: {prefix}")),
    };
    Ok(QualName::new(prefix, namespace, local.into()))
}

fn xml_start(
    d: &mut Dom,
    resolver: &NamespaceResolver,
    tag: &BytesStart<'_>,
    parent: NodeId,
    version: quick_xml::XmlVersion,
) -> Result<NodeId, String> {
    let mut attrs: Vec<Attr> = Vec::new();
    let mut expanded = HashSet::new();
    for attr in tag.attributes() {
        let attr = attr.map_err(|e| e.to_string())?;
        let name = xml_name(resolver, attr.key, false)?;
        if !expanded.insert((name.ns.clone(), name.local.clone())) {
            return Err("Duplicate XML attribute".into());
        }
        let value = attr.normalized_value(version).map_err(|e| e.to_string())?.into_owned().into_boxed_str();
        attrs.push(Attr { name, value });
    }
    let id = d.new_element(xml_name(resolver, tag.name(), true)?);
    if !d.exists(id) {
        return Ok(INVALID_ID);
    }
    let before = d.limit_rejections();
    d.init_attrs(id, attrs);
    if before != d.limit_rejections() {
        d.remove(id);
        return Ok(INVALID_ID);
    }
    d.append(parent, id);
    Ok(id)
}

fn xml_doctype(d: &mut Dom, src: &str) -> NodeId {
    fn quoted(s: &str) -> Option<(&str, &str)> {
        let s = s.trim_start();
        let quote = s.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let (value, rest) = s[1..].split_once(quote)?;
        Some((value, rest))
    }
    let s = src.trim_start();
    let end = s.find(|c: char| c.is_whitespace() || c == '[').unwrap_or(s.len());
    let (name, rest) = s.split_at(end);
    let rest = rest.trim_start();
    let (public, system) = if let Some(rest) = rest.strip_prefix("PUBLIC") {
        quoted(rest).map_or(("", ""), |(p, rest)| (p, quoted(rest).map_or("", |(s, _)| s)))
    } else if let Some(rest) = rest.strip_prefix("SYSTEM") {
        ("", quoted(rest).map_or("", |(s, _)| s))
    } else {
        ("", "")
    };
    d.new_doctype(name, public, system)
}

fn read_xml(d: &mut Dom, doc: NodeId, xml: &str) -> Result<(), String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().check_comments = true;
    reader.config_mut().expand_empty_elements = true;
    let mut parent = doc;
    let mut root = false;
    let mut doctype = false;
    let mut version = quick_xml::XmlVersion::Implicit1_0;
    let available = d.limit_rejections();
    loop {
        if d.limit_rejections() != available {
            return Ok(());
        }
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(tag) | Event::Empty(tag) => {
                if parent == doc {
                    if root {
                        return Err("Multiple XML document elements".into());
                    }
                    root = true;
                }
                parent = xml_start(d, reader.resolver(), &tag, parent, version)?;
            }
            Event::End(_) => parent = d.parent(parent).ok_or("Unexpected XML end tag")?,
            Event::Text(text) if parent == doc => {
                if !text.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
                    return Err("Text outside XML document element".into());
                }
            }
            Event::Text(text) => HtmlSink::add(
                d,
                parent,
                None,
                NodeOrText::AppendText(StrTendril::from(text.xml_content(version).as_ref())),
            ),
            Event::GeneralRef(reference) => {
                if parent == doc {
                    return Err("Reference outside XML document element".into());
                }
                let c = match reference.resolve_char_ref().map_err(|e| e.to_string())? {
                    Some(c) => c,
                    None => match reference.as_ref() {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "apos" => '\'',
                        "quot" => '"',
                        _ => return Err("Unsupported XML entity reference".into()),
                    },
                };
                let mut bytes = [0; 4];
                let text: &str = c.encode_utf8(&mut bytes);
                HtmlSink::add(d, parent, None, NodeOrText::AppendText(StrTendril::from(text)));
            }
            Event::CData(text) if parent != doc => {
                let n = d.new_cdata(text.xml_content(version).into_owned());
                d.append(parent, n);
            }
            Event::Comment(text) => {
                let n = d.new_comment(text.xml_content(version).into_owned());
                d.append(parent, n);
            }
            Event::PI(pi) => {
                let n = d.new_pi(pi.target(), pi.content().trim_start_matches([' ', '\t', '\r', '\n']));
                d.append(parent, n);
            }
            Event::DocType(decl) if !root && !doctype => {
                doctype = true;
                let n = xml_doctype(d, &decl);
                d.append(doc, n);
            }
            Event::Decl(decl) if !root && !doctype && d.first_child(doc).is_none() => {
                version = match decl.version().map_err(|e| e.to_string())?.as_ref() {
                    "1.0" => quick_xml::XmlVersion::Explicit1_0,
                    "1.1" => quick_xml::XmlVersion::Explicit1_1,
                    _ => return Err("Unsupported XML version".into()),
                };
            }
            Event::Eof => return if root && parent == doc { Ok(()) } else { Err("Incomplete XML document".into()) },
            _ => return Err("Unexpected XML content".into()),
        }
    }
}

pub fn parse_xml(dom: &SharedDom, xml: &str) -> NodeId {
    let mut d = dom.borrow_mut();
    let suspended = std::mem::replace(&mut d.mutations_suspended, true);
    let mut doc = d.new_document("about:blank");
    if !d.exists(doc) {
        d.mutations_suspended = suspended;
        return INVALID_ID;
    }
    if let Err(err) = read_xml(&mut d, doc, xml) {
        d.drop_document(doc);
        doc = d.new_document("about:blank");
        let el = d.new_element(QualName::new(
            None,
            "http://www.mozilla.org/newlayout/xml/parsererror.xml".into(),
            "parsererror".into(),
        ));
        d.set_text_content(el, &err);
        d.append(doc, el);
    }
    let kind = if d.document_element(doc).is_some_and(|n| d.el(n).is_some_and(|e| e.name.ns == ns!(svg))) {
        "image/svg+xml"
    } else {
        "application/xml"
    };
    if let Some(data) = d.document_data_mut(doc) {
        data.content_type = kind.into();
    }
    d.mutations_suspended = suspended;
    doc
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::serialize::inner_html;

    fn parse(s: &str) -> (SharedDom, NodeId) {
        let dom = SharedDom::default();
        let doc = dom.borrow_mut().new_document("about:blank");
        let mut p = DocParser::new(dom.clone(), doc, false);
        p.feed(s);
        p.end();
        assert_eq!(p.step(), Step::Done);
        (dom, doc)
    }

    #[test]
    fn reconstructs_misnested_formatting_and_fosters_table_text() {
        let (d, doc) = parse("<b><i>one</b>two</i><table>out<tr><td>in</td></tr>side</table>");
        let d = d.borrow();
        let body = d.body(doc).unwrap();
        assert_eq!(
            inner_html(&d, body),
            "<b><i>one</i></b><i>two</i>outside<table><tbody><tr><td>in</td></tr></tbody></table>"
        );
    }

    #[test]
    fn writes_splice_in_fifo_order_and_nested_scripts_pause() {
        let dom = SharedDom::default();
        let doc = dom.borrow_mut().new_document("about:blank");
        let mut p = DocParser::new(dom.clone(), doc, true);
        p.feed("<body>before<script>outer</script>after");
        p.end();
        let Step::Script(outer) = p.step() else {
            panic!("outer script did not pause");
        };
        assert_eq!(dom.borrow_mut().text_content(outer), "outer");
        p.write("<i>written");
        p.write("<script>inner</script></i>");
        let Step::Script(inner) = p.step() else {
            panic!("inner script did not pause");
        };
        assert_eq!(dom.borrow_mut().text_content(inner), "inner");
        p.write("!");
        assert_eq!(p.step(), Step::Done);
        let d = dom.borrow();
        assert_eq!(
            inner_html(&d, d.body(doc).unwrap()),
            "before<script>outer</script><i>written<script>inner</script>!</i>after"
        );
    }

    #[test]
    fn observer_backlog_does_not_stop_parsing_at_a_long_script() {
        let dom = SharedDom::default();
        let doc = dom.borrow_mut().new_document("about:blank");
        dom.borrow_mut().observe(doc, true);
        let mut parser = DocParser::new(dom.clone(), doc, false);
        let chunk = "a".repeat(4096);
        parser.feed("<head><script>");
        for _ in 0..128 {
            parser.feed(&chunk);
            assert_eq!(parser.step(), Step::NeedInput);
        }
        parser.feed("</script><body><main>parsed</main>");
        parser.end();
        assert_eq!(parser.step(), Step::Done);
        let d = dom.borrow();
        assert_eq!(d.text_content(d.body(doc).unwrap()), "parsed");
        assert_eq!(d.limit_rejections(), 0);
    }

    #[test]
    fn fragment_preserves_row_and_option_tokenization_contexts() {
        let d = SharedDom::default();
        let row = parse_fragment(&d, "<td>A<td>B", &html_name("tr"));
        let choices = parse_fragment(&d, "<option>one<option>two", &html_name("select"));
        let opt = parse_fragment(&d, "one &amp; two", &html_name("option"));
        let d = d.borrow();
        assert_eq!(inner_html(&d, row), "<td>A</td><td>B</td>");
        assert_eq!(inner_html(&d, choices), "<option>one</option><option>two</option>");
        assert_eq!(d.text_content(opt), "one & two");
    }

    #[test]
    fn declarative_shadow_content_and_fostered_form_association_survive_parse() {
        let (d, doc) = parse(
            "<div id=h><template shadowrootmode=open><slot></slot></template><b id=l></b></div><table><form id=f><input id=i></table>",
        );
        let d = d.borrow();
        let host = d.by_id(doc, "h").unwrap();
        let light = d.by_id(doc, "l").unwrap();
        let shadow = d.el(host).unwrap().shadow.unwrap();
        assert_eq!(d.document_of(shadow), Some(doc));
        assert_eq!(d.flat_children(host), [d.slot_of(light).unwrap()]);
        assert_eq!(d.form_owner(d.by_id(doc, "i").unwrap()), d.by_id(doc, "f"));
    }

    #[test]
    fn deep_markup_can_be_walked_and_reclaimed_without_recursing() {
        let mut input = "<span>".repeat(100_000);
        input.push('x');
        let (d, doc) = parse(&input);
        let mut d = d.borrow_mut();
        let body = d.body(doc).unwrap();
        assert!(d.descendants(body).count() <= MAX_OPEN_HANDLES + 1);
        assert_eq!(d.text_content(body), "x");
        d.drop_document(doc);
        assert_eq!(d.node_count(), 0);
    }

    #[test]
    fn deep_html_keeps_text_and_resumes_normal_markup_after_closing() {
        let start = std::time::Instant::now();
        let source = format!(
            "{}deep{}{}</body>",
            "<div>".repeat(200_000),
            "</p>".repeat(200_000),
            "</div>".repeat(MAX_OPEN_HANDLES) + "<b id=rest>rest</b>"
        );
        let (d, doc) = parse(&source);
        let d = d.borrow();
        let rest = d.by_id(doc, "rest").unwrap();
        assert_eq!(d.parent(rest), d.body(doc));
        assert_eq!(d.text_content(d.body(doc).unwrap()), "deeprest");
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn html_parser_discards_remaining_nodes_after_dom_limit() {
        let d = SharedDom::default();
        let doc = d.borrow_mut().new_document("about:blank");
        d.borrow_mut().max_nodes = 8;
        let mut parser = DocParser::new(d.clone(), doc, false);
        parser.feed("<main><span>kept</span><p><i>discard</i></p><script>never</script></main>");
        parser.end();
        assert_eq!(parser.step(), Step::Done);
        let d = d.borrow();
        assert_eq!(d.text_content(d.body(doc).unwrap()), "kept");
        assert_eq!(d.limit_rejections(), 1);
    }

    #[test]
    fn xml_resolves_namespaces_and_preserves_cdata_and_entities() {
        let d = SharedDom::default();
        let doc = parse_xml(
            &d,
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:p='urn:x'><p:g p:id='&amp;'><![CDATA[<]]>&gt;</p:g></svg>",
        );
        let d = d.borrow();
        let svg = d.document_element(doc).unwrap();
        let g = d.first_child(svg).unwrap();
        assert_eq!(&*d.el(svg).unwrap().name.ns, "http://www.w3.org/2000/svg");
        assert_eq!(&*d.el(g).unwrap().name.ns, "urn:x");
        assert_eq!(d.attr_ns(g, "urn:x", "id"), Some("&"));
        assert_eq!(d.text_content(g), "<>");
        assert!(matches!(d.kind(d.first_child(g).unwrap()), Kind::Cdata(_)));
    }
}
