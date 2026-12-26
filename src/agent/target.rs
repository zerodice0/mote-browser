use std::{borrow::Cow, cell::Cell, collections::HashMap, fmt::Write};

use crate::{
    dom::{Dom, Kind, NodeId, style::Style},
    page::Page,
};

use super::{Refs, View};

pub(super) type Frames<'a> = dyn Fn(NodeId) -> Option<NodeId> + 'a;

pub(super) const NAME_PROBE: usize = 128;
const NAME_BUDGET: usize = 300_000;

pub(super) struct Walk {
    next: Option<NodeId>,
    stack: Vec<(NodeId, Children)>,
}

enum Children {
    Siblings(Option<NodeId>),
    Single(Option<NodeId>),
    Flat(std::vec::IntoIter<NodeId>),
}

pub(super) enum Visit {
    Enter(NodeId),
    Exit(NodeId),
}

impl Walk {
    pub(super) fn new(root: NodeId) -> Self {
        Self { next: Some(root), stack: Vec::new() }
    }

    pub(super) fn descend(&mut self, d: &Dom, id: NodeId, frame: Option<NodeId>) {
        let children = if frame.is_some() {
            Children::Single(frame)
        } else if d.el(id).is_some_and(|el| el.shadow.is_some()) || d.tag(id) == "slot" {
            Children::Flat(d.flat_children(id).into_iter())
        } else {
            Children::Siblings(d.first_child(id))
        };
        self.stack.push((id, children));
    }

    pub(super) fn leaf(&mut self, id: NodeId) {
        self.stack.push((id, Children::Single(None)));
    }

    pub(super) fn next(&mut self, d: &Dom) -> Option<Visit> {
        if let Some(id) = self.next.take() {
            return Some(Visit::Enter(id));
        }
        let (_, children) = self.stack.last_mut()?;
        let next = match children {
            Children::Siblings(next) => next.take().inspect(|&id| *next = d.next(id)),
            Children::Single(next) => next.take(),
            Children::Flat(iter) => iter.next(),
        };
        match next {
            Some(id) => Some(Visit::Enter(id)),
            None => self.stack.pop().map(|(id, _)| Visit::Exit(id)),
        }
    }
}

pub fn clean(text: &str, max: usize) -> String {
    let text = normalize(text, max);
    match quote_refs(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(quoted) => quoted,
    }
}

pub(super) fn normalize(text: &str, max: usize) -> String {
    if !text.is_empty()
        && text.len() <= max
        && text.is_ascii()
        && text.trim() == text
        && !text.contains("  ")
        && !text.bytes().any(|b| b.is_ascii_control())
    {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut remaining = max;
    append_clean(&mut out, text_prefix(text, max.saturating_mul(8).max(128)), &mut remaining);
    if remaining == 0 {
        out.truncate(out.trim_end().len());
    }
    out
}

pub(super) fn space(c: char) -> bool {
    c.is_whitespace() || c.is_control()
}

pub(super) fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{034f}' | '\u{0600}'..='\u{0605}' | '\u{061c}' | '\u{06dd}' | '\u{070f}'
        | '\u{0890}'..='\u{0891}' | '\u{08e2}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{13455}'
        | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(super) fn quote_refs(text: &str) -> Cow<'_, str> {
    quote_refs_in(text, false)
}

pub(super) fn quote_markdown_refs(text: &str) -> Cow<'_, str> {
    quote_refs_in(text, true)
}

fn quote_refs_in(text: &str, markdown: bool) -> Cow<'_, str> {
    let mut from = 0;
    let mut out = String::new();
    for (at, _) in text.match_indices('e') {
        let digits = text[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let after = &text[at + 1 + digits..];
        if digits == 0
            || text[..at].chars().next_back().is_some_and(word)
            || after.as_bytes().first().is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            || markdown && after.starts_with(r"\_")
        {
            continue;
        }
        out.push_str(&text[from..at]);
        out.push('\\');
        from = at;
    }
    if out.is_empty() {
        Cow::Borrowed(text)
    } else {
        out.push_str(&text[from..]);
        Cow::Owned(out)
    }
}

pub(super) fn literal_output(text: String, mark_refs: bool) -> String {
    let control = |c: char| c.is_control() && c != '\n' && c != '\t';
    let text = if text.chars().any(|c| control(c) || invisible(c)) {
        let mut safe = String::with_capacity(text.len());
        for c in text.chars() {
            if invisible(c) {
                continue;
            }
            if control(c) {
                let _ = write!(safe, "\\x{:02x}", c as u32);
            } else {
                safe.push(c);
            }
        }
        safe
    } else {
        text
    };
    if mark_refs && let Cow::Owned(safe) = quote_refs(&text) {
        return safe;
    }
    text
}

fn text_prefix(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn append_clean(out: &mut String, text: &str, remaining: &mut usize) {
    let mut gap = false;
    for c in text.chars() {
        if invisible(c) {
            continue;
        }
        if space(c) {
            gap = !out.is_empty();
            continue;
        }
        if *remaining == 0 {
            break;
        }
        if gap {
            if *remaining == 1 {
                *remaining = 0;
                break;
            }
            out.push(' ');
            *remaining -= 1;
            gap = false;
        }
        out.push(c);
        *remaining -= 1;
    }
}

pub(super) fn password(d: &Dom, id: NodeId) -> bool {
    d.was_password(id) || d.tag(id) == "input" && input_type(d, id).eq_ignore_ascii_case("password")
}

pub(super) fn password_value(d: &Dom, id: NodeId) -> &str {
    d.el(id)
        .and_then(|el| el.form.as_ref())
        .and_then(|form| form.value.as_deref())
        .or_else(|| d.attr(id, "value"))
        .unwrap_or("")
}

pub(super) fn password_value_present(d: &Dom, id: NodeId) -> bool {
    !password_value(d, id).is_empty()
}

pub(super) fn uploaded_files(d: &Dom, id: NodeId) -> &[crate::dom::UploadedFile] {
    d.el(id).and_then(|el| el.form.as_deref()).map_or(&[], |form| &form.files)
}

pub(super) fn input_type(d: &Dom, id: NodeId) -> &str {
    d.attr(id, "type").unwrap_or("text")
}

pub(super) fn resolve_url(d: &Dom, id: NodeId, href: &str) -> Option<url::Url> {
    let doc = d.document_of(id)?;
    let Kind::Document(data) = d.kind(doc) else { return None };
    let url = url::Url::parse(&data.url).ok()?;
    let base = d
        .head(doc)
        .and_then(|head| {
            d.descendants(head).find_map(|node| d.is_html(node, "base").then(|| d.attr(node, "href")).flatten())
        })
        .and_then(|href| url.join(href).ok())
        .unwrap_or(url);
    base.join(href).ok()
}

pub(super) fn format_url(url: &str) -> Cow<'_, str> {
    let encode = |c: char| c.is_control() || c.is_whitespace() || invisible(c) || matches!(c, '<' | '>' | '"' | '\\');
    let Some(start) = url.find(encode) else { return Cow::Borrowed(url) };
    let mut out = String::with_capacity(url.len());
    out.push_str(&url[..start]);
    for c in url[start..].chars() {
        if encode(c) {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(out, "%{byte:02X}");
            }
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

pub(super) fn short_url(url: &str, max: usize) -> String {
    let raw_end = url.char_indices().nth(max).map_or(url.len(), |(end, _)| end);
    let shown = format_url(&url[..raw_end]);
    let end = shown.char_indices().nth(max).map_or(shown.len(), |(end, _)| end);
    if raw_end == url.len() && end == shown.len() {
        return shown.into_owned();
    }
    let mut out = shown[..end].to_owned();
    out.push('…');
    out
}

pub(super) fn role(d: &Dom, id: NodeId) -> &str {
    let tag = d.tag(id);
    if tag.is_empty() {
        return "";
    }
    if let Some(explicit) = d.attr(id, "role").and_then(|r| r.split_ascii_whitespace().find(|r| locator_role(r))) {
        return explicit;
    }
    match tag {
        "a" | "area" if d.attr(id, "href").is_some() => "link",
        "button" | "summary" => "button",
        "textarea" => "textbox",
        "input" => {
            let kind = input_type(d, id);
            if ["button", "submit", "reset", "image", "file", "color"].iter().any(|s| kind.eq_ignore_ascii_case(s)) {
                "button"
            } else if kind.eq_ignore_ascii_case("checkbox") {
                "checkbox"
            } else if kind.eq_ignore_ascii_case("radio") {
                "radio"
            } else if kind.eq_ignore_ascii_case("range") {
                "slider"
            } else if kind.eq_ignore_ascii_case("number") {
                "spinbutton"
            } else if kind.eq_ignore_ascii_case("search") {
                if d.attr(id, "list").is_some() { "combobox" } else { "searchbox" }
            } else if kind.eq_ignore_ascii_case("hidden") {
                ""
            } else if d.attr(id, "list").is_some() {
                "combobox"
            } else {
                "textbox"
            }
        }
        "select"
            if d.attr(id, "multiple").is_some()
                || d.attr(id, "size").and_then(|s| s.parse::<u32>().ok()).unwrap_or(0) > 1 =>
        {
            "listbox"
        }
        "select" => "combobox",
        "option" => "option",
        "output" => "status",
        "progress" => "progressbar",
        "meter" => "meter",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
        "nav" => "navigation",
        "footer" => "contentinfo",
        "header" => "banner",
        "img" => "img",
        "ul" | "ol" | "menu" => "list",
        "li" => "listitem",
        "tr" => "row",
        "td" => "cell",
        "th" => "columnheader",
        "dialog" | "form" | "iframe" | "main" | "article" | "table" => tag,
        _ if d.attr(id, "contenteditable").is_some_and(|v| !v.eq_ignore_ascii_case("false")) => "textbox",
        _ => "",
    }
}

pub(super) fn semantic_action(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "checkbox"
            | "radio"
            | "switch"
            | "combobox"
            | "listbox"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "tab"
            | "option"
            | "slider"
            | "spinbutton"
            | "treeitem"
    )
}

fn click_marked(d: &Dom, id: NodeId) -> bool {
    d.clickable(id)
        || d.attr(id, "onclick").is_some()
        || d.attr(id, "tabindex").and_then(|s| s.trim().parse::<i32>().ok()).is_some_and(|n| n >= 0)
}

pub(super) fn action_role<'a>(d: &'a Dom, style: &mut Style, id: NodeId, role: &'a str) -> Option<&'a str> {
    if semantic_action(role) {
        return Some(role);
    }
    if !matches!(role, "" | "none" | "presentation" | "listitem" | "img")
        || matches!(
            d.tag(id),
            "" | "html"
                | "body"
                | "main"
                | "header"
                | "footer"
                | "nav"
                | "section"
                | "article"
                | "aside"
                | "form"
                | "fieldset"
                | "table"
                | "td"
                | "th"
        )
        || !click_marked(d, id)
    {
        return None;
    }
    let mut walk = Walk::new(id);
    for _ in 0..NAME_PROBE {
        let Some(event) = walk.next(d) else {
            return (visible_text(d, style, id, 61).chars().count() <= 60).then_some("button");
        };
        let Visit::Enter(node) = event else { continue };
        if id != node {
            if pruned(d, style, node) {
                continue;
            }
            let child_role = self::role(d, node);
            if semantic_action(child_role) || child_role == "heading" || click_marked(d, node) {
                return None;
            }
        }
        walk.descend(d, node, None);
    }
    None
}

pub(super) fn disabled(d: &Dom, id: NodeId) -> bool {
    d.disabled(id) || ancestors(d, id).any(|p| yes(d, p, "aria-disabled"))
}

#[derive(Default)]
pub(super) struct Disabled {
    aria: HashMap<NodeId, bool>,
    fieldset: HashMap<NodeId, bool>,
    legend: HashMap<NodeId, Option<NodeId>>,
    path: Vec<NodeId>,
}

impl Disabled {
    pub(super) fn get(&mut self, d: &Dom, id: NodeId) -> bool {
        if Self::inherited(
            &mut self.aria,
            &mut self.path,
            id,
            |n| d.flat_parent(n),
            |node, _| yes(d, node, "aria-disabled"),
        ) {
            return true;
        }
        match d.tag(id) {
            "option" | "optgroup" => d.disabled(id),
            "button" | "input" | "select" | "textarea" | "fieldset" => {
                if !d.is_html(id, d.tag(id)) {
                    return false;
                }
                d.attr(id, "disabled").is_some()
                    || Self::inherited(
                        &mut self.fieldset,
                        &mut self.path,
                        id,
                        |n| d.parent(n),
                        |node, parent| {
                            let Some(parent) =
                                parent.filter(|&n| d.is_html(n, "fieldset") && d.attr(n, "disabled").is_some())
                            else {
                                return false;
                            };
                            *self
                                .legend
                                .entry(parent)
                                .or_insert_with(|| d.children(parent).find(|&n| d.is_html(n, "legend")))
                                != Some(node)
                        },
                    )
            }
            _ => false,
        }
    }

    fn inherited(
        cached: &mut HashMap<NodeId, bool>,
        path: &mut Vec<NodeId>,
        mut id: NodeId,
        mut parent: impl FnMut(NodeId) -> Option<NodeId>,
        mut local: impl FnMut(NodeId, Option<NodeId>) -> bool,
    ) -> bool {
        let mut disabled = loop {
            if let Some(&value) = cached.get(&id) {
                break value;
            }
            let p = parent(id);
            path.push(id);
            let Some(p) = p else { break false };
            id = p;
        };
        for node in path.drain(..).rev() {
            disabled |= local(node, parent(node));
            cached.insert(node, disabled);
        }
        disabled
    }
}

fn ancestors(d: &Dom, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(Some(id), |&node| d.flat_parent(node))
}

pub(super) fn yes(d: &Dom, id: NodeId, attr: &str) -> bool {
    d.attr(id, attr).is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

pub(super) fn pruned(d: &Dom, style: &mut Style, id: NodeId) -> bool {
    matches!(d.tag(id), "head" | "style" | "script" | "template" | "noscript" | "title")
        || d.tag(id) == "input" && input_type(d, id).eq_ignore_ascii_case("hidden")
        || d.el(id).is_some() && (yes(d, id, "aria-hidden") || style.hidden_content(d, id) || style.inert(d, id))
}

pub(super) fn visible(d: &Dom, style: &mut Style, id: NodeId) -> bool {
    d.exists(id) && d.connected(id) && !ancestors(d, id).any(|p| pruned(d, style, p))
}

pub(super) type Modals = [(NodeId, NodeId)];

pub(super) fn modal(modals: &Modals, doc: NodeId) -> Option<NodeId> {
    modals.iter().rev().find_map(|&(owner, dialog)| (owner == doc).then_some(dialog))
}

pub(super) fn visible_text(d: &Dom, style: &mut Style, root: NodeId, limit: usize) -> String {
    let steps = if limit == usize::MAX { usize::MAX } else { NAME_PROBE };
    collect_text(d, style, root, limit, steps, &Cell::new(steps), None)
}

fn collect_text(
    d: &Dom,
    style: &mut Style,
    root: NodeId,
    limit: usize,
    mut steps: usize,
    fuel: &Cell<usize>,
    naming: Option<NodeId>,
) -> String {
    let mut text = String::new();
    let mut remaining = limit;
    let mut walk = Walk::new(root);
    let mut gap = false;
    while remaining > 0 && steps > 0 && fuel.get() > 0 {
        let Some(event) = walk.next(d) else { break };
        steps -= 1;
        fuel.set(fuel.get() - 1);
        match event {
            Visit::Enter(id) => {
                if id != root && (Some(id) == naming || pruned(d, style, id) || d.tag(id) == "svg") {
                    continue;
                }
                let embedded = if id != root && naming.is_some() && d.el(id).is_some() {
                    embedded_value(d, style, id, fuel)
                } else {
                    None
                };
                let item = if let Some(value) = &embedded {
                    gap |= !text.is_empty();
                    Some(value.as_str())
                } else {
                    match d.kind(id) {
                        Kind::Text(s) | Kind::Cdata(s) => Some(s.as_str()),
                        Kind::Element(_) if d.tag(id) == "img" => d.attr(id, "alt"),
                        Kind::Element(_) if d.tag(id) == "br" => {
                            gap = !text.is_empty();
                            None
                        }
                        Kind::Element(_) | Kind::Document(_) | Kind::Fragment { .. } => {
                            if id != root && style.is_block(d, id) {
                                gap = !text.is_empty();
                            }
                            walk.descend(d, id, None);
                            None
                        }
                        _ => None,
                    }
                };
                if let Some(item) = item {
                    let item = text_prefix(item, if limit == usize::MAX { usize::MAX } else { 1024 });
                    let had_text = !text.is_empty();
                    let word = !item.trim_matches(space).is_empty();
                    if had_text && word && (gap || item.starts_with(space)) {
                        if remaining <= 1 {
                            break;
                        }
                        text.push(' ');
                        remaining -= 1;
                    }
                    append_clean(&mut text, item.trim_matches(space), &mut remaining);
                    gap = !text.is_empty() && (embedded.is_some() || item.ends_with(space) || !word && gap);
                }
            }
            Visit::Exit(id) if id != root && d.el(id).is_some() && style.is_block(d, id) => gap = !text.is_empty(),
            Visit::Exit(_) => (),
        }
    }
    text
}

fn embedded_value(d: &Dom, style: &mut Style, id: NodeId, fuel: &Cell<usize>) -> Option<String> {
    if password(d, id) {
        return Some(if password_value_present(d, id) { "•••".into() } else { String::new() });
    }
    let r = role(d, id);
    match r {
        "textbox" | "searchbox" if d.tag(id) == "input" => Some(normalize(password_value(d, id), 160)),
        "textbox" | "searchbox" => Some(
            d.el(id)
                .and_then(|el| el.form.as_deref())
                .and_then(|form| form.value.as_deref())
                .map_or_else(|| collect_text(d, style, id, 160, NAME_PROBE, fuel, None), |value| normalize(value, 160)),
        ),
        "combobox" | "listbox" if d.tag(id) == "input" => Some(normalize(password_value(d, id), 160)),
        "combobox" | "listbox" => {
            let mut selected = String::new();
            for option in d.descendants(id).take(NAME_PROBE) {
                if d.tag(option) == "option" && d.option_selected(option)
                    || role(d, option) == "option" && yes(d, option, "aria-selected")
                {
                    let name = d.attr(option, "aria-label").or_else(|| d.attr(option, "label")).map_or_else(
                        || collect_text(d, style, option, 160, NAME_PROBE, fuel, None),
                        |name| normalize(name, 160),
                    );
                    join_name(&mut selected, &name);
                    if selected.len() >= 320 {
                        break;
                    }
                }
            }
            Some(selected)
        }
        "slider" | "spinbutton" | "scrollbar" | "progressbar" | "meter" => Some(normalize(
            d.attr(id, "aria-valuetext")
                .or_else(|| d.attr(id, "aria-valuenow"))
                .unwrap_or_else(|| password_value(d, id)),
            160,
        )),
        _ => None,
    }
}

fn labelable(d: &Dom, id: NodeId) -> bool {
    let tag = d.tag(id);
    (matches!(tag, "button" | "meter" | "output" | "progress" | "select" | "textarea")
        || tag == "input" && !input_type(d, id).eq_ignore_ascii_case("hidden"))
        && d.is_html(id, tag)
}

#[derive(Default)]
struct LabelIndex<'a> {
    ids: HashMap<&'a str, NodeId>,
    labels: HashMap<&'a str, Vec<NodeId>>,
}

pub(super) struct Names<'a> {
    dom: &'a Dom,
    indexed: HashMap<NodeId, LabelIndex<'a>>,
    roots: HashMap<NodeId, NodeId>,
    path: Vec<NodeId>,
    fuel: Cell<usize>,
}

impl<'a> Names<'a> {
    pub(super) fn new(dom: &'a Dom) -> Self {
        Self { dom, indexed: HashMap::new(), roots: HashMap::new(), path: Vec::new(), fuel: Cell::new(NAME_BUDGET) }
    }

    fn scope(&mut self, id: NodeId) -> NodeId {
        let mut node = id;
        let root = loop {
            if let Some(&root) = self.roots.get(&node) {
                break root;
            }
            self.path.push(node);
            let Some(parent) = self.dom.parent(node) else { break node };
            node = parent;
        };
        for node in self.path.drain(..) {
            self.roots.insert(node, root);
        }
        root
    }

    pub(super) fn text(&self, style: &mut Style, id: NodeId, max: usize) -> String {
        collect_text(self.dom, style, id, max, NAME_PROBE, &self.fuel, None)
    }

    fn index(&mut self, scope: NodeId) -> &LabelIndex<'a> {
        self.indexed.entry(scope).or_insert_with(|| {
            let mut index = LabelIndex::default();
            for id in self.dom.descendants(scope) {
                if let Some(key) = self.dom.attr(id, "id") {
                    index.ids.entry(key).or_insert(id);
                }
                if self.dom.tag(id) == "label"
                    && let Some(key) = self.dom.attr(id, "for")
                {
                    index.labels.entry(key).or_default().push(id);
                }
            }
            index
        })
    }

    pub(super) fn label_control(&mut self, label: NodeId) -> Option<NodeId> {
        let d = self.dom;
        if let Some(key) = d.attr(label, "for") {
            let scope = self.scope(label);
            self.index(scope).ids.get(key).copied().filter(|&id| labelable(d, id))
        } else {
            d.descendants(label).take(NAME_PROBE).find(|&id| labelable(d, id))
        }
    }

    pub(super) fn name(&mut self, style: &mut Style, id: NodeId, infer: bool) -> String {
        self.name_with_text(style, id, infer, None)
    }

    fn name_with_text(&mut self, style: &mut Style, id: NodeId, infer: bool, content: Option<&str>) -> String {
        let d = self.dom;
        let tag = d.tag(id);
        if let Some(ids) = d.attr(id, "aria-labelledby") {
            let scope = self.scope(id);
            let mut name = String::new();
            for key in ids.split_ascii_whitespace().take(NAME_PROBE) {
                let Some(&label) = self.index(scope).ids.get(key) else { continue };
                if label_visible(d, style, label, &self.fuel) {
                    let text = own_label(d, style, label, id, &self.fuel);
                    join_name(&mut name, &text);
                    if name.len() >= 320 {
                        break;
                    }
                }
            }
            if !name.is_empty() {
                return normalize(&name, 160);
            }
        }
        if let Some(text) = nonempty(d.attr(id, "aria-label")) {
            return normalize(text, 160);
        }
        if labelable(d, id) {
            let implicit = std::iter::successors(d.parent(id), |&node| d.parent(node))
                .take(NAME_PROBE)
                .find(|&p| d.tag(p) == "label" && d.attr(p, "for").is_none() && self.label_control(p) == Some(id));
            let mut name = String::new();
            if let Some(key) = d.attr(id, "id") {
                let scope = self.scope(id);
                for i in 0..NAME_PROBE {
                    if self.index(scope).ids.get(key) != Some(&id) {
                        break;
                    }
                    let Some(&label) = self.index(scope).labels.get(key).and_then(|labels| labels.get(i)) else {
                        break;
                    };
                    if label_visible(d, style, label, &self.fuel) {
                        join_name(&mut name, &own_label(d, style, label, id, &self.fuel));
                        if name.len() >= 320 {
                            break;
                        }
                    }
                }
            }
            if let Some(label) = implicit.filter(|&l| label_visible(d, style, l, &self.fuel)) {
                join_name(&mut name, &own_label(d, style, label, id, &self.fuel));
            }
            if !name.is_empty() {
                return normalize(&name, 160);
            }
        }
        for key in ["alt", "title", "placeholder"] {
            if let Some(text) = nonempty(d.attr(id, key)) {
                let result = normalize(text, 160);
                return if key == "title"
                    && infer
                    && role(d, id) == "button"
                    && !matches!(tag, "input")
                    && content.map_or_else(|| self.text(style, id, 1).is_empty(), str::is_empty)
                {
                    format!("{result}?")
                } else {
                    result
                };
            }
        }
        if tag == "button"
            || tag == "input"
                && !password(d, id)
                && ["button", "submit", "reset", "image"].iter().any(|k| input_type(d, id).eq_ignore_ascii_case(k))
        {
            if let Some(value) = nonempty(d.attr(id, "value")) {
                return normalize(value, 160);
            }
            if tag == "input" && input_type(d, id).eq_ignore_ascii_case("submit") {
                return "Submit".into();
            }
            if tag == "input" && input_type(d, id).eq_ignore_ascii_case("reset") {
                return "Reset".into();
            }
        }
        if matches!(tag, "select" | "textarea") || password(d, id) {
            return String::new();
        }
        let text = content.map_or_else(|| self.text(style, id, 160), |text| normalize(text, 160));
        if !text.is_empty() {
            return text;
        }
        if infer && (semantic_action(role(d, id)) || click_marked(d, id)) {
            for descendant in d.descendants(id).take(NAME_PROBE) {
                if d.tag(descendant) == "title"
                    && d.parent(descendant).is_some_and(|p| d.tag(p) == "svg" && label_visible(d, style, p, &self.fuel))
                {
                    let title = self.text(style, descendant, 80);
                    if !title.is_empty() {
                        return format!("{title}?");
                    }
                }
            }
            if let Some(href) = d.attr(id, "href")
                && let Some(hint) = href_hint(href)
            {
                return format!("{hint}?");
            }
            for node in std::iter::once(id).chain(
                d.descendants(id)
                    .take(NAME_PROBE)
                    .filter(|&child| matches!(d.tag(child), "svg" | "i" | "span" | "div")),
            ) {
                if let Some(hint) =
                    d.attr(node, "class").and_then(|classes| classes.split_ascii_whitespace().find_map(icon_class))
                {
                    return format!("{}?", normalize(&hint.replace(['-', '_'], " "), 60));
                }
            }
            if matches!(role(d, id), "button" | "link") || click_marked(d, id) {
                return "unlabeled?".into();
            }
        }
        String::new()
    }
}

fn href_hint(href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href == "#" {
        return None;
    }
    let absolute = url::Url::parse(href).ok();
    let hint = if let Some(url) = &absolute {
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        url.path().trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty()).or_else(|| url.host_str())
    } else {
        let path = href.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
        path.rsplit('/').next().filter(|s| !s.is_empty()).or_else(|| href.strip_prefix('#'))
    }?;
    let name = normalize(&hint.replace(['-', '_'], " "), 60);
    (!name.is_empty()).then_some(name)
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(|s| s.trim_matches(space)).filter(|s| !s.is_empty())
}

fn label_visible(d: &Dom, style: &mut Style, id: NodeId, fuel: &Cell<usize>) -> bool {
    for parent in ancestors(d, id) {
        let Some(left) = fuel.get().checked_sub(1) else { return false };
        fuel.set(left);
        if pruned(d, style, parent) {
            return false;
        }
    }
    true
}

fn own_label(d: &Dom, style: &mut Style, id: NodeId, subject: NodeId, fuel: &Cell<usize>) -> String {
    for attr in ["aria-label", "alt"] {
        if let Some(label) = d.attr(id, attr) {
            let name = normalize(label, 160);
            if !name.is_empty() {
                return name;
            }
        }
    }
    collect_text(d, style, id, 160, NAME_PROBE, fuel, Some(subject))
}

fn join_name(name: &mut String, part: &str) {
    if !part.is_empty() {
        if !name.is_empty() {
            name.push(' ');
        }
        name.push_str(part);
    }
}

fn icon_class(class: &str) -> Option<&str> {
    if matches!(class, "close" | "search" | "hamburger" | "dismiss") {
        return Some(class);
    }
    ["icon-", "icon_", "fa-", "mdi-", "lucide-", "bi-", "btn-"]
        .iter()
        .find_map(|prefix| class.strip_prefix(prefix))
        .filter(|hint| {
            !hint.is_empty() && !matches!(*hint, "solid" | "regular" | "brands" | "fw" | "lg" | "sm" | "xs" | "spin")
        })
}

pub(super) fn is_ref(s: &str) -> bool {
    s.strip_prefix('e').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn locator_role(s: &str) -> bool {
    matches!(
        s,
        "alert"
            | "alertdialog"
            | "article"
            | "banner"
            | "button"
            | "cell"
            | "checkbox"
            | "columnheader"
            | "combobox"
            | "contentinfo"
            | "dialog"
            | "form"
            | "grid"
            | "gridcell"
            | "group"
            | "heading"
            | "iframe"
            | "img"
            | "link"
            | "list"
            | "listbox"
            | "listitem"
            | "log"
            | "main"
            | "menu"
            | "menubar"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "meter"
            | "navigation"
            | "none"
            | "option"
            | "presentation"
            | "progressbar"
            | "radio"
            | "radiogroup"
            | "region"
            | "row"
            | "rowheader"
            | "search"
            | "searchbox"
            | "separator"
            | "slider"
            | "spinbutton"
            | "status"
            | "switch"
            | "tab"
            | "table"
            | "tablist"
            | "tabpanel"
            | "textbox"
            | "toolbar"
            | "tooltip"
            | "tree"
            | "treegrid"
            | "treeitem"
            | "application"
            | "blockquote"
            | "caption"
            | "code"
            | "comment"
            | "complementary"
            | "definition"
            | "deletion"
            | "directory"
            | "document"
            | "emphasis"
            | "feed"
            | "figure"
            | "generic"
            | "graphics-document"
            | "graphics-object"
            | "graphics-symbol"
            | "insertion"
            | "marquee"
            | "math"
            | "note"
            | "paragraph"
            | "rowgroup"
            | "scrollbar"
            | "strong"
            | "subscript"
            | "superscript"
            | "suggestion"
            | "term"
            | "time"
    )
}

struct Pattern<'a> {
    role: Option<&'a str>,
    text: &'a str,
    ordinal: Option<usize>,
    text_only: bool,
}

impl<'a> Pattern<'a> {
    fn new(target: &'a str) -> Self {
        let mut pattern = Self { role: None, text: target, ordinal: None, text_only: false };
        if let Some((name, value)) = target.split_once(':') {
            if name == "text" {
                pattern.text_only = true;
                pattern.text = value.trim();
            } else if locator_role(&name.to_ascii_lowercase()) || matches!(name, "nav" | "footer") {
                pattern.role = Some(match name {
                    "nav" => "navigation",
                    "footer" => "contentinfo",
                    _ => name,
                });
                pattern.text = value.trim();
                if let Some((name, n)) = pattern.text.rsplit_once('#')
                    && let Ok(n) = n.parse::<usize>()
                {
                    pattern.text = name.trim_end();
                    pattern.ordinal = Some(n);
                }
            }
        }
        pattern
    }
}

struct Hit {
    id: NodeId,
    name: String,
    rank: u8,
    fallback_button: bool,
}

fn rank(text: &str, query: &str, lower: &str) -> u8 {
    if query.is_empty() || text == query {
        3
    } else if text.eq_ignore_ascii_case(query) {
        2
    } else if text.is_ascii() && query.is_ascii() {
        if text.as_bytes().windows(lower.len()).any(|w| w.eq_ignore_ascii_case(lower.as_bytes())) { 1 } else { 0 }
    } else {
        let text = text.to_lowercase();
        if text == lower {
            2
        } else if text.contains(lower) {
            1
        } else {
            0
        }
    }
}

fn hits(
    d: &Dom,
    style: &mut Style,
    root: NodeId,
    frames: &Frames<'_>,
    pattern: &Pattern<'_>,
    mut record: impl FnMut(Hit),
) {
    let mut walk = Walk::new(root);
    let mut names = Names::new(d);
    let lower = pattern.text.to_lowercase();
    while let Some(event) = walk.next(d) {
        let Visit::Enter(id) = event else { continue };
        if pruned(d, style, id) {
            continue;
        }
        let native = role(d, id);
        let label_for_control = d.tag(id) == "label" && names.label_control(id).is_some();
        let act = if label_for_control { None } else { action_role(d, style, id, native) };
        let r = act.unwrap_or(native);
        let interactive = act.is_some();
        if d.el(id).is_some()
            && (pattern.text_only || !label_for_control)
            && pattern.role.is_none_or(|r0| r0.eq_ignore_ascii_case(r))
        {
            let direct = d.children(id).find_map(|child| match d.kind(child) {
                Kind::Text(text) if !text.trim_matches(space).is_empty() => Some(text.as_str()),
                _ => None,
            });
            let named = interactive
                || pattern.role.is_some()
                || r == "heading"
                || d.attr(id, "aria-label").is_some()
                || d.attr(id, "aria-labelledby").is_some();
            let text_block = matches!(d.tag(id), "label" | "p" | "li" | "td" | "th" | "caption");
            if (named || text_block || direct.is_some())
                && (interactive
                    || pattern.text_only
                    || !ancestors(d, id)
                        .skip(1)
                        .take(NAME_PROBE)
                        .any(|parent| d.tag(parent) == "label" && names.label_control(parent).is_some()))
            {
                let text = if named || text_block {
                    names.text(style, id, 320)
                } else {
                    normalize(direct.unwrap_or_default(), 320)
                };
                let name = if pattern.text_only || !named {
                    String::new()
                } else {
                    names.name_with_text(style, id, true, Some(&text))
                };
                let mut score = if text.is_empty() { 0 } else { rank(&text, pattern.text, &lower) };
                if !pattern.text_only {
                    for alt in
                        [Some(name.as_str()), d.attr(id, "placeholder"), d.attr(id, "aria-label"), d.attr(id, "title")]
                    {
                        if let Some(alt) = alt.filter(|s| !s.is_empty()) {
                            let plain = alt.strip_suffix('?').unwrap_or(alt);
                            score = score.max(rank(plain, pattern.text, &lower));
                            if score == 3 {
                                break;
                            }
                        }
                    }
                }
                let label = if name.is_empty() { text } else { name };
                if (score != 0 || named) && (!label.is_empty() || pattern.role.is_some()) {
                    let rank = score * 2 + u8::from(score != 0 && interactive && !pattern.text_only);
                    record(Hit { id, name: label, rank, fallback_button: r == "button" && native != r });
                }
            }
        }
        if interactive && !matches!(r, "listbox" | "combobox" | "treeitem") {
            continue;
        }
        if d.tag(id) == "iframe" {
            if let Some(doc) = frames(id) {
                walk.descend(d, id, Some(doc));
            }
        } else {
            walk.descend(d, id, None);
        }
    }
}

fn describe(d: &Dom, refs: &mut Refs, hit: &Hit) -> String {
    let r = if hit.fallback_button { "button" } else { role(d, hit.id) };
    let r = if r.is_empty() { "generic" } else { r };
    let mut out = format!("e{} {r}", refs.number(hit.id));
    if !hit.name.is_empty() {
        let _ = write!(out, " {}", clean(&hit.name, 120));
    }
    out
}

pub(super) fn root(d: &Dom, doc: NodeId, modals: &Modals) -> NodeId {
    modal(modals, doc).unwrap_or_else(|| d.body(doc).unwrap_or(doc))
}

pub(super) fn same_frame(p: &Page, iframe: NodeId) -> Option<NodeId> {
    p.frame_doc(iframe).filter(|&doc| p.frame_origin(doc).is_some_and(|(same, _)| same))
}

fn cross_frame_hint(
    p: &Page,
    d: &Dom,
    style: &mut Style,
    view: &mut View,
    root: NodeId,
    modals: &Modals,
) -> Option<String> {
    let mut walk = Walk::new(root);
    while let Some(event) = walk.next(d) {
        let Visit::Enter(node) = event else { continue };
        if pruned(d, style, node) {
            continue;
        }
        if d.tag(node) != "iframe" {
            walk.descend(d, node, None);
            continue;
        }
        let Some(doc) = p.frame_doc(node) else { continue };
        let Some((same, origin)) = p.frame_origin(doc) else { continue };
        if same {
            walk.descend(d, node, Some(self::root(d, doc, modals)));
        } else {
            let number = view.refs.number(node);
            let origin = short_url(&origin, 180);
            return Some(format!(
                "Cross-origin iframe e{number} ({origin}) was not searched; use mote snap --in e{number} to inspect it"
            ));
        }
    }
    None
}

pub fn find_target(p: &mut Page, v: &mut View, t: &str) -> Result<NodeId, String> {
    let t = t.trim();
    if t.is_empty() {
        return Err("Empty target; use mote snap to find a reference".into());
    }
    if is_ref(t) {
        let d = p.dom();
        return v
            .refs
            .get(t)
            .filter(|&id| d.exists(id) && d.connected(id))
            .ok_or_else(|| format!("{t} is stale; run mote snap for current references"));
    }
    let modals = p.modal_dialogs();
    let (dom, style, selectors) = p.shared();
    let d = dom.borrow();
    let mut style = style.borrow_mut();
    let root = root(&d, p.doc(), &modals);
    let frames = |id| same_frame(p, id).map(|doc| modal(&modals, doc).unwrap_or(doc));
    if let Some(css) = t.strip_prefix("css:") {
        let mut selectors = selectors.borrow_mut();
        let mut matches = Vec::new();
        let scope = if root == d.body(p.doc()).unwrap_or(p.doc()) { p.doc() } else { root };
        let mut scopes = vec![scope];
        let mut hidden = None;
        while let Some(scope) = scopes.pop() {
            let nodes = selectors
                .query_all(&d, scope, css)
                .map_err(|e| format!("Invalid CSS selector: {}", clean(&e.0, 160)))?;
            let self_match = d.el(scope).is_some() && selectors.matches(&d, scope, css).unwrap_or(false);
            for id in self_match.then_some(scope).into_iter().chain(nodes) {
                if visible(&d, &mut style, id) {
                    matches.push(id);
                } else if hidden.is_none() {
                    hidden = Some(id);
                }
            }
            if matches.len() >= 6 {
                break;
            }
            for id in d.descendants(scope).filter(|&n| d.tag(n) == "iframe") {
                if visible(&d, &mut style, id)
                    && let Some(frame) = frames(id)
                {
                    scopes.push(frame);
                }
            }
        }
        return match matches.as_slice() {
            [id] => Ok(*id),
            [] if hidden.is_some() => Ok(hidden.unwrap_or(scope)),
            [] => {
                let hint =
                    cross_frame_hint(p, &d, &mut style, v, root, &modals).unwrap_or_else(|| "try mote snap".into());
                Err(format!("No match for css:{}; {hint}", clean(css, 120)))
            }
            _ => {
                let mut names = Names::new(&d);
                let labels: Vec<_> = matches
                    .into_iter()
                    .take(5)
                    .map(|id| {
                        let fallback_button = action_role(&d, &mut style, id, role(&d, id)) == Some("button");
                        describe(
                            &d,
                            &mut v.refs,
                            &Hit { id, name: names.name(&mut style, id, true), rank: 0, fallback_button },
                        )
                    })
                    .collect();
                Err(format!(
                    "CSS matched multiple elements: {}; use a reference or a narrower selector",
                    labels.join(" · ")
                ))
            }
        };
    }
    let mut pattern = Pattern::new(t);
    let query = normalize(pattern.text, usize::MAX);
    pattern.text = &query;
    let mut matched = Vec::new();
    let mut count = 0;
    let mut best = 0;
    let max = pattern.ordinal.unwrap_or(5);
    let mut chosen = None;
    let mut near = Vec::new();
    hits(&d, &mut style, root, &frames, &pattern, |hit| {
        if hit.rank == 0 {
            if !hit.name.is_empty() {
                let distance = difference(pattern.text, &hit.name);
                if near.len() < 3 || near.last().is_some_and(|(s, _)| distance < *s) {
                    near.push((distance, hit));
                    near.sort_by_key(|(distance, _)| *distance);
                    near.truncate(3);
                }
            }
            return;
        }
        if hit.rank < best {
            return;
        }
        if hit.rank > best {
            best = hit.rank;
            matched.clear();
            count = 0;
            chosen = None;
        }
        count += 1;
        if count == max {
            chosen = Some(hit.id);
        }
        if matched.len() < 5 {
            matched.push(hit);
        }
    });
    if let Some(n) = pattern.ordinal {
        return chosen.ok_or_else(|| format!("Match #{n} unavailable ({count} found); use mote find"));
    }
    if count == 1 {
        return Ok(matched[0].id);
    }
    if !matched.is_empty() {
        let labels: Vec<_> = matched.iter().map(|hit| describe(&d, &mut v.refs, hit)).collect();
        return Err(format!("{count} matches: {}; use a reference or role:name#N", labels.join(" · ")));
    }
    let mut names = Names::new(&d);
    if !pattern.text_only && !pattern.text.is_empty() {
        let query = pattern.text.to_lowercase();
        for id in d.descendants(d.body(p.doc()).unwrap_or_else(|| p.doc())) {
            let Some(r) = action_role(&d, &mut style, id, role(&d, id)) else { continue };
            if pattern.role.is_some_and(|expected| !expected.eq_ignore_ascii_case(r)) {
                continue;
            }
            let name = names.name(&mut style, id, true);
            if rank(&name, pattern.text, &query) >= 2 && !available(p, &d, &mut style, &modals, id) {
                return Err(format!("{} is hidden, inert, or behind a dialog; run mote snap", clean(t, 120)));
            }
        }
    }
    let labels: Vec<_> = near.iter().map(|(_, hit)| describe(&d, &mut v.refs, hit)).collect();
    let mut hint = if labels.is_empty() { String::new() } else { format!("nearby: {}", labels.join(" · ")) };
    if let Some(frame) = cross_frame_hint(p, &d, &mut style, v, root, &modals) {
        if !hint.is_empty() {
            hint.push_str("; ");
        }
        hint.push_str(&frame);
    }
    if hint.is_empty() {
        hint.push_str("try mote snap");
    }
    Err(format!("No match for {}; {hint}", clean(t, 120)))
}

pub(super) fn available(p: &Page, d: &Dom, style: &mut Style, modals: &Modals, id: NodeId) -> bool {
    if !visible(d, style, id) {
        return false;
    }
    let Some(doc) = d.document_of(id) else { return false };
    if modal(modals, doc).is_some_and(|dialog| !ancestors(d, id).any(|n| n == dialog)) {
        return false;
    }
    let top = p.doc();
    if doc == top {
        return true;
    }
    let mut scopes = vec![root(d, top, modals)];
    while let Some(scope) = scopes.pop() {
        let mut walk = Walk::new(scope);
        while let Some(event) = walk.next(d) {
            let Visit::Enter(node) = event else { continue };
            if pruned(d, style, node) {
                continue;
            }
            if d.tag(node) == "iframe"
                && let Some(frame) = p.frame_doc(node)
            {
                if doc == frame {
                    return true;
                }
                scopes.push(root(d, frame, modals));
            }
            walk.descend(d, node, None);
        }
    }
    false
}

pub(super) fn exists(p: &Page, v: &View, target: &str) -> Result<bool, String> {
    let modals = p.modal_dialogs();
    let (dom, style, selectors) = p.shared();
    let d = dom.borrow();
    let mut style = style.borrow_mut();
    if is_ref(target) {
        return Ok(v.refs.get(target).is_some_and(|id| available(p, &d, &mut style, &modals, id)));
    }
    let root = root(&d, p.doc(), &modals);
    if let Some(css) = target.strip_prefix("css:") {
        let mut selectors = selectors.borrow_mut();
        let scope = if d.body(p.doc()) == Some(root) { p.doc() } else { root };
        let mut scopes = vec![scope];
        while let Some(scope) = scopes.pop() {
            let nodes = selectors
                .query_all(&d, scope, css)
                .map_err(|e| format!("Invalid CSS selector: {}", clean(&e.0, 160)))?;
            let self_matches = d.el(scope).is_some() && selectors.matches(&d, scope, css).unwrap_or(false);
            if self_matches || nodes.into_iter().any(|node| visible(&d, &mut style, node)) {
                return Ok(true);
            }
            for frame in d.descendants(scope).filter(|&id| d.tag(id) == "iframe") {
                if visible(&d, &mut style, frame)
                    && let Some(doc) = same_frame(p, frame)
                {
                    scopes.push(modal(&modals, doc).unwrap_or(doc));
                }
            }
        }
        return Ok(false);
    }
    let mut pattern = Pattern::new(target);
    let query = normalize(pattern.text, usize::MAX);
    pattern.text = &query;
    let mut best = 0;
    let mut matches = 0;
    hits(
        &d,
        &mut style,
        root,
        &|id| same_frame(p, id).map(|doc| modal(&modals, doc).unwrap_or(doc)),
        &pattern,
        |hit| {
            if hit.rank > 0 && hit.rank >= best {
                if hit.rank > best {
                    matches = 0;
                    best = hit.rank;
                }
                matches += 1;
            }
        },
    );
    Ok(matches >= pattern.ordinal.unwrap_or(1).max(1))
}

pub(super) fn contains_text(p: &Page, query: &str) -> bool {
    let needle = normalize(query, usize::MAX).to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let modals = p.modal_dialogs();
    let (dom, style, _) = p.shared();
    let d = dom.borrow();
    let mut style = style.borrow_mut();
    let mut scopes = vec![root(&d, p.doc(), &modals)];
    while let Some(scope) = scopes.pop() {
        let text = visible_text(&d, &mut style, scope, usize::MAX);
        if text.to_lowercase().contains(&needle) {
            return true;
        }
        for id in d.descendants(scope).filter(|&n| d.tag(n) == "iframe") {
            if visible(&d, &mut style, id)
                && let Some(doc) = same_frame(p, id)
            {
                scopes.push(root(&d, doc, &modals));
            }
        }
    }
    false
}

fn difference(a: &str, b: &str) -> usize {
    let a = a.trim().as_bytes();
    let b = b.trim().as_bytes();
    let prefix = a.iter().zip(b).take_while(|(x, y)| x.eq_ignore_ascii_case(y)).count();
    let shared = a.iter().filter(|ch| b.iter().any(|other| ch.eq_ignore_ascii_case(other))).count();
    a.len().abs_diff(b.len()) + (a.len() - shared) * 3 + (a.len() - prefix)
}

pub(super) fn find(p: &Page, v: &mut View, text: &str) -> String {
    if text.trim().is_empty() {
        return "No search text; use mote find <text>".into();
    }
    let modals = p.modal_dialogs();
    let (dom, style, _) = p.shared();
    let d = dom.borrow();
    let mut style = style.borrow_mut();
    let root = root(&d, p.doc(), &modals);
    let query = normalize(text, usize::MAX);
    let pattern = Pattern { role: None, text: &query, ordinal: None, text_only: false };
    let mut matches = Vec::new();
    hits(
        &d,
        &mut style,
        root,
        &|id| same_frame(p, id).map(|doc| modal(&modals, doc).unwrap_or(doc)),
        &pattern,
        |hit| {
            if hit.rank == 0 {
                return;
            }
            let i = matches.partition_point(|other: &Hit| other.rank >= hit.rank);
            if i < 10 {
                if matches.len() == 10 {
                    matches.pop();
                }
                matches.insert(i, hit);
            }
        },
    );
    if matches.is_empty() {
        let hint = cross_frame_hint(p, &d, &mut style, v, root, &modals).unwrap_or_else(|| "try mote snap".into());
        return format!("No matches; {hint}");
    }
    let mut out = String::new();
    for hit in matches {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&describe(&d, &mut v.refs, &hit));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::parsed;

    #[test]
    fn rendered_reference_literals_do_not_change_target_names() {
        let (d, mut style, doc) = parsed("<button role='invalid button' aria-label='Open e12'>Open</button>");
        let pattern = Pattern::new("button:Open e12");
        let mut matches = Vec::new();
        hits(&d, &mut style, doc, &|_| None, &pattern, |hit| {
            if hit.rank != 0 {
                matches.push(hit);
            }
        });
        assert_eq!(matches.len(), 1);
        assert_eq!(describe(&d, &mut Refs::default(), &matches[0]), r"e1 button Open \e12");
        assert_eq!(
            clean("e\u{200b}12 \u{e0041}\u{2067} e3 e4x e5_tail de6 e12를 e٦", 80),
            r"\e12 \e3 e4x e5_tail de6 \e12를 e٦"
        );
        assert_eq!(literal_output("\x1b\x07\u{009b}\r\n\t e42".into(), true), "\\x1b\\x07\\x9b\\x0d\n\t \\e42");
        assert_eq!(literal_output("\x1b\n\te42".into(), false), "\\x1b\n\te42");
    }

    #[test]
    fn formats_urls_without_changing_reference_shaped_path_segments() {
        let raw = "https://example.test/e12?next=\u{200b}\u{202e}\u{009b}\n";
        assert_eq!(format_url(raw), "https://example.test/e12?next=%E2%80%8B%E2%80%AE%C2%9B%0A");
        assert_eq!(short_url("https://example.test/e12", 40), "https://example.test/e12");
    }

    #[test]
    fn labels_exclude_the_named_control_and_use_the_value_of_other_embedded_controls() {
        let (d, mut style, doc) = parsed(
            "<label>Color <select id=color><option>Blue</option><option selected>Green</option></select></label>\
             <label for=repeat>Repeat <select><option>One</option><option selected>Two</option></select> times\
             <input id=repeat type=checkbox></label>\
             <input id=count aria-labelledby=count-label type=number value=6>\
             <span id=count-label>Count <input type=number value=9> per page</span>",
        );
        let mut names = Names::new(&d);
        for (id, expected) in [("color", "Color"), ("repeat", "Repeat Two times"), ("count", "Count 9 per page")] {
            assert_eq!(names.name(&mut style, d.by_id(doc, id).unwrap(), true), expected);
        }
    }

    #[test]
    fn a_checkbox_beats_matching_prose_and_its_label_does_not_get_a_reference() {
        let (d, mut style, doc) =
            parsed("<p>Buy milk</p><label id=label><span id=words>Buy milk</span><input id=buy type=checkbox></label>");
        let mut matching = Vec::new();
        hits(&d, &mut style, doc, &|_| None, &Pattern::new("Buy milk"), |hit| {
            if hit.rank != 0 {
                matching.push((hit.rank, hit.id));
            }
        });
        assert_eq!(matching.len(), 2);
        assert_eq!(matching.iter().max().unwrap().1, d.by_id(doc, "buy").unwrap());
        assert!(!matching.iter().any(|&(_, id)| [d.by_id(doc, "label"), d.by_id(doc, "words")].contains(&Some(id))));
    }

    #[test]
    fn memoized_disabled_state_honors_the_first_legend_and_aria_ancestry() {
        let (d, _, doc) = parsed(
            "<fieldset disabled><legend><button id=first>First</button></legend>\
            <legend><button id=second>Second</button></legend><button id=out>Outside</button></fieldset>\
            <div aria-disabled=true><a id=link href=/>Details</a></div>",
        );
        let mut cached = Disabled::default();
        for (id, expected) in [("first", false), ("second", true), ("out", true), ("link", true)] {
            let id = d.by_id(doc, id).unwrap();
            assert_eq!(cached.get(&d, id), expected);
        }
    }

    #[test]
    fn names_resolve_labels_and_infer_icons_without_exposing_passwords() {
        let (d, mut style, doc) = parsed(
            "<b id=first>Sign</b><b id=second>in</b>\
            <button id=a aria-labelledby='first missing second' aria-label=Wrong>Other</button>\
            <label for=password>Passphrase</label><input id=password type=password value=secret>\
            <button id=b><svg><title>Menu</title></svg></button>\
            <button id=c class='lucide-search'></button>\
            <button id=d><span aria-hidden=true>Wrong</span>Send</button>",
        );
        let mut names = Names::new(&d);
        for (id, expected) in
            [("a", "Sign in"), ("password", "Passphrase"), ("b", "Menu?"), ("c", "search?"), ("d", "Send")]
        {
            assert_eq!(names.name(&mut style, d.by_id(doc, id).unwrap(), true), expected);
        }
    }
}
