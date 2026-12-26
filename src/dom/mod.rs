pub mod parse;
pub mod select;
pub mod serialize;
pub mod style;

use compact_str::CompactString;
use html5ever::{LocalName, QualName, ns};
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Copy, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct NodeId(pub NonZeroU32);

impl NodeId {
    pub fn new(n: u32) -> Option<NodeId> {
        NonZeroU32::new(n).map(Self)
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }
}

pub type SharedDom = Rc<RefCell<Dom>>;

#[derive(Clone)]
pub struct DocData {
    pub url: String,
    pub quirks: bool,
    pub content_type: String,
}

#[derive(Clone)]
pub enum Kind {
    Document(Box<DocData>),
    Doctype { name: LocalName, public: LocalName, system: LocalName },
    Text(CompactString),
    Comment(CompactString),
    Cdata(CompactString),
    Pi { target: LocalName, data: CompactString },
    Fragment { host: Option<NodeId>, shadow: Option<ShadowMode> },
    Element(Box<Element>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowMode {
    Open,
    Closed,
}

#[derive(Clone)]
pub struct Attr {
    pub name: QualName,
    pub value: Box<str>,
}

#[derive(Clone)]
pub struct Element {
    pub name: QualName,
    pub attrs: Vec<Attr>,
    pub shadow: Option<NodeId>,
    pub template: Option<NodeId>,
    pub form: Option<Box<FormState>>,
}

#[derive(Clone, Debug)]
pub struct UploadedFile {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime: i64,
    pub mtime_nsec: i64,
}

#[derive(Default, Clone)]
pub struct FormState {
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub selected: Option<bool>,
    pub indeterminate: bool,
    pub files: Vec<UploadedFile>,
    pub custom_validity: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutKind {
    Attr,
    Text,
    Child,
}

#[derive(Default)]
struct Observation {
    mask: u8,
    records: Vec<Mutation>,
}

pub(crate) const OBS_ALL: u8 = 31;

impl MutKind {
    fn interest(self) -> u8 {
        match self {
            Self::Child => 1,
            Self::Attr => 2,
            Self::Text => 4,
        }
    }

    fn old_value(self) -> u8 {
        match self {
            Self::Child => 0,
            Self::Attr => 8,
            Self::Text => 16,
        }
    }
}

pub struct Mutation {
    pub kind: MutKind,
    pub target: NodeId,
    pub added: Vec<NodeId>,
    pub removed: Vec<NodeId>,
    pub prev: Option<NodeId>,
    pub next: Option<NodeId>,
    pub attr: Option<(String, String)>,
    pub old: Option<String>,
}

impl Mutation {
    fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + (self.added.capacity() + self.removed.capacity()) * std::mem::size_of::<NodeId>()
            + self.attr.as_ref().map_or(0, |(name, ns)| name.capacity() + ns.capacity())
            + self.old.as_ref().map_or(0, String::capacity)
    }

    fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::once(self.target)
            .chain(self.added.iter().copied())
            .chain(self.removed.iter().copied())
            .chain(self.prev)
            .chain(self.next)
    }
}

struct Node {
    parent: Option<NodeId>,
    first: Option<NodeId>,
    last: Option<NodeId>,
    prev: Option<NodeId>,
    next: Option<NodeId>,
    kind: Kind,
}

const EMPTY: Kind = Kind::Fragment { host: None, shadow: None };
static MISSING: Kind = EMPTY;
const INVALID_ID: NodeId = NodeId(NonZeroU32::MAX);
const ID_BLOCK: usize = 1024;
const MAX_NODES: usize = 2_000_000;
const MAX_DATA: usize = 128 * 1024 * 1024;
const MAX_MUTATION_DATA: usize = 16 * 1024 * 1024;
const MAX_STYLE_CHANGES: usize = 128;
const MAX_STYLE_OLD_VALUE: usize = 1024;

pub(crate) enum StyleChange {
    Attr { node: NodeId, name: LocalName, old: Option<Box<str>> },
    Tree { parent: NodeId, root: NodeId },
    Text { node: NodeId },
    State { node: NodeId },
    Reset,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DomLimit;

impl std::fmt::Display for DomLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DOM storage limit exceeded")
    }
}
impl std::error::Error for DomLimit {}

fn name_bytes(name: &QualName) -> usize {
    name.ns.len() + name.local.len() + name.prefix.as_ref().map_or(0, |prefix| prefix.len())
}

fn attr_bytes(attr: &Attr) -> usize {
    std::mem::size_of::<Attr>() + name_bytes(&attr.name) + attr.value.len()
}

fn form_bytes(form: &FormState) -> usize {
    form.value.as_ref().map_or(0, String::len) + form.custom_validity.len()
}

fn kind_bytes(kind: &Kind) -> usize {
    match kind {
        Kind::Document(d) => d.url.len(),
        Kind::Doctype { name, public, system } => name.len() + public.len() + system.len(),
        Kind::Text(s) | Kind::Comment(s) | Kind::Cdata(s) => s.len(),
        Kind::Pi { target, data } => target.len() + data.len(),
        Kind::Fragment { .. } => 0,
        Kind::Element(el) => {
            name_bytes(&el.name)
                + el.attrs.iter().map(attr_bytes).sum::<usize>()
                + el.form.as_deref().map_or(0, form_bytes)
        }
    }
}

struct IdBlock {
    slots: [u32; ID_BLOCK],
    count: u16,
}

impl IdBlock {
    fn new() -> Self {
        Self { slots: [0; ID_BLOCK], count: 0 }
    }
}

fn id_position(id: NodeId) -> (usize, usize) {
    let index = (id.get() - 1) as usize;
    (index / ID_BLOCK, index % ID_BLOCK)
}

impl Node {
    fn new(kind: Kind) -> Self {
        Self { parent: None, first: None, last: None, prev: None, next: None, kind }
    }
}

enum IdHits {
    One(NodeId),
    Many(Vec<NodeId>),
}

type IdIndex = HashMap<Box<str>, IdHits>;

fn explicit_form_name(el: &Element) -> Option<&str> {
    el.attrs
        .iter()
        .find(|a| a.name.ns == ns!() && &*a.name.local == "form" && !a.value.is_empty())
        .map(|a| a.value.as_ref())
}

fn index_add(index: &mut IdIndex, value: &str, id: NodeId) {
    match index.get_mut(value) {
        Some(hits @ IdHits::One(_)) => {
            if let IdHits::One(first) = *hits {
                *hits = IdHits::Many(vec![first, id]);
            }
        }
        Some(IdHits::Many(hits)) => hits.push(id),
        None => {
            index.insert(value.into(), IdHits::One(id));
        }
    }
}

fn index_remove(index: &mut IdIndex, value: &str, id: NodeId) {
    match index.get_mut(value) {
        Some(IdHits::One(_)) => {
            index.remove(value);
        }
        Some(hits @ IdHits::Many(_)) => {
            if let IdHits::Many(ids) = hits {
                if let Some(i) = ids.iter().position(|&n| n == id) {
                    ids.swap_remove(i);
                }
                if ids.len() == 1 {
                    *hits = IdHits::One(ids[0]);
                }
            }
        }
        None => {}
    }
}

pub struct Dom {
    nodes: Vec<Node>,
    // IDs are monotonic; empty index blocks and freed arena slots are reclaimed.
    ids_by_block: Vec<Option<Box<IdBlock>>>,
    first_id_block: usize,
    next_id: u32,
    free: Option<NonZeroU32>,
    count: usize,
    data_bytes: usize,
    max_nodes: usize,
    max_data: usize,
    rejections: u64,
    pins: HashMap<NodeId, usize>,
    parser_pins: HashMap<NodeId, usize>,
    ids: RefCell<IdIndex>,
    ids_dirty: Cell<bool>,
    parser_forms: HashMap<NodeId, NodeId>,
    radio_off: HashSet<NodeId>,
    option_off: HashSet<NodeId>,
    radio_selection: HashMap<(NodeId, Option<NodeId>, LocalName), NodeId>,
    explicit_radios: HashMap<Box<str>, HashMap<NodeId, Option<NodeId>>>,
    option_selection: HashMap<NodeId, NodeId>,
    clickable: HashSet<NodeId>,
    defined: HashSet<NodeId>,
    pub focus: Option<NodeId>,
    focus_visible: bool,
    ui_state: HashMap<NodeId, u8>,
    missing_form: FormState,
    version: u64,
    style_version: u64,
    tree_version: u64,
    style_changes: VecDeque<StyleChange>,
    top_document: Option<NodeId>,
    owner_documents: HashMap<NodeId, NodeId>,
    mutations_suspended: bool,
    mutations: HashMap<NodeId, Observation>,
    mutation_bytes: usize,
    mutation_pins: HashMap<NodeId, usize>,
    pending_reclaim: HashSet<NodeId>,
}

impl Default for Dom {
    fn default() -> Self {
        Self::new()
    }
}

impl Dom {
    pub fn new() -> Dom {
        Self {
            nodes: Vec::new(),
            ids_by_block: Vec::new(),
            first_id_block: 0,
            next_id: 1,
            free: None,
            count: 0,
            data_bytes: 0,
            max_nodes: MAX_NODES,
            max_data: MAX_DATA,
            rejections: 0,
            pins: HashMap::new(),
            parser_pins: HashMap::new(),
            ids: RefCell::new(HashMap::new()),
            ids_dirty: Cell::new(false),
            parser_forms: HashMap::new(),
            radio_off: HashSet::new(),
            option_off: HashSet::new(),
            radio_selection: HashMap::new(),
            explicit_radios: HashMap::new(),
            option_selection: HashMap::new(),
            clickable: HashSet::new(),
            defined: HashSet::new(),
            focus: None,
            focus_visible: true,
            ui_state: HashMap::new(),
            missing_form: FormState::default(),
            version: 0,
            style_version: 0,
            tree_version: 0,
            style_changes: VecDeque::new(),
            top_document: None,
            owner_documents: HashMap::new(),
            mutations_suspended: false,
            mutations: HashMap::new(),
            mutation_bytes: 0,
            mutation_pins: HashMap::new(),
            pending_reclaim: HashSet::new(),
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }
    pub fn style_version(&self) -> u64 {
        self.style_version
    }
    pub(crate) fn tree_version(&self) -> u64 {
        self.tree_version
    }
    pub fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    pub(crate) fn style_changes_since(&self, version: u64) -> Option<impl Iterator<Item = &StyleChange>> {
        let gap = usize::try_from(self.style_version.wrapping_sub(version)).ok()?;
        let skip = self.style_changes.len().checked_sub(gap)?;
        Some(self.style_changes.iter().skip(skip))
    }

    fn note_style(&mut self, change: StyleChange) {
        self.bump();
        self.style_version = self.style_version.wrapping_add(1);
        if self.style_changes.len() == MAX_STYLE_CHANGES {
            self.style_changes.pop_front();
        }
        self.style_changes.push_back(change);
    }

    fn bump_style(&mut self) {
        self.note_style(StyleChange::Reset);
    }

    fn note_tree(&mut self, parent: NodeId, root: NodeId) {
        if self.node(root).is_some_and(|node| matches!(node.kind, Kind::Element(_)) || node.first.is_some()) {
            self.tree_version = self.tree_version.wrapping_add(1);
        }
        self.note_style(StyleChange::Tree { parent, root });
    }

    pub fn limit_rejections(&self) -> u64 {
        self.rejections
    }

    pub fn try_mutation<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> Result<T, DomLimit> {
        let before = self.rejections;
        let result = f(self);
        if before == self.rejections { Ok(result) } else { Err(DomLimit) }
    }

    fn fits(&mut self, nodes: usize, old: usize, new: usize) -> bool {
        let ids_left = (u32::MAX - self.next_id) as usize;
        if nodes <= ids_left
            && nodes <= self.max_nodes.saturating_sub(self.count)
            && new <= self.max_data.saturating_sub(self.data_bytes - old)
        {
            true
        } else {
            self.rejections = self.rejections.wrapping_add(1);
            false
        }
    }

    fn resize_data(&mut self, old: usize, new: usize) -> bool {
        if !self.fits(0, old, new) {
            return false;
        }
        self.data_bytes = self.data_bytes - old + new;
        true
    }

    fn alloc(&mut self, kind: Kind) -> NodeId {
        let bytes = kind_bytes(&kind);
        if !self.fits(1, 0, bytes) {
            return INVALID_ID;
        }
        let id = NodeId(NonZeroU32::new(self.next_id).expect("nonzero next ID"));
        self.data_bytes += bytes;
        self.next_id += 1;
        let (block, offset) = id_position(id);
        let block = block - self.first_id_block;
        if block == self.ids_by_block.len() {
            if let Some(last) = self.ids_by_block.last_mut()
                && last.as_ref().is_some_and(|p| p.count == 0)
            {
                *last = None;
            }
            self.ids_by_block.push(None);
        }
        let index = self.ids_by_block[block].get_or_insert_with(|| Box::new(IdBlock::new()));
        let slot = if let Some(free) = self.free {
            let node = &mut self.nodes[(free.get() - 1) as usize];
            self.free = node.next.map(|id| id.0);
            *node = Node::new(kind);
            free.get()
        } else {
            self.nodes.push(Node::new(kind));
            self.nodes.len() as u32
        };
        index.slots[offset] = slot;
        index.count += 1;
        self.count += 1;
        id
    }

    fn slot(&self, id: NodeId) -> Option<usize> {
        let (block, offset) = id_position(id);
        let block = block.checked_sub(self.first_id_block)?;
        self.ids_by_block.get(block)?.as_ref()?.slots[offset].checked_sub(1).map(|n| n as usize)
    }

    fn live_ids(&self) -> impl Iterator<Item = (NodeId, usize)> + '_ {
        self.ids_by_block.iter().enumerate().map(|(block, page)| (self.first_id_block + block, page)).flat_map(
            |(block, page)| {
                page.iter().flat_map(move |p| {
                    p.slots.iter().enumerate().filter_map(move |(offset, &slot)| {
                        let idx = slot.checked_sub(1)? as usize;
                        let id = NodeId::new((block * ID_BLOCK + offset + 1) as u32)?;
                        Some((id, idx))
                    })
                })
            },
        )
    }

    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(self.slot(id)?)
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let slot = self.slot(id)?;
        self.nodes.get_mut(slot)
    }

    pub fn new_document(&mut self, url: &str) -> NodeId {
        self.alloc(Kind::Document(Box::new(DocData {
            url: url.into(),
            quirks: false,
            content_type: "text/html".into(),
        })))
    }

    pub fn document_data_mut(&mut self, doc: NodeId) -> Option<&mut DocData> {
        match &mut self.node_mut(doc)?.kind {
            Kind::Document(d) => Some(d),
            _ => None,
        }
    }

    pub fn set_document_url(&mut self, doc: NodeId, url: &str) {
        let Kind::Document(data) = self.kind(doc) else {
            return;
        };
        if data.url == url {
            return;
        }
        if !self.resize_data(data.url.len(), url.len()) {
            return;
        }
        let Some(d) = self.document_data_mut(doc) else {
            return;
        };
        let hash_changed = d.url.split_once('#').map(|(_, hash)| hash) != url.split_once('#').map(|(_, hash)| hash);
        d.url = url.into();
        if hash_changed {
            self.bump_style();
        } else {
            self.bump();
        }
    }

    pub fn documents(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.live_ids().filter_map(|(id, slot)| matches!(&self.nodes[slot].kind, Kind::Document(_)).then_some(id))
    }

    pub fn set_top_document(&mut self, doc: NodeId) {
        if matches!(self.kind(doc), Kind::Document(_)) {
            self.top_document = Some(doc);
        }
    }

    pub fn set_owner_document(&mut self, node: NodeId, doc: NodeId) {
        if self.exists(node) && matches!(self.kind(doc), Kind::Document(_)) {
            self.owner_documents.insert(node, doc);
        }
    }

    pub fn new_element(&mut self, name: QualName) -> NodeId {
        let template = name.ns == ns!(html) && &*name.local == "template";
        if template && !self.fits(2, 0, name_bytes(&name)) {
            return INVALID_ID;
        }
        let id = self.alloc(Kind::Element(Box::new(Element {
            name,
            attrs: Vec::new(),
            shadow: None,
            template: None,
            form: None,
        })));
        if template && self.exists(id) {
            let content = self.alloc(Kind::Fragment { host: Some(id), shadow: None });
            if let Some(el) = self.raw_el_mut(id) {
                el.template = Some(content);
            }
        }
        id
    }

    pub fn new_text(&mut self, s: impl Into<String>) -> NodeId {
        self.alloc(Kind::Text(CompactString::from(s.into())))
    }
    pub(crate) fn new_text_str(&mut self, s: &str) -> NodeId {
        if !self.fits(1, 0, s.len()) {
            return INVALID_ID;
        }
        self.alloc(Kind::Text(CompactString::new(s)))
    }
    pub fn new_comment(&mut self, s: impl Into<String>) -> NodeId {
        self.alloc(Kind::Comment(CompactString::from(s.into())))
    }
    pub fn new_fragment(&mut self) -> NodeId {
        self.alloc(EMPTY)
    }
    pub fn new_doctype(
        &mut self,
        name: impl Into<String>,
        public: impl Into<String>,
        system: impl Into<String>,
    ) -> NodeId {
        self.alloc(Kind::Doctype {
            name: LocalName::from(name.into().as_str()),
            public: LocalName::from(public.into().as_str()),
            system: LocalName::from(system.into().as_str()),
        })
    }
    pub fn new_pi(&mut self, target: impl Into<String>, data: impl Into<String>) -> NodeId {
        self.alloc(Kind::Pi { target: LocalName::from(target.into().as_str()), data: CompactString::from(data.into()) })
    }
    pub fn new_cdata(&mut self, s: impl Into<String>) -> NodeId {
        self.alloc(Kind::Cdata(CompactString::from(s.into())))
    }

    pub fn attach_shadow(&mut self, host: NodeId, mode: ShadowMode) -> Option<NodeId> {
        if !self.can_attach_shadow(host) {
            return None;
        }
        let root = self.alloc(Kind::Fragment { host: Some(host), shadow: Some(mode) });
        if !self.exists(root) {
            return None;
        }
        self.raw_el_mut(host)?.shadow = Some(root);
        self.note_tree(host, root);
        Some(root)
    }

    fn can_attach_shadow(&self, host: NodeId) -> bool {
        self.el(host).is_some_and(|el| {
            el.shadow.is_none()
                && el.name.ns == ns!(html)
                && (el.name.local.contains('-')
                    || matches!(
                        &*el.name.local,
                        "article"
                            | "aside"
                            | "blockquote"
                            | "body"
                            | "div"
                            | "footer"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "header"
                            | "main"
                            | "nav"
                            | "p"
                            | "section"
                            | "span"
                    ))
        })
    }

    pub(super) fn promote_template(&mut self, host: NodeId, template: NodeId, mode: ShadowMode) -> Option<NodeId> {
        if !self.can_attach_shadow(host) {
            return None;
        }
        let root = self.raw_el_mut(template)?.template.take()?;
        self.node_mut(root)?.kind = Kind::Fragment { host: Some(host), shadow: Some(mode) };
        self.raw_el_mut(host)?.shadow = Some(root);
        self.note_tree(host, root);
        Some(root)
    }

    pub fn exists(&self, id: NodeId) -> bool {
        self.slot(id).is_some()
    }
    pub fn kind(&self, id: NodeId) -> &Kind {
        self.node(id).map_or(&MISSING, |n| &n.kind)
    }
    pub fn el(&self, id: NodeId) -> Option<&Element> {
        match self.kind(id) {
            Kind::Element(el) => Some(el),
            _ => None,
        }
    }
    fn raw_el_mut(&mut self, id: NodeId) -> Option<&mut Element> {
        match &mut self.node_mut(id)?.kind {
            Kind::Element(el) => Some(el),
            _ => None,
        }
    }
    pub fn el_mut(&mut self, id: NodeId) -> Option<&mut Element> {
        self.el(id)?;
        self.ids_dirty.set(true);
        self.bump_style();
        self.raw_el_mut(id)
    }
    pub fn tag(&self, id: NodeId) -> &str {
        self.el(id).map_or("", |el| &el.name.local)
    }
    pub fn is_html(&self, id: NodeId, tag: &str) -> bool {
        self.el(id).is_some_and(|el| el.name.ns == ns!(html) && &*el.name.local == tag)
    }
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.parent
    }
    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.first
    }
    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.last
    }
    pub fn prev(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.prev
    }
    pub fn next(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.next
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.first_child(id), |&n| self.next(n))
    }

    fn next_in_tree(&self, id: NodeId, root: NodeId) -> Option<NodeId> {
        self.after_subtree(id, self.node(id)?, root)
    }

    fn after_subtree<'a>(&'a self, mut id: NodeId, mut node: &'a Node, root: NodeId) -> Option<NodeId> {
        while id != root {
            if let Some(next) = node.next {
                return Some(next);
            }
            id = node.parent?;
            if id == root {
                break;
            }
            node = self.node(id)?;
        }
        None
    }

    fn descendant_nodes(&self, root: NodeId) -> impl Iterator<Item = (NodeId, &Node)> + '_ {
        let entry = move |id| self.node(id).map(|node| (id, node));
        std::iter::successors(self.first_child(root).and_then(entry), move |&(id, node)| {
            node.first.or_else(|| self.after_subtree(id, node, root)).and_then(entry)
        })
    }

    pub fn descendants(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.descendant_nodes(root).map(|(id, _)| id)
    }

    pub(super) fn descendant_elements(&self, root: NodeId) -> impl Iterator<Item = (NodeId, &Element)> + '_ {
        self.descendant_nodes(root).filter_map(|(id, node)| match &node.kind {
            Kind::Element(el) => Some((id, el.as_ref())),
            _ => None,
        })
    }

    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.parent(id), |&n| self.parent(n))
    }

    pub(super) fn shadow_host(&self, id: NodeId) -> Option<NodeId> {
        match self.kind(id) {
            Kind::Fragment { host, shadow: Some(_) } => *host,
            _ => None,
        }
    }

    pub fn assigned(&self, slot: NodeId) -> Vec<NodeId> {
        let Some((host, name)) = self.assignment_source(slot) else {
            return Vec::new();
        };
        self.children(host).filter(|&n| self.slot_name(n) == Some(name)).collect()
    }

    fn assignment_source(&self, slot: NodeId) -> Option<(NodeId, &str)> {
        if !self.is_html(slot, "slot") {
            return None;
        }
        let root = self.root(slot);
        let host = self.shadow_host(root)?;
        let name = self.attr(slot, "name").unwrap_or("");
        (self.named_slot(root, name) == Some(slot)).then_some((host, name))
    }

    fn named_slot(&self, root: NodeId, name: &str) -> Option<NodeId> {
        self.descendants(root).find(|&n| self.is_html(n, "slot") && self.attr(n, "name").unwrap_or("") == name)
    }

    fn slot_name(&self, id: NodeId) -> Option<&str> {
        match self.kind(id) {
            Kind::Element(_) => Some(self.attr(id, "slot").unwrap_or("")),
            Kind::Text(_) | Kind::Cdata(_) => Some(""),
            _ => None,
        }
    }

    pub fn slot_of(&self, id: NodeId) -> Option<NodeId> {
        let shadow = self.el(self.parent(id)?)?.shadow?;
        self.named_slot(shadow, self.slot_name(id)?)
    }

    pub fn flat_children(&self, id: NodeId) -> Vec<NodeId> {
        if let Some(root) = self.el(id).and_then(|el| el.shadow) {
            return self.children(root).collect();
        }
        if self.is_html(id, "slot") {
            let assigned = self.assigned(id);
            if !assigned.is_empty() {
                return assigned;
            }
        }
        self.children(id).collect()
    }

    pub fn flat_parent(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.parent(id)?;
        if let Some(host) = self.shadow_host(parent) {
            return Some(host);
        }
        if self.el(parent).is_some_and(|el| el.shadow.is_some()) {
            return self.slot_of(id);
        }
        if let Some((host, name)) = self.assignment_source(parent)
            && self.children(host).any(|n| self.slot_name(n) == Some(name))
        {
            return None;
        }
        Some(parent)
    }

    pub fn root(&self, id: NodeId) -> NodeId {
        self.ancestors(id).last().unwrap_or(id)
    }

    pub fn document_of(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            let root = self.root(id);
            if matches!(self.kind(root), Kind::Document(_)) {
                return Some(root);
            }
            id = self.shadow_host(root)?;
        }
    }

    pub fn connected(&self, id: NodeId) -> bool {
        self.document_of(id).is_some()
    }

    pub(crate) fn owner_document(&self, id: NodeId) -> Option<NodeId> {
        self.document_of(id).or_else(|| {
            std::iter::successors(Some(id), |&n| self.owner_parent(n)).find_map(|n| {
                if matches!(self.kind(n), Kind::Document(_)) {
                    Some(n)
                } else {
                    self.owner_documents.get(&n).copied().filter(|&doc| self.exists(doc))
                }
            })
        })
    }

    fn observed_doc(&self, target: NodeId, kind: MutKind) -> Option<NodeId> {
        if self.mutations_suspended || self.mutations.is_empty() {
            return None;
        }
        let doc = self.owner_document(target).or(self.top_document).or_else(|| self.documents().next())?;
        let mask = self.mutations.get(&doc)?.mask;
        (mask & kind.interest() != 0).then_some(doc)
    }

    fn capture_old_value(&self, doc: Option<NodeId>, kind: MutKind, len: usize) -> bool {
        doc.and_then(|doc| self.mutations.get(&doc)).is_some_and(|obs| obs.mask & kind.old_value() != 0)
            && len + std::mem::size_of::<Mutation>() <= MAX_MUTATION_DATA - self.mutation_bytes
    }

    pub fn contains(&self, a: NodeId, b: NodeId) -> bool {
        self.exists(a) && (a == b || self.ancestors(b).any(|p| p == a))
    }

    pub fn compare(&self, a: NodeId, b: NodeId) -> Ordering {
        if a == b {
            return Ordering::Equal;
        }
        let path = |n| self.ancestors(n).fold((n, 0), |(_, depth), p| (p, depth + 1));
        let (ra, da) = path(a);
        let (rb, db) = path(b);
        if ra != rb {
            return ra.cmp(&rb);
        }
        let mut x = a;
        let mut y = b;
        for _ in db..da {
            x = self.parent(x).unwrap_or(ra);
        }
        for _ in da..db {
            y = self.parent(y).unwrap_or(rb);
        }
        if x == y {
            return da.cmp(&db);
        }
        while let (Some(px), Some(py)) = (self.parent(x), self.parent(y)) {
            if px == py {
                break;
            }
            x = px;
            y = py;
        }
        if std::iter::successors(self.next(x), |&n| self.next(n)).any(|n| n == y) {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    }

    pub fn attr(&self, id: NodeId, local: &str) -> Option<&str> {
        self.attr_ns(id, "", local)
    }

    pub(super) fn attr_ns(&self, id: NodeId, ns: &str, local: &str) -> Option<&str> {
        self.el(id)?.attrs.iter().find(|attr| &*attr.name.local == local && &*attr.name.ns == ns).map(|a| &*a.value)
    }

    pub fn text_content(&self, id: NodeId) -> String {
        match self.kind(id) {
            Kind::Text(s) | Kind::Comment(s) | Kind::Cdata(s) | Kind::Pi { data: s, .. } => {
                return s.as_str().to_owned();
            }
            Kind::Element(_) | Kind::Fragment { .. } => {}
            _ => return String::new(),
        }
        let mut text = String::new();
        for n in self.descendants(id) {
            if let Kind::Text(s) | Kind::Cdata(s) = self.kind(n) {
                text.push_str(s);
            }
        }
        text
    }

    pub fn by_id(&self, root: NodeId, id: &str) -> Option<NodeId> {
        self.visit_id(root, id, |_| true)
    }

    pub(super) fn visit_id(&self, root: NodeId, id: &str, mut visit: impl FnMut(NodeId) -> bool) -> Option<NodeId> {
        if id.is_empty() || !self.exists(root) {
            return None;
        }
        if self.ids_dirty.replace(false) {
            let mut index = self.ids.borrow_mut();
            index.clear();
            for (n, _) in self.live_ids() {
                if let Some(value) = self.attr(n, "id").filter(|s| !s.is_empty()) {
                    index_add(&mut index, value, n);
                }
            }
        }
        let in_scope = |n| n != root && self.contains(root, n);
        match self.ids.borrow().get(id)? {
            IdHits::One(n) => (in_scope(*n) && visit(*n)).then_some(*n),
            IdHits::Many(nodes) if nodes.len() > 8 => {
                self.descendants(root).find(|&n| self.attr(n, "id") == Some(id) && visit(n))
            }
            IdHits::Many(nodes) => {
                let mut in_order: Vec<_> = nodes.iter().copied().filter(|&n| in_scope(n)).collect();
                in_order.sort_unstable_by(|&a, &b| self.compare(a, b));
                in_order.into_iter().find(|&n| visit(n))
            }
        }
    }

    pub fn document_element(&self, doc: NodeId) -> Option<NodeId> {
        self.children(doc).find(|&n| self.el(n).is_some())
    }

    pub fn head(&self, doc: NodeId) -> Option<NodeId> {
        self.children(self.document_element(doc)?).find(|&n| self.is_html(n, "head"))
    }

    pub fn body(&self, doc: NodeId) -> Option<NodeId> {
        self.children(self.document_element(doc)?).find(|&n| self.is_html(n, "body") || self.is_html(n, "frameset"))
    }

    pub fn title(&self, doc: NodeId) -> String {
        let Some(root) = self.document_element(doc) else {
            return String::new();
        };
        let title = if self.el(root).is_some_and(|el| el.name.ns == ns!(svg)) {
            self.children(root)
                .find(|&n| self.el(n).is_some_and(|el| el.name.ns == ns!(svg) && &*el.name.local == "title"))
        } else {
            self.descendants(doc).find(|&n| self.is_html(n, "title"))
        };
        title.map_or_else(String::new, |n| collapse_space(&self.text_content(n)))
    }

    fn owner_parent(&self, id: NodeId) -> Option<NodeId> {
        self.parent(id).or_else(|| match self.kind(id) {
            Kind::Fragment { host, .. } => *host,
            _ => None,
        })
    }

    fn lifetime_root(&self, mut id: NodeId) -> NodeId {
        while let Some(parent) = self.owner_parent(id) {
            id = parent;
        }
        id
    }

    fn owned_first(&self, id: NodeId) -> Option<NodeId> {
        self.first_child(id).or_else(|| self.el(id).and_then(|el| el.template.or(el.shadow)))
    }

    fn owned_next(&self, id: NodeId) -> Option<NodeId> {
        if let Some(sibling) = self.next(id) {
            return Some(sibling);
        }
        let el = self.el(self.owner_parent(id)?)?;
        if self.parent(id).is_some() {
            el.template.or(el.shadow)
        } else if el.template == Some(id) {
            el.shadow
        } else {
            None
        }
    }

    fn insertable(&self, parent: NodeId, child: NodeId, before: Option<NodeId>) -> bool {
        if parent == child || !self.exists(child) || !self.exists(parent) {
            return false;
        }
        if !matches!(self.kind(parent), Kind::Document(_) | Kind::Element(_) | Kind::Fragment { .. })
            || matches!(self.kind(child), Kind::Document(_) | Kind::Fragment { shadow: Some(_), .. })
        {
            return false;
        }
        if before.is_some_and(|n| self.parent(n) != Some(parent)) {
            return false;
        }
        if self.owned_first(child).is_some() {
            let mut current = Some(parent);
            while let Some(n) = current {
                if n == child {
                    return false;
                }
                current = self.owner_parent(n);
            }
        }
        true
    }

    pub fn insert(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        if !self.insertable(parent, child, before) {
            return;
        }
        if matches!(self.kind(child), Kind::Fragment { .. }) {
            let (Some(first), Some(last)) = (self.first_child(child), self.last_child(child)) else {
                return;
            };
            let insertion_doc = self.observed_doc(parent, MutKind::Child);
            let removal_doc = self.observed_doc(child, MutKind::Child);
            let mut moved = if insertion_doc.is_some() || removal_doc.is_some() {
                self.children(child).collect()
            } else {
                Vec::new()
            };
            while let Some(n) = self.first_child(child) {
                self.detach_links(n, false);
                self.link(parent, n, before, false);
                self.after_insert(n);
            }
            if let Some(doc) = removal_doc {
                let removed = if insertion_doc.is_some() { moved.clone() } else { std::mem::take(&mut moved) };
                self.record_mutation(
                    doc,
                    Mutation {
                        kind: MutKind::Child,
                        target: child,
                        added: Vec::new(),
                        removed,
                        prev: None,
                        next: None,
                        attr: None,
                        old: None,
                    },
                );
            }
            if let Some(doc) = insertion_doc {
                self.record_mutation(
                    doc,
                    Mutation {
                        kind: MutKind::Child,
                        target: parent,
                        added: moved,
                        removed: Vec::new(),
                        prev: self.prev(first),
                        next: self.next(last),
                        attr: None,
                        old: None,
                    },
                );
            }
        } else if before != Some(child) {
            let old_parent = self.parent(child);
            self.detach_links(child, true);
            self.link(parent, child, before, true);
            if !self.explicit_radios.is_empty()
                && let Some(old_parent) = old_parent
            {
                let old_root = self.root(old_parent);
                if old_root != self.root(parent) {
                    self.reconcile_radio_targets(old_root, child);
                }
            }
            self.after_insert(child);
        }
    }

    pub fn append(&mut self, parent: NodeId, child: NodeId) {
        self.insert(parent, child, None);
    }

    fn link(&mut self, parent: NodeId, child: NodeId, next: Option<NodeId>, record: bool) {
        let prev = self.link_raw(parent, child, next);
        self.note_tree(parent, child);
        if record {
            self.child_changed(parent, child, prev, next, true);
        }
    }

    fn link_raw(&mut self, parent: NodeId, child: NodeId, next: Option<NodeId>) -> Option<NodeId> {
        self.pending_reclaim.remove(&child);
        self.owner_documents.remove(&child);
        let prev = match next {
            Some(next) => self.prev(next),
            None => self.last_child(parent),
        };
        if let Some(n) = self.node_mut(child) {
            n.parent = Some(parent);
            n.prev = prev;
            n.next = next;
        }
        if let Some(n) = self.node_mut(prev.unwrap_or(parent)) {
            if prev.is_some() {
                n.next = Some(child);
            } else {
                n.first = Some(child);
            }
        }
        if let Some(n) = self.node_mut(next.unwrap_or(parent)) {
            if next.is_some() {
                n.prev = Some(child);
            } else {
                n.last = Some(child);
            }
        }
        prev
    }

    fn detach_links(&mut self, child: NodeId, record: bool) {
        let Some(parent) = self.parent(child) else {
            return;
        };
        let doc = if record { self.owner_document(parent) } else { None };
        if !self.radio_selection.is_empty() {
            let mut current = Some(child);
            while let Some(id) = current {
                self.forget_radio(id);
                current = self.first_child(id).or_else(|| self.next_in_tree(id, child));
            }
        }
        let Some(n) = self.node_mut(child) else {
            return;
        };
        n.parent = None;
        let (prev, next) = (n.prev.take(), n.next.take());
        if let Some(doc) = doc {
            self.owner_documents.insert(child, doc);
        }
        if let Some(n) = self.node_mut(prev.unwrap_or(parent)) {
            if prev.is_some() {
                n.next = next;
            } else {
                n.first = next;
            }
        }
        if let Some(n) = self.node_mut(next.unwrap_or(parent)) {
            if next.is_some() {
                n.prev = prev;
            } else {
                n.last = prev;
            }
        }
        self.parser_forms.remove(&child);
        self.note_tree(parent, child);
        if record {
            self.child_changed(parent, child, prev, next, false);
        }
    }

    fn child_changed(
        &mut self,
        parent: NodeId,
        child: NodeId,
        prev: Option<NodeId>,
        next: Option<NodeId>,
        added: bool,
    ) {
        if let Some(doc) = self.observed_doc(parent, MutKind::Child) {
            let (added, removed) = if added { (vec![child], Vec::new()) } else { (Vec::new(), vec![child]) };
            self.record_mutation(
                doc,
                Mutation { kind: MutKind::Child, target: parent, added, removed, prev, next, attr: None, old: None },
            );
        }
    }

    fn detach_and_reconcile(&mut self, id: NodeId, record: bool) {
        let parent = self.parent(id);
        self.detach_links(id, record);
        if !self.explicit_radios.is_empty()
            && let Some(parent) = parent
        {
            self.reconcile_radio_targets(self.root(parent), id);
        }
    }

    pub(super) fn detach_for_parser(&mut self, id: NodeId) {
        self.detach_and_reconcile(id, true);
    }

    pub fn remove(&mut self, id: NodeId) {
        if !self.exists(id) || matches!(self.kind(id), Kind::Fragment { host: Some(_), .. }) {
            return;
        }
        let attached = self.parent(id).is_some();
        self.detach_and_reconcile(id, true);
        if attached && self.focus.is_some_and(|n| self.lifetime_root(n) == id) {
            self.set_focus(None);
        }
        if !self.tree_has_pin(id) {
            self.free_tree(id);
            if !attached {
                self.bump_style();
            }
        } else {
            self.pending_reclaim.insert(id);
        }
    }

    fn clone_shallow(&mut self, id: NodeId) -> NodeId {
        if !self.exists(id) {
            return INVALID_ID;
        }
        let kind = match self.kind(id) {
            Kind::Element(el) => {
                let mut el = el.clone();
                el.shadow = None;
                el.template = None;
                Kind::Element(el)
            }
            Kind::Fragment { .. } => EMPTY,
            kind => kind.clone(),
        };
        let clone = self.alloc(kind);
        if let Some(value) = self.attr(clone, "id").filter(|v| !v.is_empty())
            && !self.ids_dirty.get()
        {
            index_add(&mut self.ids.borrow_mut(), value, clone);
        }
        if self.el(id).is_some_and(|el| el.template.is_some()) {
            let content = self.alloc(Kind::Fragment { host: Some(clone), shadow: None });
            if let Some(el) = self.raw_el_mut(clone) {
                el.template = Some(content);
            }
        }
        if self.exists(clone) {
            if self.radio_off.contains(&id) {
                self.radio_off.insert(clone);
            }
            if self.option_off.contains(&id) {
                self.option_off.insert(clone);
            }
            if self.was_password(id) {
                self.update_ui_state(clone, UI_WAS_PASSWORD, true);
            }
        }
        clone
    }

    pub fn clone_node(&mut self, id: NodeId, deep: bool) -> NodeId {
        if !self.exists(id) {
            return INVALID_ID;
        }
        let (mut count, mut bytes) = (0, 0);
        let mut current = id;
        loop {
            let kind = self.kind(current);
            let template = self.el(current).and_then(|el| el.template);
            count += 1;
            bytes += kind_bytes(kind);
            if !deep {
                count += usize::from(template.is_some());
                break;
            }
            if let Some(child) = self.first_child(current).or(template) {
                current = child;
                continue;
            }
            loop {
                if current == id {
                    break;
                }
                if let Some(next) = self.next(current) {
                    current = next;
                    break;
                }
                let Some(parent) = self.owner_parent(current) else {
                    return INVALID_ID;
                };
                if self.parent(current).is_some()
                    && let Some(template) = self.el(parent).and_then(|el| el.template)
                {
                    current = template;
                    break;
                }
                current = parent;
            }
            if current == id {
                break;
            }
        }
        if !self.fits(count, 0, bytes) {
            return INVALID_ID;
        }
        let out = self.clone_shallow(id);
        if !deep || !self.exists(out) {
            return out;
        }
        let template = |d: &Dom, src, dest| {
            let old = d.el(src)?.template?;
            let new = d.el(dest)?.template?;
            Some((d.first_child(old)?, new))
        };
        let mut stack = Vec::new();
        if let Some(pair) = template(self, id, out) {
            stack.push(pair);
        }
        let mut src = self.first_child(id);
        let mut dest = out;
        loop {
            while let Some(n) = src {
                let clone = self.clone_shallow(n);
                if !self.exists(clone) {
                    self.free_tree(out);
                    return INVALID_ID;
                }
                self.link_raw(dest, clone, None);
                let next = self.next(n);
                let child = self.first_child(n).map(|child| (child, clone));
                let content = template(self, n, clone);
                if let Some((first, parent)) = child.or(content) {
                    if let Some(next) = next {
                        stack.push((next, dest));
                    }
                    if child.is_some()
                        && let Some(content) = content
                    {
                        stack.push(content);
                    }
                    src = Some(first);
                    dest = parent;
                } else {
                    src = next;
                }
            }
            let Some((next, parent)) = stack.pop() else {
                break;
            };
            src = Some(next);
            dest = parent;
        }
        out
    }

    pub fn set_attr(&mut self, id: NodeId, local: &str, value: &str) {
        self.set_attr_ns(id, parse::attr_name(local), value);
    }

    pub(super) fn init_attrs(&mut self, id: NodeId, mut attrs: Vec<Attr>) {
        let Some(el) = self.el(id) else {
            return;
        };
        if !self.resize_data(el.attrs.iter().map(attr_bytes).sum(), attrs.iter().map(attr_bytes).sum()) {
            return;
        }
        attrs.shrink_to_fit();
        if let Some(value) = attrs
            .iter()
            .find(|a| a.name.ns == ns!() && &*a.name.local == "id")
            .map(|a| &*a.value)
            .filter(|s| !s.is_empty())
            && !self.ids_dirty.get()
            && self.exists(id)
        {
            index_add(self.ids.get_mut(), value, id);
        }
        if let Some(el) = self.raw_el_mut(id) {
            el.attrs = attrs;
        }
        if self.input_type(id, "password") {
            self.update_ui_state(id, UI_WAS_PASSWORD, true);
        }
    }

    pub fn set_attr_ns(&mut self, id: NodeId, name: QualName, value: &str) {
        let Some(el) = self.el(id) else {
            return;
        };
        let index = el.attrs.iter().position(|a| a.name.expanded() == name.expanded());
        let previous = index.map(|i| &el.attrs[i]);
        if previous.is_some_and(|attr| &*attr.value == value && attr.name == name) {
            return;
        }
        if !self
            .resize_data(previous.map_or(0, attr_bytes), std::mem::size_of::<Attr>() + name_bytes(&name) + value.len())
        {
            return;
        }
        if name.ns == ns!() && matches!(name.local.as_ref(), "type" | "name" | "checked" | "form") {
            self.forget_radio(id);
        }
        let Some(el) = self.raw_el_mut(id) else {
            return;
        };
        let is_id = name.ns == ns!() && &*name.local == "id";
        let affected = name.local.clone();
        let ns = name.ns.clone();
        let old = if let Some(i) = index {
            let attr = &mut el.attrs[i];
            attr.name = name;
            Some(std::mem::replace(&mut attr.value, value.into()))
        } else {
            if el.attrs.len() == el.attrs.capacity() && el.attrs.len() < 4 {
                el.attrs.reserve_exact(el.attrs.len().max(1));
            }
            el.attrs.push(Attr { name, value: value.into() });
            None
        };
        if is_id {
            if !self.ids_dirty.get() {
                let index = self.ids.get_mut();
                if let Some(old) = old.as_deref().filter(|v| !v.is_empty()) {
                    index_remove(index, old, id);
                }
                if !value.is_empty() {
                    index_add(index, value, id);
                }
            }
            if !self.explicit_radios.is_empty() {
                let root = self.root(id);
                if let Some(old) = old.as_deref().filter(|&old| old != value) {
                    self.reconcile_explicit_radios(root, old);
                }
                self.reconcile_explicit_radios(root, value);
            }
        }
        self.attr_changed(id, &ns, affected, old);
    }

    pub fn remove_attr(&mut self, id: NodeId, local: &str) {
        self.remove_attr_ns(id, "", local);
    }

    pub fn remove_attr_ns(&mut self, id: NodeId, ns: &str, local: &str) {
        if ns.is_empty() && matches!(local, "type" | "name" | "checked" | "form") && self.attr(id, local).is_some() {
            self.forget_radio(id);
        }
        let Some(el) = self.raw_el_mut(id) else {
            return;
        };
        let Some(i) = el.attrs.iter().position(|a| &*a.name.local == local && &*a.name.ns == ns) else {
            return;
        };
        let removed = el.attrs.remove(i);
        if el.attrs.is_empty() || el.attrs.len() < el.attrs.capacity() / 4 {
            el.attrs.shrink_to_fit();
        }
        self.data_bytes -= attr_bytes(&removed);
        let old = removed.value;
        if ns.is_empty() && local == "id" && !old.is_empty() {
            if !self.ids_dirty.get() {
                index_remove(self.ids.get_mut(), &old, id);
            }
            if !self.explicit_radios.is_empty() {
                self.reconcile_explicit_radios(self.root(id), &old);
            }
        }
        self.attr_changed(id, ns, removed.name.local, Some(old));
    }

    fn attr_changed(&mut self, id: NodeId, ns: &str, name: LocalName, mut old: Option<Box<str>>) {
        let doc = self.observed_doc(id, MutKind::Attr);
        let indexed = ns.is_empty() && matches!(&*name, "id" | "class");
        let oversized = indexed && old.as_ref().is_some_and(|s| s.len() > MAX_STYLE_OLD_VALUE);
        let keep_style_old = indexed && !oversized;
        if let Some(doc) = doc {
            let capture_old = old.as_ref().is_some_and(|s| self.capture_old_value(Some(doc), MutKind::Attr, s.len()));
            let old = if !capture_old {
                None
            } else if keep_style_old {
                old.as_deref().map(str::to_owned)
            } else {
                old.take().map(String::from)
            };
            self.record_mutation(
                doc,
                Mutation {
                    kind: MutKind::Attr,
                    target: id,
                    added: Vec::new(),
                    removed: Vec::new(),
                    prev: None,
                    next: None,
                    attr: Some((name.to_string(), ns.into())),
                    old,
                },
            );
        }
        let local: &str = &name;
        let mut reset = oversized;
        if ns.is_empty() {
            if local == "form" {
                self.parser_forms.remove(&id);
            }
            if local == "open" && self.attr(id, "open").is_none() {
                self.update_ui_state(id, UI_MODAL, false);
            }
            if local == "popover" && self.attr(id, "popover").is_none() {
                self.update_ui_state(id, UI_POPOVER, false);
            }
            if local == "type" && self.input_type(id, "password") {
                self.update_ui_state(id, UI_WAS_PASSWORD, true);
            }
            if self.is_html(id, "input") && matches!(local, "checked" | "type" | "name" | "form") {
                if local == "checked" {
                    self.radio_off.remove(&id);
                }
                self.normalize_radio(id);
            }
            if self.is_html(id, "select") && local == "multiple" {
                reset = true;
                self.option_selection.remove(&id);
                if self.attr(id, "multiple").is_none() {
                    self.reconcile_options(id);
                }
            }
            if self.is_html(id, "option") && local == "selected" {
                reset = true;
                self.option_off.remove(&id);
                self.reset_empty_selection(id);
                self.normalize_option(id);
            }
        }
        if reset {
            self.bump_style();
        } else {
            self.note_style(StyleChange::Attr { node: id, name, old: old.filter(|_| keep_style_old) });
        }
    }

    fn character_data_mut(&mut self, id: NodeId) -> Option<&mut CompactString> {
        match &mut self.node_mut(id)?.kind {
            Kind::Text(data) | Kind::Comment(data) | Kind::Cdata(data) | Kind::Pi { data, .. } => Some(data),
            _ => None,
        }
    }

    fn text_changed(&mut self, id: NodeId, doc: Option<NodeId>, old: Option<String>) {
        if matches!(self.kind(id), Kind::Text(_) | Kind::Cdata(_)) {
            self.note_style(StyleChange::Text { node: id });
        } else {
            self.bump();
        }
        if let Some(doc) = doc {
            self.record_mutation(
                doc,
                Mutation {
                    kind: MutKind::Text,
                    target: id,
                    added: Vec::new(),
                    removed: Vec::new(),
                    prev: None,
                    next: None,
                    attr: None,
                    old,
                },
            );
        }
    }

    pub fn set_text(&mut self, id: NodeId, s: &str) {
        let doc = self.observed_doc(id, MutKind::Text);
        let Some(data) = self.character_data_mut(id) else {
            return;
        };
        if data.as_str() == s {
            return;
        }
        let old_len = data.len();
        if !self.resize_data(old_len, s.len()) {
            return;
        }
        let capture = self.capture_old_value(doc, MutKind::Text, old_len);
        let Some(data) = self.character_data_mut(id) else {
            return;
        };
        let old = if capture {
            Some(std::mem::replace(data, CompactString::new(s)).into_string())
        } else {
            if s.len() <= std::mem::size_of::<CompactString>() || data.capacity() / 4 > s.len() {
                *data = CompactString::new(s);
            } else {
                data.clear();
                data.push_str(s);
            }
            None
        };
        self.text_changed(id, doc, old);
    }

    pub(super) fn append_text(&mut self, id: NodeId, text: &str) {
        let doc = self.observed_doc(id, MutKind::Text);
        let Some(old_len) = self.character_data_mut(id).map(|data| data.len()) else {
            return;
        };
        if !self.resize_data(0, text.len()) {
            return;
        }
        let capture = self.capture_old_value(doc, MutKind::Text, old_len);
        if let Some(data) = self.character_data_mut(id) {
            let old = capture.then(|| data.as_str().to_owned());
            data.push_str(text);
            self.text_changed(id, doc, old);
        }
    }

    pub fn set_text_content(&mut self, id: NodeId, s: &str) {
        match self.kind(id) {
            Kind::Element(_) | Kind::Fragment { .. } if self.exists(id) => {
                if !s.is_empty() && !self.fits(1, 0, s.len()) {
                    return;
                }
                let mut removed = Vec::new();
                let doc = self.observed_doc(id, MutKind::Child);
                let owner = self.owner_document(id);
                let first = self.first_child(id);
                while let Some(child) = self.first_child(id) {
                    self.detach_and_reconcile(child, false);
                    if let Some(owner) = owner {
                        self.owner_documents.insert(child, owner);
                    }
                    if self.focus.is_some_and(|n| self.lifetime_root(n) == child) {
                        self.set_focus(None);
                    }
                    if doc.is_some() {
                        removed.push(child);
                        self.pending_reclaim.insert(child);
                    } else {
                        self.reclaim_detached(child);
                    }
                }
                let new = if s.is_empty() {
                    None
                } else {
                    let n = self.new_text_str(s);
                    self.link(id, n, None, false);
                    Some(n)
                };
                if (first.is_some() || new.is_some())
                    && let Some(doc) = doc
                {
                    self.record_mutation(
                        doc,
                        Mutation {
                            kind: MutKind::Child,
                            target: id,
                            added: new.into_iter().collect(),
                            removed,
                            prev: None,
                            next: None,
                            attr: None,
                            old: None,
                        },
                    );
                }
            }
            _ => self.set_text(id, s),
        }
    }

    pub fn form_mut(&mut self, id: NodeId) -> &mut FormState {
        let slot = self.slot(id);
        if self.el(id).is_some() {
            self.note_style(StyleChange::State { node: id });
        }
        match slot.and_then(|slot| self.nodes.get_mut(slot)).map(|n| &mut n.kind) {
            Some(Kind::Element(el)) => el.form.get_or_insert_with(Default::default),
            _ => &mut self.missing_form,
        }
    }

    fn raw_form_mut(&mut self, id: NodeId) -> Option<&mut FormState> {
        Some(self.raw_el_mut(id)?.form.get_or_insert_with(Default::default).as_mut())
    }

    fn form(&self, id: NodeId) -> Option<&FormState> {
        self.el(id)?.form.as_deref()
    }

    pub fn value(&self, id: NodeId) -> String {
        if self.is_html(id, "select") {
            let chosen = if self.attr(id, "multiple").is_some() {
                self.options(id).find(|&opt| self.selected_state(opt))
            } else {
                self.single_selected(id)
            };
            return chosen.map_or_else(String::new, |opt| self.option_value(opt));
        }
        if self.is_html(id, "option") {
            return self.option_value(id);
        }
        if self.is_html(id, "textarea") {
            return self.form(id).and_then(|s| s.value.clone()).unwrap_or_else(|| self.text_content(id));
        }
        if self.is_html(id, "input") {
            let ty = self.input_kind(id);
            if ty == "file" {
                return self
                    .form(id)
                    .and_then(|f| f.files.first())
                    .and_then(|file| file.path.file_name())
                    .map_or_else(String::new, |name| format!("C:\\fakepath\\{}", name.to_string_lossy()));
            }
            if input_attribute_value(ty) {
                let default =
                    if ty.eq_ignore_ascii_case("radio") || ty.eq_ignore_ascii_case("checkbox") { "on" } else { "" };
                return self.attr(id, "value").unwrap_or(default).into();
            }
            return self
                .form(id)
                .and_then(|f| f.value.clone())
                .unwrap_or_else(|| sanitize_input(ty, self.attr(id, "value").unwrap_or("")));
        }
        self.attr(id, "value").unwrap_or("").into()
    }

    pub fn set_value(&mut self, id: NodeId, v: &str) {
        if self.is_html(id, "select") {
            let multiple = self.attr(id, "multiple").is_some();
            let previous = if multiple { None } else { self.single_selected(id) };
            let mut matched = false;
            let mut selected_id = None;
            let mut changed = false;
            let mut styled = false;
            let mut option = self.next_option(id, None);
            while let Some(opt) = option {
                let selected = !matched && self.option_value(opt) == v;
                matched |= selected;
                if selected {
                    selected_id = Some(opt);
                }
                let was_selected = if multiple { self.selected_state(opt) } else { previous == Some(opt) };
                styled |= selected != was_selected;
                if self.form(opt).and_then(|f| f.selected) != Some(selected) {
                    if let Some(f) = self.raw_form_mut(opt) {
                        f.selected = Some(selected);
                    }
                    changed = true;
                }
                option = self.next_option(id, Some(opt));
            }
            self.option_selection.remove(&id);
            if !multiple && let Some(opt) = selected_id {
                self.option_selection.insert(id, opt);
            }
            let new = (!matched).then(String::new);
            if self.form(id).and_then(|f| f.value.as_ref()) != new.as_ref() {
                if let Some(f) = self.raw_form_mut(id) {
                    f.value = new;
                }
                changed = true;
            }
            if styled {
                self.bump_style();
            } else if changed {
                self.bump();
            }
        } else if self.is_html(id, "input") {
            let ty = self.input_kind(id);
            if ty == "file" {
                if v.is_empty() && self.form(id).is_some_and(|f| !f.files.is_empty()) {
                    if let Some(f) = self.raw_form_mut(id) {
                        f.files.clear();
                    }
                    self.note_style(StyleChange::State { node: id });
                }
            } else if input_attribute_value(ty) {
                self.set_attr(id, "value", v);
            } else {
                let v = sanitize_input(ty, v);
                let was_empty = self
                    .form(id)
                    .and_then(|f| f.value.as_deref())
                    .map_or_else(|| sanitize_input(ty, self.attr(id, "value").unwrap_or("")).is_empty(), str::is_empty);
                self.set_live_value(id, v, was_empty);
            }
        } else if self.is_html(id, "textarea") {
            let was_empty = self.form(id).and_then(|f| f.value.as_deref()).map_or_else(
                || {
                    !self
                        .descendants(id)
                        .any(|n| matches!(self.kind(n), Kind::Text(s) | Kind::Cdata(s) if !s.is_empty()))
                },
                str::is_empty,
            );
            self.set_live_value(id, v.replace("\r\n", "\n").replace('\r', "\n"), was_empty);
        } else {
            self.set_attr(id, "value", v);
        }
    }

    fn set_live_value(&mut self, id: NodeId, value: String, was_empty: bool) {
        let mut affects_style =
            value.is_empty() != was_empty || self.attr(id, "dir").is_some_and(|dir| dir.eq_ignore_ascii_case("auto"));
        affects_style |= self.is_html(id, "input")
            && matches!(
                self.input_kind(id),
                "email" | "url" | "number" | "date" | "month" | "week" | "time" | "datetime-local"
            );
        affects_style |= self.has_ui_state(id, UI_INTERACTED)
            && (self.attr(id, "minlength").is_some() || self.attr(id, "maxlength").is_some());
        let old = self.form(id).and_then(|f| f.value.as_ref());
        if old == Some(&value) || !self.resize_data(old.map_or(0, String::len), value.len()) {
            return;
        }
        if let Some(state) = self.raw_form_mut(id) {
            state.value = Some(value);
            if affects_style {
                self.note_style(StyleChange::State { node: id });
            } else {
                self.bump();
            }
        }
    }

    pub fn checked(&self, id: NodeId) -> bool {
        self.is_html(id, "input")
            && self
                .form(id)
                .and_then(|f| f.checked)
                .unwrap_or_else(|| self.attr(id, "checked").is_some() && !self.radio_off.contains(&id))
    }

    pub fn set_checked(&mut self, id: NodeId, on: bool) {
        if !self.is_html(id, "input") {
            return;
        }
        let styled = self.checked(id) != on;
        let changed = self.form(id).and_then(|f| f.checked) != Some(on);
        if changed && let Some(f) = self.raw_form_mut(id) {
            f.checked = Some(on);
        }
        if !on {
            self.forget_radio(id);
        }
        let group_changed = on && self.normalize_radio(id);
        if styled {
            self.note_style(StyleChange::State { node: id });
        } else if changed && !group_changed {
            self.bump();
        }
    }

    fn radio_group(&self, id: NodeId) -> Option<(NodeId, Option<NodeId>, LocalName)> {
        if !self.input_type(id, "radio") {
            return None;
        }
        let name = self.attr(id, "name").filter(|s| !s.is_empty())?;
        let root = self.root(id);
        (root != id).then(|| (root, self.form_owner(id), LocalName::from(name)))
    }

    fn forget_radio(&mut self, id: NodeId) {
        if !self.radio_selection.is_empty()
            && let Some(key) = self.radio_group(id)
            && self.radio_selection.get(&key) == Some(&id)
        {
            self.radio_selection.remove(&key);
        }
        self.untrack_explicit_radio(id);
    }

    fn untrack_explicit_radio(&mut self, id: NodeId) {
        if self.explicit_radios.is_empty() {
            return;
        }
        let Some(slot) = self.slot(id) else {
            return;
        };
        let Kind::Element(el) = &self.nodes[slot].kind else {
            return;
        };
        let Some(name) = explicit_form_name(el) else {
            return;
        };
        if let Some(radios) = self.explicit_radios.get_mut(name) {
            radios.remove(&id);
            if radios.is_empty() {
                self.explicit_radios.remove(name);
            }
        }
    }

    fn normalize_radio(&mut self, id: NodeId) -> bool {
        if !self.checked(id) {
            return false;
        }
        let Some(key) = self.radio_group(id) else {
            return false;
        };
        if let Some(slot) = self.slot(id)
            && let Kind::Element(el) = &self.nodes[slot].kind
            && let Some(name) = explicit_form_name(el)
        {
            if let Some(radios) = self.explicit_radios.get_mut(name) {
                radios.insert(id, key.1);
            } else {
                self.explicit_radios.insert(name.into(), HashMap::from([(id, key.1)]));
            }
        }
        let Some(previous) = self.radio_selection.insert(key.clone(), id) else {
            return false;
        };
        if previous == id || !self.checked(previous) || self.radio_group(previous).as_ref() != Some(&key) {
            return false;
        }
        self.untrack_explicit_radio(previous);
        if self.form(previous).and_then(|f| f.checked).is_some() {
            if let Some(f) = self.raw_form_mut(previous) {
                f.checked = Some(false);
            }
        } else {
            self.radio_off.insert(previous);
        }
        self.note_style(StyleChange::State { node: previous });
        true
    }

    fn reconcile_radio_targets(&mut self, root: NodeId, subtree: NodeId) {
        let mut current = Some(subtree);
        while let Some(id) = current {
            self.reconcile_radio_target(root, id);
            current = self.first_child(id).or_else(|| self.next_in_tree(id, subtree));
        }
    }

    fn reconcile_radio_target(&mut self, root: NodeId, target: NodeId) {
        if self.explicit_radios.is_empty() {
            return;
        }
        let Some(name) = self.attr(target, "id").filter(|name| self.explicit_radios.contains_key(*name)) else {
            return;
        };
        let name = name.to_owned();
        self.reconcile_explicit_radios(root, &name);
    }

    fn reconcile_explicit_radios(&mut self, root: NodeId, name: &str) {
        let Some(radios) = self.explicit_radios.get(name) else {
            return;
        };
        let owner = self.by_id(root, name).filter(|&id| self.is_html(id, "form"));
        let changed: Vec<_> = radios
            .iter()
            .filter_map(|(&id, &old)| (old != owner && self.root(id) == root).then_some((id, old)))
            .collect();
        for &(id, old) in &changed {
            if let Some(name) = self.attr(id, "name") {
                let key = (root, old, LocalName::from(name));
                if self.radio_selection.get(&key) == Some(&id) {
                    self.radio_selection.remove(&key);
                }
            }
        }
        for (id, _) in changed {
            self.normalize_radio(id);
        }
    }

    fn input_kind(&self, id: NodeId) -> &'static str {
        let Some(value) = self.attr(id, "type") else {
            return "text";
        };
        const TYPES: &[&str] = &[
            "text",
            "checkbox",
            "radio",
            "hidden",
            "submit",
            "image",
            "reset",
            "button",
            "file",
            "search",
            "tel",
            "url",
            "email",
            "password",
            "date",
            "month",
            "week",
            "time",
            "datetime-local",
            "number",
            "range",
            "color",
        ];
        TYPES.iter().copied().find(|kind| value.eq_ignore_ascii_case(kind)).unwrap_or("text")
    }

    pub(super) fn input_type(&self, id: NodeId, ty: &str) -> bool {
        self.is_html(id, "input")
            && if ty == "text" {
                self.input_kind(id) == "text"
            } else {
                self.attr(id, "type").is_some_and(|value| value.eq_ignore_ascii_case(ty))
            }
    }

    fn select_owner(&self, opt: NodeId) -> Option<NodeId> {
        self.ancestors(opt).find(|&n| self.is_html(n, "select"))
    }

    fn next_option(&self, sel: NodeId, current: Option<NodeId>) -> Option<NodeId> {
        let mut n = match current {
            None => self.first_child(sel),
            Some(n) => self.next_in_tree(n, sel),
        };
        while let Some(node) = n {
            if self.is_html(node, "option") {
                return Some(node);
            }
            n = if self.is_html(node, "select") {
                self.next_in_tree(node, sel)
            } else {
                self.first_child(node).or_else(|| self.next_in_tree(node, sel))
            };
        }
        None
    }

    fn options(&self, sel: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(self.next_option(sel, None), move |&opt| self.next_option(sel, Some(opt)))
    }

    fn option_value(&self, opt: NodeId) -> String {
        if let Some(v) = self.attr(opt, "value") {
            return v.into();
        }
        let mut text = String::new();
        let mut current = self.first_child(opt);
        while let Some(n) = current {
            if let Kind::Text(s) | Kind::Cdata(s) = self.kind(n) {
                text.push_str(s);
            }
            current = if self.tag(n) == "script" {
                self.next_in_tree(n, opt)
            } else {
                self.first_child(n).or_else(|| self.next_in_tree(n, opt))
            };
        }
        collapse_space(&text)
    }

    fn selected_state(&self, opt: NodeId) -> bool {
        self.form(opt)
            .and_then(|f| f.selected)
            .unwrap_or_else(|| self.attr(opt, "selected").is_some() && !self.option_off.contains(&opt))
    }

    fn single_selected(&self, sel: NodeId) -> Option<NodeId> {
        let mut chosen = None;
        let mut fallback = None;
        if self.form(sel).is_some_and(|f| f.value.is_some()) {
            return None;
        }
        if let Some(&opt) = self.option_selection.get(&sel)
            && self.selected_state(opt)
            && self.select_owner(opt) == Some(sel)
        {
            return Some(opt);
        }
        let default_one = self.attr(sel, "size").and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(1) <= 1;
        for opt in self.options(sel) {
            if self.selected_state(opt) {
                chosen = Some(opt);
            }
            if fallback.is_none() && default_one && !self.disabled(opt) {
                fallback = Some(opt);
            }
        }
        chosen.or(fallback)
    }

    pub fn option_selected(&self, opt: NodeId) -> bool {
        if !self.is_html(opt, "option") {
            return false;
        }
        match self.select_owner(opt) {
            Some(sel) if self.attr(sel, "multiple").is_none() => self.single_selected(sel) == Some(opt),
            _ => self.selected_state(opt),
        }
    }

    pub fn select_option(&mut self, opt: NodeId, on: bool) {
        if !self.is_html(opt, "option") {
            return;
        }
        let was_selected = self.option_selected(opt);
        let changed = self.form(opt).and_then(|f| f.selected) != Some(on);
        if changed && let Some(f) = self.raw_form_mut(opt) {
            f.selected = Some(on);
        }
        if on {
            self.reset_empty_selection(opt);
            self.normalize_option(opt);
        } else if was_selected
            && let Some(sel) = self.select_owner(opt)
            && self.attr(sel, "multiple").is_none()
            && !self.options(sel).any(|n| self.selected_state(n))
            && let Some(f) = self.raw_form_mut(sel)
        {
            f.value = Some(String::new());
        }
        if was_selected != self.option_selected(opt) {
            self.bump_style();
        } else if changed {
            self.bump();
        }
    }

    fn reset_empty_selection(&mut self, opt: NodeId) {
        if let Some(sel) = self.select_owner(opt)
            && let Some(f) = self.raw_el_mut(sel).and_then(|el| el.form.as_deref_mut())
        {
            f.value = None;
        }
    }

    fn normalize_option(&mut self, opt: NodeId) {
        let Some(sel) = self.select_owner(opt) else {
            return;
        };
        if self.attr(sel, "multiple").is_some() {
            return;
        }
        if !self.selected_state(opt) {
            if self.option_selection.get(&sel) == Some(&opt) {
                self.option_selection.remove(&sel);
            }
            return;
        }
        if let Some(previous) = self.option_selection.insert(sel, opt)
            && previous != opt
            && self.selected_state(previous)
            && self.select_owner(previous) == Some(sel)
        {
            if self.form(previous).and_then(|f| f.selected).is_some() {
                if let Some(f) = self.raw_form_mut(previous) {
                    f.selected = Some(false);
                }
            } else {
                self.option_off.insert(previous);
            }
        }
    }

    fn reconcile_options(&mut self, sel: NodeId) {
        self.option_selection.remove(&sel);
        let mut current = self.next_option(sel, None);
        while let Some(opt) = current {
            self.normalize_option(opt);
            current = self.next_option(sel, Some(opt));
        }
    }

    fn after_insert(&mut self, id: NodeId) {
        let mut radio_root = None;
        let mut current = Some(id);
        while let Some(n) = current {
            if !self.explicit_radios.is_empty() && self.attr(n, "id").is_some() {
                let root = *radio_root.get_or_insert_with(|| self.root(id));
                self.reconcile_radio_target(root, n);
            }
            if self.is_html(n, "input") {
                self.normalize_radio(n);
            }
            if self.is_html(n, "option") {
                self.reset_empty_selection(n);
                self.normalize_option(n);
            }
            current = self.first_child(n).or_else(|| self.next_in_tree(n, id));
        }
    }

    pub fn reset_form(&mut self, form: NodeId) {
        if !self.is_html(form, "form") {
            return;
        }
        let root = self.root(form);
        let controls: Vec<_> = self.descendants(root).filter(|&n| self.form_owner(n) == Some(form)).collect();
        for &id in &controls {
            self.forget_radio(id);
            self.data_bytes -= self.form(id).and_then(|f| f.value.as_ref()).map_or(0, String::len);
            if let Some(el) = self.raw_el_mut(id) {
                el.form = el.form.take().filter(|state| !state.custom_validity.is_empty()).map(|mut state| {
                    let custom_validity = std::mem::take(&mut state.custom_validity);
                    *state = FormState { custom_validity, ..Default::default() };
                    state
                });
            }
            self.radio_off.remove(&id);
            self.update_ui_state(id, UI_INTERACTED, false);
            if self.is_html(id, "select") {
                let mut option = self.next_option(id, None);
                while let Some(n) = option {
                    self.option_off.remove(&n);
                    self.data_bytes -= self.form(n).map_or(0, form_bytes);
                    if let Some(el) = self.raw_el_mut(n) {
                        el.form = None;
                    }
                    option = self.next_option(id, Some(n));
                }
                if self.attr(id, "multiple").is_none() {
                    self.reconcile_options(id);
                }
            }
        }
        for &id in controls.iter().rev() {
            self.normalize_radio(id);
        }
        self.bump_style();
    }

    pub(super) fn associate_form(&mut self, id: NodeId, form: NodeId) {
        self.forget_radio(id);
        self.parser_forms.insert(id, form);
        self.normalize_radio(id);
    }

    pub fn form_owner(&self, id: NodeId) -> Option<NodeId> {
        let el = self.el(id)?;
        if el.name.ns != ns!(html)
            || !matches!(
                &*el.name.local,
                "input" | "button" | "select" | "textarea" | "fieldset" | "object" | "output" | "img"
            )
        {
            return None;
        }
        if let Some(name) = self.attr(id, "form").filter(|_| &*el.name.local != "img") {
            let root = self.root(id);
            return self.by_id(root, name).filter(|&n| self.is_html(n, "form"));
        }
        if let Some(&form) = self.parser_forms.get(&id)
            && self.is_html(form, "form")
            && self.root(id) == self.root(form)
        {
            return Some(form);
        }
        self.ancestors(id).find(|&n| self.is_html(n, "form"))
    }

    pub(super) fn can_disable(&self, id: NodeId) -> bool {
        self.el(id).is_some_and(|el| {
            el.name.ns == ns!(html)
                && matches!(
                    &*el.name.local,
                    "button" | "input" | "select" | "textarea" | "fieldset" | "option" | "optgroup"
                )
        })
    }

    pub fn disabled(&self, id: NodeId) -> bool {
        if !self.can_disable(id) {
            return false;
        }
        if self.attr(id, "disabled").is_some() {
            return true;
        }
        if self.is_html(id, "optgroup") {
            return false;
        }
        if self.is_html(id, "option") {
            return self.parent(id).is_some_and(|p| self.is_html(p, "optgroup") && self.attr(p, "disabled").is_some());
        }
        for ancestor in self.ancestors(id) {
            if !self.is_html(ancestor, "fieldset") || self.attr(ancestor, "disabled").is_none() {
                continue;
            }
            let legend = self.children(ancestor).find(|&n| self.is_html(n, "legend"));
            if !legend.is_some_and(|n| self.contains(n, id)) {
                return true;
            }
        }
        false
    }

    pub fn set_clickable(&mut self, id: NodeId) {
        if self.exists(id) && self.clickable.insert(id) {
            self.bump();
        }
    }

    pub fn clickable(&self, id: NodeId) -> bool {
        self.clickable.contains(&id)
    }

    pub fn set_focus(&mut self, id: Option<NodeId>) {
        if self.focus != id {
            let old = std::mem::replace(&mut self.focus, id);
            for node in old.into_iter().chain(id) {
                self.note_style(StyleChange::State { node });
            }
        }
    }

    pub fn set_focus_visible(&mut self, visible: bool) {
        if self.focus_visible != visible {
            self.focus_visible = visible;
            if let Some(node) = self.focus {
                self.note_style(StyleChange::State { node });
            }
        }
    }

    pub fn set_modal(&mut self, id: NodeId, on: bool) {
        if self.update_ui_state(id, UI_MODAL, on) {
            self.note_style(StyleChange::State { node: id });
        }
    }

    pub fn set_popover_open(&mut self, id: NodeId, on: bool) {
        if self.update_ui_state(id, UI_POPOVER, on) {
            self.note_style(StyleChange::State { node: id });
        }
    }

    pub fn mark_user_interaction(&mut self, id: NodeId) {
        if self.update_ui_state(id, UI_INTERACTED, true) {
            self.note_style(StyleChange::State { node: id });
        }
    }

    pub fn set_custom_validity(&mut self, id: NodeId, message: &str) {
        if self.el(id).is_none() {
            return;
        }
        let old = self.form(id).map_or("", |f| f.custom_validity.as_str());
        if old == message || !self.resize_data(old.len(), message.len()) {
            return;
        }
        if let Some(f) = self.raw_form_mut(id) {
            f.custom_validity = message.into();
            self.note_style(StyleChange::State { node: id });
        }
    }

    fn update_ui_state(&mut self, id: NodeId, flag: u8, enabled: bool) -> bool {
        let state = self.ui_state.get(&id).copied().unwrap_or(0);
        let new = if enabled { state | flag } else { state & !flag };
        if state == new || self.el(id).is_none() {
            return false;
        }
        if new == 0 {
            self.ui_state.remove(&id);
        } else {
            self.ui_state.insert(id, new);
        }
        true
    }

    pub fn was_password(&self, id: NodeId) -> bool {
        self.has_ui_state(id, UI_WAS_PASSWORD) || self.input_type(id, "password")
    }

    fn has_ui_state(&self, id: NodeId, flag: u8) -> bool {
        self.ui_state.get(&id).is_some_and(|bits| bits & flag != 0)
    }

    pub fn set_defined(&mut self, id: NodeId) {
        if self.el(id).is_some() && self.defined.insert(id) {
            self.note_style(StyleChange::State { node: id });
        }
    }

    pub(super) fn defined(&self, id: NodeId) -> bool {
        self.el(id).is_some_and(|el| {
            el.name.ns != ns!(html)
                || self.defined.contains(&id)
                || (!el.name.local.contains('-') && self.attr(id, "is").is_none())
        })
    }

    pub fn pin(&mut self, id: NodeId) {
        if self.exists(id) {
            *self.pins.entry(id).or_default() += 1;
        }
    }

    pub fn unpin(&mut self, id: NodeId) {
        if let Some(count) = self.pins.get_mut(&id) {
            *count -= 1;
            if *count == 0 {
                self.pins.remove(&id);
                self.reclaim_detached(id);
            }
        }
    }

    pub(super) fn hold_parser_node(&mut self, id: NodeId) {
        if self.exists(id) {
            *self.parser_pins.entry(id).or_default() += 1;
        }
    }

    pub(super) fn release_parser_node(&mut self, id: NodeId) {
        if let Some(count) = self.parser_pins.get_mut(&id) {
            *count -= 1;
            if *count == 0 {
                self.parser_pins.remove(&id);
            }
        }
    }

    pub(super) fn reclaim_detached(&mut self, id: NodeId) {
        if !self.exists(id) {
            return;
        }
        let root = self.lifetime_root(id);
        if !matches!(self.kind(root), Kind::Document(_)) {
            if self.tree_has_pin(root) {
                self.pending_reclaim.insert(root);
            } else {
                self.free_tree(root);
            }
        }
    }

    fn tree_has_pin(&self, root: NodeId) -> bool {
        if self.pins.is_empty() && self.parser_pins.is_empty() && self.mutation_pins.is_empty() {
            return false;
        }
        let mut n = root;
        loop {
            if self.pins.contains_key(&n) || self.parser_pins.contains_key(&n) || self.mutation_pins.contains_key(&n) {
                return true;
            }
            if let Some(child) = self.owned_first(n) {
                n = child;
                continue;
            }
            while n != root {
                if let Some(next) = self.owned_next(n) {
                    n = next;
                    break;
                }
                let Some(parent) = self.owner_parent(n) else {
                    return false;
                };
                n = parent;
            }
            if n == root {
                return false;
            }
        }
    }

    fn free_tree(&mut self, root: NodeId) {
        let mut n = root;
        while let Some(child) = self.owned_first(n) {
            n = child;
        }
        loop {
            let next = if n == root { None } else { self.owned_next(n) };
            let parent = self.owner_parent(n);
            self.free_node(n);
            if n == root {
                break;
            }
            if let Some(sibling) = next {
                n = sibling;
                while let Some(child) = self.owned_first(n) {
                    n = child;
                }
            } else if let Some(parent) = parent {
                n = parent;
            } else {
                break;
            }
        }
        self.compact();
    }

    fn compact(&mut self) {
        if self.count == 0 {
            *self.ids.get_mut() = HashMap::new();
            self.ids_dirty.set(false);
        }
        if self.nodes.capacity() <= 1024 || self.count > self.nodes.capacity() / 4 {
            return;
        }
        let mut nodes = Vec::with_capacity(self.count);
        for block in self.ids_by_block.iter_mut().flatten() {
            for slot in &mut block.slots {
                if *slot == 0 {
                    continue;
                }
                nodes.push(std::mem::replace(&mut self.nodes[(*slot - 1) as usize], Node::new(EMPTY)));
                *slot = nodes.len() as u32;
            }
        }
        self.nodes = nodes;
        self.free = None;
    }

    fn free_node(&mut self, id: NodeId) {
        let Some(slot) = self.slot(id) else {
            return;
        };
        if self.checked(id) {
            self.forget_radio(id);
        }
        let node = &mut self.nodes[slot];
        if !self.ids_dirty.get()
            && let Kind::Element(el) = &node.kind
            && let Some(attr) =
                el.attrs.iter().find(|a| a.name.ns == ns!() && &*a.name.local == "id" && !a.value.is_empty())
        {
            index_remove(self.ids.get_mut(), &attr.value, id);
        }
        self.data_bytes -= kind_bytes(&node.kind);
        *node = Node::new(EMPTY);
        node.next = self.free.map(NodeId);
        self.free = NonZeroU32::new((slot + 1) as u32);
        let (block, offset) = id_position(id);
        let block = block - self.first_id_block;
        let newest = block + 1 == self.ids_by_block.len();
        if let Some(index) = &mut self.ids_by_block[block] {
            index.slots[offset] = 0;
            index.count -= 1;
            if index.count == 0 && !newest {
                self.ids_by_block[block] = None;
            }
        }
        self.count -= 1;
        self.pins.remove(&id);
        self.parser_pins.remove(&id);
        self.mutation_pins.remove(&id);
        self.pending_reclaim.remove(&id);
        self.owner_documents.remove(&id);
        self.parser_forms.remove(&id);
        self.option_selection.remove(&id);
        self.radio_off.remove(&id);
        self.option_off.remove(&id);
        self.clickable.remove(&id);
        self.defined.remove(&id);
        self.ui_state.remove(&id);
        if self.focus == Some(id) {
            self.set_focus(None);
        }
    }

    pub fn detached_pinned(&self) -> Vec<NodeId> {
        let mut detached: Vec<_> = self.pins.keys().copied().filter(|&id| !self.connected(id)).collect();
        detached.sort_unstable();
        detached
    }

    pub fn drop_document(&mut self, doc: NodeId) {
        if matches!(self.kind(doc), Kind::Document(_)) {
            self.observe(doc, false);
            if self.top_document == Some(doc) {
                self.top_document = None;
            }
            self.free_tree(doc);
            self.tree_version = self.tree_version.wrapping_add(1);
            self.bump_style();
        }
    }

    /// Releases the arena after its last document is dropped, including detached nodes still pinned by old realms.
    pub fn reset_empty(&mut self) {
        if self.count != 0 && self.documents().next().is_some() {
            return;
        }
        self.reset_documents();
    }

    /// Drops the entire arena after every realm in the page has been retired.
    pub(crate) fn reset_documents(&mut self) {
        *self = Self {
            first_id_block: (self.next_id as usize - 1) / ID_BLOCK,
            next_id: self.next_id,
            version: self.version,
            style_version: self.style_version,
            tree_version: self.tree_version,
            max_nodes: self.max_nodes,
            max_data: self.max_data,
            rejections: self.rejections,
            ..Self::new()
        };
    }

    pub fn node_count(&self) -> usize {
        self.count
    }

    pub(crate) fn allocated_bytes(&self) -> usize {
        self.data_bytes
            .saturating_add(self.mutation_bytes)
            .saturating_add(self.nodes.capacity().saturating_mul(std::mem::size_of::<Node>()))
    }

    fn record_mutation(&mut self, doc: NodeId, record: Mutation) {
        let bytes = record.bytes();
        if bytes > MAX_MUTATION_DATA - self.mutation_bytes {
            for n in record.removed {
                if self.pending_reclaim.contains(&n) {
                    self.reclaim_detached(n);
                }
            }
            return;
        }
        self.mutation_bytes += bytes;
        for n in record.nodes() {
            if self.exists(n) {
                *self.mutation_pins.entry(n).or_default() += 1;
            }
        }
        self.mutations.entry(doc).or_default().records.push(record);
    }

    pub fn observe(&mut self, doc: NodeId, on: bool) {
        self.observe_mask(doc, on.then_some(OBS_ALL));
    }

    pub(crate) fn observe_mask(&mut self, doc: NodeId, mask: Option<u8>) {
        if let Some(mask) = mask {
            if matches!(self.kind(doc), Kind::Document(_)) {
                self.mutations.entry(doc).or_default().mask = mask;
            }
        } else if let Some(pending) = self.mutations.remove(&doc) {
            self.finish_mutations(&pending.records);
        }
    }

    pub fn take_mutations(&mut self, doc: NodeId) -> Vec<Mutation> {
        self.mutations.get_mut(&doc).map_or_else(Vec::new, |obs| std::mem::take(&mut obs.records))
    }

    pub fn finish_mutations(&mut self, records: &[Mutation]) {
        for record in records {
            self.mutation_bytes = self.mutation_bytes.saturating_sub(record.bytes());
            for n in record.nodes() {
                if let Some(count) = self.mutation_pins.get_mut(&n) {
                    *count -= 1;
                    if *count == 0 {
                        self.mutation_pins.remove(&n);
                        if !self.pending_reclaim.is_empty() {
                            let root = self.lifetime_root(n);
                            if self.pending_reclaim.contains(&root) {
                                self.reclaim_detached(root);
                            }
                        }
                    }
                }
            }
        }
    }
}

const UI_MODAL: u8 = 1;
const UI_POPOVER: u8 = 2;
const UI_INTERACTED: u8 = 4;
const UI_WAS_PASSWORD: u8 = 8;

pub(super) fn html_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' ')
}

fn collapse_space(s: &str) -> String {
    let mut out = String::new();
    for word in s.split(html_space).filter(|s| !s.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn input_attribute_value(ty: &str) -> bool {
    matches!(ty, "hidden" | "submit" | "image" | "reset" | "button" | "radio" | "checkbox")
}

fn sanitize_input(ty: &str, value: &str) -> String {
    if ty == "number" {
        if !value.starts_with('+')
            && !value.split(['e', 'E']).next().is_some_and(|s| s.ends_with('.'))
            && value.parse::<f64>().is_ok_and(f64::is_finite)
        {
            value.into()
        } else {
            String::new()
        }
    } else if matches!(ty, "text" | "search" | "tel" | "password" | "email" | "url") {
        let value = if matches!(ty, "url" | "email") { value.trim_matches(html_space) } else { value };
        value.replace(['\n', '\r'], "")
    } else {
        value.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parse::html_name;

    #[test]
    fn compact_character_data_grows_across_the_inline_boundary_and_can_shrink() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let root = d.new_element(html_name("p"));
        let text = d.new_text_str(" \n  ");
        d.append(doc, root);
        d.append(root, text);
        let suffix = "한글과 공백을 보존합니다.";
        d.append_text(text, suffix);
        assert_eq!(d.text_content(root), format!(" \n  {suffix}"));
        d.observe(doc, true);
        d.set_text(text, "next");
        let records = d.take_mutations(doc);
        assert_eq!(records[0].old.as_deref(), Some(format!(" \n  {suffix}").as_str()));
        assert_eq!(d.text_content(root), "next");
        d.finish_mutations(&records);
    }

    #[test]
    fn pinned_template_descendant_keeps_the_entire_detached_tree_alive() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let host = d.new_element(html_name("main"));
        let shadow = d.attach_shadow(host, ShadowMode::Open).unwrap();
        let template = d.new_element(html_name("template"));
        let content = d.el(template).unwrap().template.unwrap();
        let text = d.new_text("alive");
        d.append(doc, host);
        d.append(shadow, template);
        d.append(content, text);
        d.pin(text);
        d.remove(host);
        assert_eq!(d.text_content(content), "alive");
        assert_eq!(d.detached_pinned(), [text]);
        d.unpin(text);
        assert_eq!(d.node_count(), 1);
        let replacement = d.new_element(html_name("p"));
        assert_ne!(replacement, host);
        assert!(d.el(host).is_none());
        assert_eq!(d.first_child(content), None);
    }

    #[test]
    fn slots_assign_to_first_matching_slot_and_leave_duplicate_fallback() {
        let mut d = Dom::new();
        let host = d.new_element(html_name("div"));
        let root = d.attach_shadow(host, ShadowMode::Open).unwrap();
        let slot = d.new_element(html_name("slot"));
        let duplicate = d.new_element(html_name("slot"));
        let light = d.new_element(html_name("p"));
        let fallback = d.new_text("fallback");
        d.set_attr(slot, "name", "label");
        d.set_attr(duplicate, "name", "label");
        d.set_attr(light, "slot", "label");
        d.append(root, slot);
        d.append(root, duplicate);
        d.append(duplicate, fallback);
        d.append(host, light);
        assert_eq!(d.flat_children(host), [slot, duplicate]);
        assert_eq!(d.flat_parent(light), Some(slot));
        assert_eq!(d.assigned(slot), [light]);
        assert_eq!(d.flat_children(duplicate), [fallback]);
    }

    #[test]
    fn radio_and_select_use_live_state_without_rewriting_default_attributes() {
        let mut d = Dom::new();
        let form = d.new_element(html_name("form"));
        let a = d.new_element(html_name("input"));
        let b = d.new_element(html_name("input"));
        for radio in [a, b] {
            d.set_attr(radio, "type", "radio");
            d.set_attr(radio, "name", "choice");
            d.set_attr(radio, "checked", "");
            d.append(form, radio);
        }
        assert!(!d.checked(a));
        assert!(d.checked(b));
        d.set_checked(a, true);
        assert!(d.checked(a));
        assert!(!d.checked(b));
        assert_eq!(d.attr(b, "checked"), Some(""));
        let sel = d.new_element(html_name("select"));
        let a = d.new_element(html_name("option"));
        let b = d.new_element(html_name("option"));
        d.set_attr(a, "disabled", "");
        d.set_text_content(a, "first");
        d.set_text_content(b, " second \n label ");
        d.append(sel, a);
        d.append(sel, b);
        assert_eq!(d.value(sel), "second label");
        d.set_value(sel, "first");
        assert_eq!(d.value(sel), "first");
        d.set_value(sel, "missing");
        assert!(!d.option_selected(a));
        assert!(!d.option_selected(b));
    }

    #[test]
    fn checking_an_input_invalidates_the_style_of_its_sibling_menu() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let body = d.new_element(html_name("body"));
        let check = d.new_element(html_name("input"));
        let menu = d.new_element(html_name("nav"));
        d.set_attr(check, "type", "checkbox");
        d.set_attr(menu, "class", "menu");
        d.append(doc, body);
        d.append(body, check);
        d.append(body, menu);
        let sel = select::parse_list("input:checked ~ .menu").unwrap();
        let selector = &sel.slice()[0];
        let before = d.style_version();
        assert!(!select::match_one(&d, menu, selector));
        d.set_checked(check, true);
        let checked = d.style_version();
        assert!(checked > before);
        assert!(select::match_one(&d, menu, selector));
        d.set_checked(check, true);
        assert_eq!(d.style_version(), checked);
        d.set_checked(check, false);
        assert!(d.style_version() > checked);
        assert!(!select::match_one(&d, menu, selector));
    }

    #[test]
    fn id_lookup_follows_document_order_after_move_and_observation_is_opt_in() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let a = d.new_element(html_name("div"));
        let b = d.new_element(html_name("span"));
        for n in [a, b] {
            d.set_attr(n, "id", "dup");
            d.append(doc, n);
        }
        assert!(d.take_mutations(doc).is_empty());
        assert_eq!(d.by_id(doc, "dup"), Some(a));
        d.observe(doc, true);
        d.insert(doc, b, Some(a));
        assert_eq!(d.by_id(doc, "dup"), Some(b));
        let records = d.take_mutations(doc);
        assert_eq!(records.len(), 2);
        d.finish_mutations(&records);
        d.remove(b);
        assert_eq!(d.by_id(doc, "dup"), Some(a));
    }

    #[test]
    fn mutation_delivery_is_isolated_by_document_even_after_detaching_nodes() {
        let mut d = Dom::new();
        let frame = d.new_document("https://frame.test");
        let top = d.new_document("https://top.test");
        d.set_top_document(top);
        let detached = d.new_element(html_name("p"));
        d.set_owner_document(detached, frame);
        let formerly_connected = d.new_element(html_name("p"));
        d.append(frame, formerly_connected);
        let fallback = d.new_element(html_name("p"));
        d.observe(top, true);
        d.observe(frame, true);
        d.set_attr(detached, "id", "detached");
        d.set_attr(fallback, "id", "top");
        d.remove(formerly_connected);
        d.set_attr(formerly_connected, "id", "removed");

        let top_records = d.take_mutations(top);
        assert_eq!(top_records.iter().map(|m| m.target).collect::<Vec<_>>(), [fallback]);
        d.finish_mutations(&top_records);
        d.observe(top, false);

        let frame_records = d.take_mutations(frame);
        assert_eq!(frame_records.iter().map(|m| m.target).collect::<Vec<_>>(), [detached, frame, formerly_connected]);
        d.finish_mutations(&frame_records);
        assert!(!d.exists(formerly_connected));
        assert!(d.exists(detached));
    }

    #[test]
    fn limits_reject_entire_clones_and_writes_without_losing_existing_data() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let body = d.new_element(html_name("template"));
        let children = d.el(body).unwrap().template.unwrap();
        let text = d.new_text("original");
        d.append(doc, body);
        d.append(children, text);

        d.max_nodes = d.node_count() + 2;
        assert_eq!(d.try_mutation(|d| d.clone_node(body, true)), Err(DomLimit));
        assert_eq!(d.node_count(), 4);
        assert_eq!(d.text_content(children), "original");

        d.max_data = d.data_bytes + 8;
        assert_eq!(d.try_mutation(|d| d.set_attr(body, "class", "overflow")), Err(DomLimit));
        assert_eq!(d.try_mutation(|d| d.set_text(text, &"x".repeat(32))), Err(DomLimit));
        assert_eq!(d.attr(body, "class"), None);
        assert_eq!(d.text_content(children), "original");

        d.set_text(text, "short");
        d.max_nodes += 4;
        d.max_data += 128;
        let clone = d.try_mutation(|d| d.clone_node(body, true)).unwrap();
        assert_eq!(d.text_content(d.el(clone).unwrap().template.unwrap()), "short");
        d.remove(clone);
        d.drop_document(doc);
        assert_eq!(d.data_bytes, 0);
    }

    #[test]
    fn page_throws_a_range_error_when_dom_storage_is_exhausted() {
        use crate::{
            net,
            page::{Page, Profile},
        };
        use std::sync::{Arc, mpsc};
        use std::time::Duration;

        let (tx, rx) = mpsc::channel();
        let mut page = Page::new(Arc::new(Profile::new(net::Client::new(Arc::default()), Arc::default())), tx, rx);
        {
            let mut d = page.dom_mut();
            d.max_nodes = d.node_count() + 1;
        }
        let result = page.eval(r#"
            const root = document.createElement('main');
            document.body.append(root);
            let names = [];
            for (const create of [() => document.createElement('input'), () => root.cloneNode(true), () => root.textContent = 'x']) {
                try { create(); } catch (e) { names.push(e.name); }
            }
            names.join(':') + ':' + root.childNodes.length
        "#, Duration::from_secs(2)).unwrap();
        assert_eq!(result, "RangeError:RangeError:RangeError:0");
    }

    #[test]
    fn template_contents_transfer_children_without_transferring_the_fragment() {
        let mut d = Dom::new();
        let template = d.new_element(html_name("template"));
        let content = d.el(template).unwrap().template.unwrap();
        let div = d.new_element(html_name("div"));
        d.append(content, div);
        d.append(div, content);
        assert_eq!(d.first_child(content), Some(div));
        let received = d.new_fragment();
        d.append(received, content);
        assert_eq!(d.children(received).collect::<Vec<_>>(), [div]);
        assert_eq!(d.first_child(content), None);
        assert_eq!(d.el(template).unwrap().template, Some(content));

        let shadow = d.attach_shadow(div, ShadowMode::Open).unwrap();
        let child = d.new_element(html_name("span"));
        d.append(shadow, child);
        d.append(received, shadow);
        assert_eq!(d.first_child(shadow), Some(child));
        assert_eq!(d.children(received).collect::<Vec<_>>(), [div]);
    }

    #[test]
    fn style_changes_preserve_removed_keys_and_recent_tree_moves() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let left = d.new_element(html_name("section"));
        let right = d.new_element(html_name("section"));
        let target = d.new_element(html_name("button"));
        d.append(doc, left);
        d.append(doc, right);
        d.append(left, target);
        d.set_attr(target, "class", "before");
        let style = d.style_version();
        let tree = d.tree_version();
        d.set_attr(target, "class", "after");
        assert_eq!(tree, d.tree_version());
        d.append(right, target);
        assert_ne!(tree, d.tree_version());
        let changes: Vec<_> = d.style_changes_since(style).unwrap().collect();
        assert!(matches!(changes.as_slice(), [
            StyleChange::Attr { node, name, old: Some(old) },
            StyleChange::Tree { parent: detached, root: gone },
            StyleChange::Tree { parent: inserted, root: moved },
        ] if *node == target && &**name == "class" && &**old == "before" &&
            *detached == left && *inserted == right && *gone == target && *moved == target));
        for n in 0..MAX_STYLE_CHANGES {
            d.set_attr(target, "id", &n.to_string());
        }
        assert!(d.style_changes_since(style).is_none());
    }

    #[test]
    fn external_radio_rejoins_its_new_group_when_form_id_changes() {
        let mut d = Dom::new();
        let root = d.new_element(html_name("main"));
        let form = d.new_element(html_name("form"));
        let plain = d.new_element(html_name("input"));
        let explicit = d.new_element(html_name("input"));
        d.set_attr(form, "id", "target");
        d.set_attr(explicit, "form", "target");
        for radio in [plain, explicit] {
            d.set_attr(radio, "type", "radio");
            d.set_attr(radio, "name", "choice");
            d.set_attr(radio, "checked", "");
        }
        for node in [form, plain, explicit] {
            d.append(root, node);
        }
        assert!(d.checked(plain) && d.checked(explicit));
        d.set_attr(form, "id", "other");
        assert!(!d.checked(plain) && d.checked(explicit));
        d.set_attr(form, "id", "target");
        d.set_checked(plain, true);
        d.append(root, form);
        assert!(d.checked(plain) && d.checked(explicit));
        d.remove(form);
        assert!(!d.checked(plain) && d.checked(explicit));
    }

    #[test]
    fn moving_selected_option_updates_both_selects() {
        let mut d = Dom::new();
        let first = d.new_element(html_name("select"));
        let second = d.new_element(html_name("select"));
        let a = d.new_element(html_name("option"));
        let b = d.new_element(html_name("option"));
        let c = d.new_element(html_name("option"));
        d.set_attr(b, "selected", "");
        d.set_attr(c, "selected", "");
        d.append(first, a);
        d.append(first, b);
        d.append(second, c);
        assert!(d.option_selected(b) && d.option_selected(c) && !d.option_selected(a));
        d.set_attr(second, "multiple", "");
        d.append(second, b);
        assert!(d.option_selected(a) && d.option_selected(b) && d.option_selected(c));
        d.remove_attr(second, "multiple");
        assert!(d.option_selected(a) && d.option_selected(b) && !d.option_selected(c));
    }

    #[test]
    fn large_radio_groups_and_selects_keep_the_last_selected_control() {
        let start = std::time::Instant::now();
        let dom = SharedDom::default();
        let doc = dom.borrow_mut().new_document("about:blank");
        let radix = "<input type=radio name=group checked>".repeat(20_000);
        let options = "<option selected>x</option>".repeat(20_000);
        let input = format!("<form>{radix}<select>{options}</select></form>");
        let mut parser = parse::DocParser::new(dom.clone(), doc, false);
        parser.feed(&input);
        parser.end();
        assert_eq!(parser.step(), parse::Step::Done);
        let d = dom.borrow();
        let form = d.first_child(d.body(doc).unwrap()).unwrap();
        let select = d.last_child(form).unwrap();
        let last_radio = d.prev(select).unwrap();
        let last_option = d.last_child(select).unwrap();
        assert_eq!(d.children(form).filter(|&n| d.checked(n)).collect::<Vec<_>>(), [last_radio]);
        assert_eq!(d.children(select).filter(|&n| d.option_selected(n)).collect::<Vec<_>>(), [last_option]);
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn a_password_stays_redacted_after_type_changes_and_cloning() {
        let dom = SharedDom::default();
        let doc = dom.borrow_mut().new_document("about:blank");
        let mut parser = parse::DocParser::new(dom.clone(), doc, false);
        parser.feed("<input type=password value=secret>");
        parser.end();
        assert_eq!(parser.step(), parse::Step::Done);
        let mut d = dom.borrow_mut();
        let body = d.body(doc).unwrap();
        let input = d.first_child(body).unwrap();
        d.set_attr(input, "type", "text");
        let clone = d.clone_node(input, false);
        d.append(body, clone);
        assert!(serialize::inner_html(&d, body).contains("secret"));
        let redacted = serialize::redacted_inner_html(&d, body);
        assert_eq!(redacted.matches("[redacted]").count(), 2);
        assert!(!redacted.contains("secret"));
    }

    #[test]
    fn resetting_after_last_document_drops_detached_nodes_without_reusing_ids() {
        let mut d = Dom::new();
        let frame = d.new_document("https://frame.test");
        let top = d.new_document("https://top.test");
        for _ in 0..ID_BLOCK * 2 {
            let node = d.new_text("old");
            d.append(top, node);
        }
        let detached = d.new_element(html_name("p"));
        d.append(top, detached);
        d.pin(detached);
        d.remove(detached);
        d.drop_document(top);
        assert!(d.exists(detached));

        d.reset_empty();
        assert!(d.exists(frame));
        assert!(d.exists(detached));

        d.drop_document(frame);
        let versions = (d.version(), d.style_version());
        d.reset_empty();
        assert!(!d.exists(detached));
        assert_eq!(d.node_count(), 0);
        assert_eq!((d.version(), d.style_version()), versions);

        let doc = d.new_document("https://new.test");
        assert_eq!(doc.get(), detached.get() + 1);
        assert_eq!(d.documents().collect::<Vec<_>>(), [doc]);
        let element = d.new_element(html_name("div"));
        d.set_attr(element, "id", "new");
        d.append(doc, element);
        assert_eq!(d.by_id(doc, "new"), Some(element));
        d.drop_document(doc);
        d.reset_empty();
        assert!(!d.exists(element));
        assert_eq!(d.new_document("https://next.test").get(), element.get() + 1);
    }

    #[test]
    fn resetting_retired_documents_releases_attached_and_pinned_nodes() {
        let mut d = Dom::new();
        let top = d.new_document("https://top.test");
        let frame = d.new_document("https://frame.test");
        let attached = d.new_element(html_name("main"));
        let detached = d.new_element(html_name("p"));
        d.set_top_document(top);
        d.append(top, attached);
        d.append(frame, detached);
        d.pin(detached);
        d.observe(frame, true);
        d.remove(detached);
        assert!(d.connected(attached) && d.exists(detached));

        let versions = (d.version(), d.style_version(), d.tree_version());
        d.reset_documents();
        assert_eq!(d.node_count(), 0);
        assert_eq!(d.documents().next(), None);
        assert!(![top, frame, attached, detached].into_iter().any(|id| d.exists(id)));
        assert!(d.take_mutations(frame).is_empty());
        assert_eq!((d.version(), d.style_version(), d.tree_version()), versions);

        let next = d.new_document("https://new.test");
        assert_eq!(next.get(), detached.get() + 1);
        d.unpin(detached);
        assert_eq!(d.documents().collect::<Vec<_>>(), [next]);
    }

    #[test]
    fn mutation_delivery_keeps_removed_nodes_readable_until_the_records_are_finished() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let body = d.new_element(html_name("body"));
        let child = d.new_text("old content");
        d.append(doc, body);
        d.append(body, child);
        d.observe(doc, true);
        d.set_text_content(body, "replacement");
        let records = d.take_mutations(doc);
        assert_eq!(records[0].removed, [child]);
        assert_eq!(d.text_content(child), "old content");
        d.finish_mutations(&records);
        assert!(!d.exists(child));

        let replacement = d.first_child(body).unwrap();
        d.remove(replacement);
        assert!(d.exists(replacement));
        d.observe(doc, false);
        assert!(!d.exists(replacement));

        let next = d.new_text("next");
        d.append(body, next);
        d.observe(doc, true);
        d.remove(next);
        d.drop_document(doc);
        assert!(!d.exists(next));
        assert!(d.take_mutations(doc).is_empty());
    }
}
