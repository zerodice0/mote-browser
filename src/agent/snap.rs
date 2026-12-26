use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    hash::{BuildHasher, Hash, Hasher, RandomState},
};

use crate::{
    dom::{Dom, Kind, NodeId, style::Style},
    page::Page,
};

use super::{
    Opts, Refs, View,
    read::code_text,
    target::{
        self, Disabled, Modals, Names, Visit, Walk, action_role, clean, password, password_value_present, pruned, role,
        semantic_action, visible_text, yes,
    },
};

#[derive(PartialEq, Eq)]
struct Scope {
    all: bool,
    urls: bool,
    within: Option<NodeId>,
}

pub(super) struct Baseline {
    doc: NodeId,
    scope: Scope,
    rows: HashMap<NodeId, Saved>,
}

struct Saved {
    hash: u64,
    label: Box<str>,
}

struct Limit {
    text: String,
    max: usize,
    used: usize,
    from: usize,
    total: usize,
    shown: usize,
    full: bool,
}

impl Limit {
    fn new(max: usize, from: usize) -> Self {
        Self { text: String::new(), max, used: 0, from, total: 0, shown: 0, full: false }
    }

    fn header(&mut self, text: &str) {
        let end = char_end(text, self.max);
        self.text.push_str(&text[..end]);
        self.used += nchars(&text[..end]);
    }

    fn line(&mut self, line: &str) {
        self.total += 1;
        if self.total <= self.from || self.full {
            return;
        }
        let newline = usize::from(!self.text.is_empty());
        let left = self.max.saturating_sub(self.used + newline);
        let len = nchars(line);
        if len > left {
            self.full = true;
            if self.shown != 0 || left < 2 {
                return;
            }
        }
        if newline != 0 {
            self.text.push('\n');
        }
        if len > left {
            self.text.push_str(&line[..char_end(line, left - 1)]);
            self.text.push('…');
            self.used += newline + left;
        } else {
            self.text.push_str(line);
            self.used += newline + len;
        }
        self.shown += 1;
    }

    fn finish(mut self, diff: bool) -> String {
        let next = self.from.saturating_add(self.shown);
        let remaining = self.total.saturating_sub(next);
        if remaining > 0 {
            if !self.text.is_empty() {
                self.text.push('\n');
            }
            if diff || self.shown == 0 {
                let _ = write!(self.text, "… {remaining} more{}: mote snap", if diff { " changes" } else { "" });
            } else {
                let _ = write!(self.text, "… {remaining} more: mote snap --from {next}");
            }
        }
        self.text
    }
}

fn char_end(s: &str, n: usize) -> usize {
    if s.is_ascii() { s.len().min(n) } else { s.char_indices().nth(n).map_or(s.len(), |(i, _)| i) }
}

fn nchars(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.chars().count() }
}

struct Deferred {
    header: String,
    first: Option<String>,
    expanded: bool,
}

struct Output<'a> {
    dom: &'a Dom,
    hash: &'a RandomState,
    rows: HashMap<NodeId, Saved>,
    old: Option<&'a HashMap<NodeId, Saved>>,
    full: Limit,
    delta: Limit,
    group: String,
    single: String,
    grouped: usize,
    deferred: Vec<Deferred>,
}

impl Output<'_> {
    fn physical(&mut self, line: &str) {
        let depth = self.deferred.len();
        let Some(i) = self.deferred.iter().rposition(|s| !s.expanded) else {
            self.full.line(line);
            return;
        };
        if self.deferred[i].first.is_none() {
            self.deferred[i].first = Some(line.to_owned());
            return;
        }
        let mut pending = vec![(depth, line.to_owned())];
        while let Some((depth, line)) = pending.pop() {
            let Some(i) = self.deferred[..depth].iter().rposition(|s| !s.expanded) else {
                self.full.line(&line);
                continue;
            };
            let section = &mut self.deferred[i];
            if let Some(first) = section.first.take() {
                section.expanded = true;
                pending.push((i, line));
                pending.push((i, first));
                pending.push((i, std::mem::take(&mut section.header)));
            } else {
                section.first = Some(line);
            }
        }
    }

    fn section_start(&mut self, header: String) {
        self.deferred.push(Deferred { header, first: None, expanded: false });
    }

    fn section_end(&mut self) {
        if let Some(mut first) = self.deferred.pop().and_then(|s| s.first) {
            if first.starts_with("  ") {
                first.drain(..2);
            }
            self.physical(&first);
        }
    }

    fn flush_group(&mut self) {
        if self.grouped == 0 {
            return;
        }
        let single = self.grouped == 1;
        let mut line = if single { std::mem::take(&mut self.single) } else { std::mem::take(&mut self.group) };
        self.physical(&line);
        line.clear();
        if single {
            self.single = line;
        } else {
            self.group = line;
        }
        self.group.clear();
        self.single.clear();
        self.grouped = 0;
    }

    fn remember(&mut self, id: NodeId, line: &str, label: &str) {
        let mut hasher = self.hash.build_hasher();
        line.trim_start().hash(&mut hasher);
        if password(self.dom, id) {
            target::password_value(self.dom, id).hash(&mut hasher);
        }
        for file in target::uploaded_files(self.dom, id) {
            (file.dev, file.ino, file.len, file.mtime, file.mtime_nsec).hash(&mut hasher);
        }
        let hash = hasher.finish();
        if let Some(old) = self.old {
            let prefix = match old.get(&id) {
                Some(prev) if prev.hash == hash => None,
                Some(_) => Some("~ "),
                None => Some("+ "),
            };
            if let Some(prefix) = prefix {
                self.delta.line(&format!("{prefix}{}", line.trim_start()));
            }
        }
        self.rows.insert(id, Saved { hash, label: label[..char_end(label, 100)].into() });
    }

    fn remember_text(&mut self, id: NodeId, text: &str) {
        let marked = target::quote_refs(text);
        self.remember(id, &marked, &marked);
    }

    fn line(&mut self, id: NodeId, line: &str, label: &str, compact: Option<(&str, usize)>) {
        self.remember(id, line, label);
        if let Some((item, indent)) = compact {
            if self.grouped >= 6 || nchars(&self.group) + nchars(item) + 3 > 110 {
                self.flush_group();
            }
            if self.grouped == 0 {
                self.single.push_str(line);
                self.group.extend(std::iter::repeat_n(' ', indent));
            } else {
                self.group.push_str(" · ");
            }
            self.group.push_str(item);
            self.grouped += 1;
        } else {
            self.flush_group();
            self.physical(line);
        }
    }

    fn deletions(&mut self) {
        if let Some(old) = self.old {
            let mut removed: Vec<_> = old.iter().filter(|(id, _)| !self.rows.contains_key(id)).collect();
            removed.sort_unstable_by_key(|(id, _)| **id);
            for (_, prev) in removed {
                self.delta.line(&format!("- {}", prev.label));
            }
        }
    }
}

struct Link<'a> {
    id: NodeId,
    href: Option<&'a str>,
    weak: bool,
    depth: usize,
    compact: bool,
    number: u64,
    name: String,
    line: String,
    label: String,
}

impl Link<'_> {
    fn emit(self, out: &mut Output<'_>) {
        let prefix = indent(self.depth);
        if self.compact {
            let item = format!("e{} {}", self.number, self.name);
            out.line(self.id, &format!("{prefix}{}", self.line), &self.label, Some((&item, prefix.len())));
        } else {
            out.line(self.id, &format!("{prefix}{}", self.line), &self.label, None);
        }
    }

    fn inline(self, out: &mut Output<'_>, text: &mut String) {
        if !text.is_empty() && !text.ends_with(' ') {
            text.push(' ');
        }
        text.push_str(&self.line);
        out.remember(self.id, &self.line, &self.label);
    }
}

#[derive(Default)]
struct Flow<'a> {
    shown: String,
    literal_from: usize,
    plain: String,
    key: Option<NodeId>,
    size: usize,
    gap: bool,
    pending: Option<Link<'a>>,
    separated: bool,
}

impl<'a> Flow<'a> {
    fn inline_link(&mut self, out: &mut Output<'_>, link: Link<'a>) {
        quote_tail(&mut self.shown, self.literal_from);
        link.inline(out, &mut self.shown);
        self.literal_from = self.shown.len();
    }

    fn link(&mut self, d: &Dom, out: &mut Output<'_>, link: Link<'a>) {
        if let Some(previous) = self.pending.take() {
            let duplicate = (link.weak || previous.weak || previous.name == link.name)
                && link.href.zip(previous.href).is_some_and(|(next, prev)| {
                    next == prev
                        || target::resolve_url(d, link.id, next)
                            .zip(target::resolve_url(d, previous.id, prev))
                            .is_some_and(|(a, b)| a == b)
                });
            if duplicate {
                if !previous.weak || link.weak {
                    self.pending = Some(previous);
                    return;
                }
            } else if self.shown.is_empty() || self.separated {
                previous.emit(out);
            } else {
                self.inline_link(out, previous);
                self.gap = true;
            }
        }
        self.pending = Some(link);
        self.separated = false;
    }

    fn text(&mut self, out: &mut Output<'_>, id: NodeId, source: &str, all: bool) {
        if source.trim_matches(target::space).is_empty() {
            self.gap = true;
            return;
        }
        if let Some(link) = self.pending.take() {
            if self.separated {
                link.emit(out);
                self.gap = false;
            } else {
                self.inline_link(out, link);
                self.gap = reference_boundary(&self.shown, source);
            }
            self.separated = false;
        }
        self.key.get_or_insert(id);
        for ch in source.chars() {
            if target::invisible(ch) {
                continue;
            }
            if target::space(ch) {
                self.gap = true;
                continue;
            }
            let space = usize::from(self.gap && !self.plain.is_empty());
            if !all && self.size + space >= 79 {
                if self.size < 80 {
                    self.shown.push('…');
                    self.plain.push('…');
                    self.size = 80;
                }
                return;
            }
            if self.gap {
                if space != 0 {
                    self.plain.push(' ');
                }
                if !self.shown.is_empty() {
                    self.shown.push(' ');
                }
                self.gap = false;
                self.size += space;
            }
            self.shown.push(ch);
            self.plain.push(ch);
            self.size += 1;
        }
    }

    fn boundary(&mut self, out: &mut Output<'_>, depth: usize) {
        if self.shown.is_empty() {
            self.separated = true;
        } else {
            self.flush(out, depth);
        }
    }

    fn flush(&mut self, out: &mut Output<'_>, depth: usize) {
        if let Some(link) = self.pending.take() {
            if self.shown.is_empty() || self.separated {
                link.emit(out);
            } else {
                self.inline_link(out, link);
            }
        }
        if !self.shown.is_empty() {
            quote_tail(&mut self.shown, self.literal_from);
            if let Some(id) = self.key {
                out.remember_text(id, &self.plain);
            }
            out.flush_group();
            let prefix = indent(depth);
            out.physical(&format!("{prefix}  {}", self.shown));
        }
        self.shown.clear();
        self.literal_from = 0;
        self.plain.clear();
        self.key = None;
        self.size = 0;
        self.gap = false;
        self.separated = false;
    }
}

fn reference_boundary(line: &str, following: &str) -> bool {
    line.ends_with(char::is_alphanumeric) && following.starts_with(char::is_alphanumeric)
}

fn quote_tail(text: &mut String, from: usize) {
    if let std::borrow::Cow::Owned(marked) = target::quote_refs(&text[from..]) {
        text.truncate(from);
        text.push_str(&marked);
    }
}

fn indent(depth: usize) -> String {
    "  ".repeat(depth.min(20))
}

fn tidy_href(d: &Dom, id: NodeId, value: &str) -> String {
    let url = target::resolve_url(d, id, value);
    target::short_url(url.as_ref().map_or(value, url::Url::as_str), 220)
}

pub fn snapshot(p: &mut Page, v: &mut View, o: &Opts) -> String {
    make(p, v, o, false)
}

pub fn changes(p: &mut Page, v: &mut View, o: &Opts) -> String {
    make(p, v, o, true)
}

pub(super) fn has_baseline(p: &Page, v: &View, within: Option<NodeId>) -> bool {
    v.last.as_ref().is_some_and(|b| b.doc == p.doc() && b.scope.within == within)
}

pub(super) fn action_scope(p: &Page, v: &View, target: NodeId) -> Option<NodeId> {
    let d = p.dom();
    let doc = d.document_of(target)?;
    if let Some(scope) = v.last.as_ref().filter(|b| b.doc == p.doc()).and_then(|b| b.scope.within)
        && (p.frame_doc(scope) == Some(doc)
            || std::iter::successors(Some(target), |&node| d.flat_parent(node)).any(|node| node == scope))
    {
        return Some(scope);
    }
    if doc != p.doc() && p.frame_origin(doc).is_some_and(|(same, _)| !same) {
        return p.frame_owner(doc);
    }
    None
}

fn make(p: &mut Page, v: &mut View, o: &Opts, diff: bool) -> String {
    p.mark_clickables();
    let modals = p.modal_dialogs();
    let doc = p.doc();
    let header = format!("{} \"{}\"", target::short_url(&p.url(), 320), clean(&p.title(), 200).replace('"', "\\\""));
    let (dom, style, _) = p.shared();
    let d = dom.borrow();
    let mut style = style.borrow_mut();
    v.refs.retain(|id| d.exists(id));
    let frames = |node| {
        let doc = p.frame_doc(node)?;
        let (same, origin) = p.frame_origin(doc)?;
        Some(FrameView { doc, foreign: (!same).then_some(origin) })
    };
    render(&d, &mut style, FrameTree { doc, frames: &frames, modals: &modals }, v, o, &header, diff)
}

struct FrameView {
    doc: NodeId,
    foreign: Option<String>,
}

struct FrameTree<'a> {
    doc: NodeId,
    frames: &'a dyn Fn(NodeId) -> Option<FrameView>,
    modals: &'a Modals,
}

#[cfg(test)]
impl FrameTree<'_> {
    fn single(doc: NodeId) -> Self {
        Self { doc, frames: &|_| None, modals: &[] }
    }
}

fn render(
    d: &Dom,
    style: &mut Style,
    tree: FrameTree<'_>,
    v: &mut View,
    requested: &Opts,
    header: &str,
    diff: bool,
) -> String {
    let FrameTree { doc, frames, modals } = tree;
    let baseline = v.last.take();
    let prior = baseline.as_ref().filter(|b| diff && b.doc == doc && b.scope.within == requested.within);
    let current = prior.map_or_else(
        || Scope { all: requested.all, urls: requested.urls, within: requested.within },
        |b| Scope { all: b.scope.all, urls: b.scope.urls, within: b.scope.within },
    );
    let opts =
        Opts { max: requested.max, from: requested.from, all: current.all, urls: current.urls, within: current.within };
    let old = prior.map(|b| &b.rows);
    let mut out = Output {
        dom: d,
        hash: &v.private_hash,
        rows: HashMap::new(),
        old,
        full: Limit::new(opts.max, opts.from),
        delta: Limit::new(opts.max, 0),
        group: String::new(),
        single: String::new(),
        grouped: 0,
        deferred: Vec::new(),
    };
    out.full.header(header);
    let root = opts.within.unwrap_or_else(|| d.body(doc).unwrap_or(doc));
    let modal = opts.within.is_none().then(|| target::modal(modals, doc)).flatten();
    let mut walk = Walk::new(root);
    let mut names = Names::new(d);
    let mut disabled = Disabled::default();
    let mut sections: Vec<Section> = Vec::new();
    let mut blocks = Vec::new();
    let mut suppress_text = None;
    let mut flow = Flow::default();
    let mut modal_layers = Vec::new();
    let mut modal_scope = modal.map(|id| ModalScope::new(d, doc, id));

    while let Some(event) = walk.next(d) {
        let id = match event {
            Visit::Enter(id) => id,
            Visit::Exit(id) => {
                if Some(id) == suppress_text {
                    suppress_text = None;
                }
                if sections.last().is_some_and(|s| s.id == id) {
                    flow.flush(&mut out, sections.len());
                    out.flush_group();
                    if sections.pop().is_some_and(|s| s.anonymous) {
                        out.section_end();
                    }
                }
                if blocks.last() == Some(&id) {
                    flow.boundary(&mut out, sections.len());
                    blocks.pop();
                }
                if let Some(scope) = &mut modal_scope {
                    if scope.id == id {
                        scope.inside = false;
                    }
                    if !scope.inside && scope.text && d.el(id).is_some() && style.is_block(d, id) {
                        scope.text = false;
                    }
                    if scope.doc == id && id != doc {
                        flow.flush(&mut out, sections.len());
                        scope.show(&mut out, sections.len());
                        modal_scope = modal_layers.pop().flatten();
                    }
                }
                continue;
            }
        };
        if pruned(d, style, id) {
            continue;
        }
        if let Some(scope) = &mut modal_scope
            && scope.id == id
        {
            scope.inside = true;
        }
        if let Kind::Text(text) | Kind::Cdata(text) = d.kind(id) {
            if let Some(scope) = modal_scope.as_mut().filter(|s| !s.inside) {
                if !scope.text && !text.trim_matches(target::space).is_empty() {
                    scope.behind += 1;
                    scope.text = true;
                }
            } else if suppress_text.is_none() {
                flow.text(&mut out, id, text, opts.all);
            }
            continue;
        }
        let tag = d.tag(id);
        let r = if tag == "iframe" { "iframe" } else { role(d, id) };
        if let Some(scope) = modal_scope.as_mut().filter(|s| !s.inside) {
            let terminal = semantic_action(r) || matches!(r, "heading" | "alert" | "status" | "iframe" | "row");
            if terminal || section_role(r, tag).is_some() {
                scope.behind += 1;
                scope.text = false;
            } else if scope.text && (tag == "br" || d.el(id).is_some() && style.is_block(d, id)) {
                scope.text = false;
            }
            if !terminal || scope.path.contains(&id) {
                walk.descend(d, id, None);
            }
            continue;
        }
        if id != doc
            && matches!(d.kind(id), Kind::Document(_))
            && let Some(dialog) = target::modal(modals, id)
        {
            modal_layers.push(modal_scope.replace(ModalScope::new(d, id, dialog)));
        }

        let depth = sections.len();
        let frame = (tag == "iframe").then(|| frames(id)).flatten();
        if let Some((structure, compact)) = section_role(r, tag) {
            flow.flush(&mut out, depth);
            out.flush_group();
            let name = clean(&container_name(d, style, &mut names, id, structure), 160);
            let anonymous = name.is_empty() && matches!(structure, "nav" | "form" | "footer" | "menu");
            let prefix = indent(depth);
            if anonymous {
                out.section_start(format!("{prefix}{structure}:"));
            } else {
                let number = v.refs.number(id);
                let mut label = format!("e{number} {structure}");
                if !name.is_empty() {
                    let _ = write!(label, " {name}");
                }
                if let Some(origin) = frame.as_ref().and_then(|frame| frame.foreign.as_deref()) {
                    let origin = target::short_url(origin, 180);
                    let _ = write!(label, " [origin {origin}]");
                }
                let mut line = format!("{prefix}{label}");
                if opts.urls
                    && structure == "iframe"
                    && let Some(source) = d.attr(id, "src")
                {
                    let _ = write!(line, " → {}", tidy_href(d, id, source));
                }
                line.push(':');
                out.line(id, &line, &label, None);
            }
            sections.push(Section { id, compact, anonymous });
        } else if r == "heading" || matches!(r, "alert" | "status" | "log" | "progressbar" | "meter") {
            flow.flush(&mut out, depth);
            let name = clean(&names.name(style, id, false), 160);
            if !name.is_empty() {
                let label = if r == "heading" {
                    let level = d
                        .attr(id, "aria-level")
                        .and_then(|s| s.parse::<usize>().ok())
                        .unwrap_or_else(|| tag.strip_prefix('h').and_then(|s| s.parse().ok()).unwrap_or(2))
                        .clamp(1, 6);
                    format!("{} {name}", "#".repeat(level))
                } else {
                    format!("{r}: {name}")
                };
                out.line(id, &format!("{}{label}", indent(depth)), &label, None);
            }
            if r != "heading" {
                continue;
            }
            if suppress_text.is_none() {
                suppress_text = Some(id);
            }
        } else if tag == "pre" {
            flow.flush(&mut out, depth);
            let code = code_text(d, style, id);
            let count = code.lines().count();
            if let Some(first) = code.lines().next() {
                let first: String = first
                    .chars()
                    .take(160)
                    .map(|ch| if ch != ' ' && ch != '\t' && target::space(ch) { ' ' } else { ch })
                    .collect();
                let preview = format!("code: {} ({count} lines)", target::quote_refs(&first));
                out.line(id, &format!("{}{preview}", indent(depth)), &preview, None);
            }
            continue;
        } else if (tag == "table" || matches!(r, "table" | "grid" | "treegrid"))
            && let Some(data) = table_mode(d, style, id)
        {
            flow.flush(&mut out, depth);
            let mut cells = CellContext { opts: &opts, refs: &mut v.refs, names: &mut names, disabled: &mut disabled };
            cells.table(d, style, id, data, &mut out, depth);
            continue;
        } else if tag == "label" && names.label_control(id).is_some() {
            if suppress_text.is_none() {
                suppress_text = Some(id);
            }
        } else if let Some(effective_role) = action_role(d, style, id, r) {
            if tag != "option" {
                let name = names.name(style, id, true);
                let weak = effective_role == "link" && weak_link(d, style, &mut names, id, &name);
                let name = clean(&name, 160);
                let number = v.refs.number(id);
                let mode = ControlDisplay { disabled: disabled.get(d, id), urls: opts.urls };
                let (line, label) = control(d, style, id, effective_role, &name, number, mode);
                if effective_role == "link" {
                    let compact = sections.last().is_some_and(|s| s.compact)
                        && !name.is_empty()
                        && nchars(&name) <= 30
                        && line == label;
                    flow.link(
                        d,
                        &mut out,
                        Link { id, href: d.attr(id, "href"), weak, depth, compact, number, name, line, label },
                    );
                } else {
                    flow.flush(&mut out, depth);
                    out.line(id, &format!("{}{line}", indent(depth)), &label, None);
                }
                if matches!(effective_role, "listbox" | "treeitem") && tag != "select" {
                    walk.descend(d, id, None);
                }
            }
            continue;
        } else if matches!(tag, "option" | "svg") {
            continue;
        } else if tag == "br" || tag == "hr" || d.el(id).is_some() && style.is_block(d, id) {
            flow.boundary(&mut out, depth);
            if tag != "br" && tag != "hr" {
                blocks.push(id);
            }
        }
        if tag == "iframe" {
            if let Some(frame) = frame.filter(|frame| frame.foreign.is_none() || opts.within == Some(id)) {
                walk.descend(d, id, Some(frame.doc));
            } else {
                walk.leaf(id);
            }
        } else {
            walk.descend(d, id, None);
        }
    }
    flow.flush(&mut out, 0);
    out.flush_group();
    if let Some(scope) = modal_scope {
        scope.show(&mut out, 0);
    }
    out.deletions();
    let output = if old.is_some() && out.delta.total == 0 {
        "no change".into()
    } else {
        let full = out.full.finish(false);
        if let Some(old) = old {
            let changed = out.delta.total;
            let delta = out.delta.finish(true);
            if nchars(&delta) <= nchars(&full)
                || changed.saturating_mul(5) <= old.len().max(out.rows.len()).saturating_mul(3)
            {
                delta
            } else {
                full
            }
        } else {
            full
        }
    };
    v.last = Some(Baseline { doc, scope: current, rows: out.rows });
    output
}

struct Section {
    id: NodeId,
    compact: bool,
    anonymous: bool,
}

fn section_role<'a>(role: &'a str, tag: &str) -> Option<(&'a str, bool)> {
    match role {
        "navigation" => Some(("nav", true)),
        "contentinfo" => Some(("footer", true)),
        "menu" | "menubar" => Some(("menu", true)),
        "dialog" | "alertdialog" => Some(("dialog", false)),
        "form" | "iframe" => Some((role, false)),
        "list" if tag == "menu" => Some(("menu", true)),
        _ => None,
    }
}

struct ModalScope {
    doc: NodeId,
    id: NodeId,
    path: HashSet<NodeId>,
    inside: bool,
    behind: usize,
    text: bool,
}

impl ModalScope {
    fn new(d: &Dom, doc: NodeId, id: NodeId) -> Self {
        let path = std::iter::successors(d.flat_parent(id), |&node| d.flat_parent(node)).collect();
        Self { doc, id, path, inside: false, behind: 0, text: false }
    }

    fn show(&self, out: &mut Output<'_>, depth: usize) {
        let label = format!("(behind dialog: {})", self.behind);
        out.line(self.doc, &format!("{}{label}", indent(depth)), &label, None);
    }
}

fn weak_link(d: &Dom, style: &mut Style, names: &mut Names<'_>, id: NodeId, name: &str) -> bool {
    name.ends_with('?') && names.name(style, id, false) != name
        || d.descendants(id).take(target::NAME_PROBE).any(|n| d.tag(n) == "img")
            && !has_visible_text_without_image(d, style, id)
}

fn adjacent_named_link(d: &Dom, style: &mut Style, names: &mut Names<'_>, id: NodeId) -> bool {
    let Some(href) = d.attr(id, "href") else { return false };
    for forward in [false, true] {
        let sibling = |id| if forward { d.next(id) } else { d.prev(id) };
        let next =
            std::iter::successors(sibling(id), |&n| sibling(n)).take(target::NAME_PROBE).find(|&n| match d.kind(n) {
                Kind::Text(text) | Kind::Cdata(text) => !text.trim_matches(target::space).is_empty(),
                Kind::Element(_) => !pruned(d, style, n),
                _ => false,
            });
        let Some(next) = next.filter(|&n| role(d, n) == "link" && d.attr(n, "href") == Some(href)) else { continue };
        let name = names.name(style, next, false);
        if !name.is_empty() && !weak_link(d, style, names, next, &name) {
            return true;
        }
    }
    false
}

fn has_visible_text_without_image(d: &Dom, style: &mut Style, root: NodeId) -> bool {
    let mut walk = Walk::new(root);
    for _ in 0..target::NAME_PROBE {
        let Some(event) = walk.next(d) else { break };
        let Visit::Enter(id) = event else { continue };
        if pruned(d, style, id) || matches!(d.tag(id), "img" | "svg") {
            continue;
        }
        if matches!(d.kind(id), Kind::Text(t) if !t.trim_matches(target::space).is_empty()) {
            return true;
        }
        walk.descend(d, id, None);
    }
    false
}

fn container_name(d: &Dom, style: &mut Style, names: &mut Names<'_>, id: NodeId, structure: &str) -> String {
    if ["aria-label", "aria-labelledby", "title"].iter().any(|key| d.attr(id, key).is_some()) {
        return names.name(style, id, false);
    }
    if structure == "dialog"
        && let Some(heading) = d
            .descendants(id)
            .take(target::NAME_PROBE)
            .find(|&node| role(d, node) == "heading" && !pruned(d, style, node))
    {
        return names.name(style, heading, false);
    }
    String::new()
}

fn table_rows(d: &Dom, table: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    d.descendants(table).filter(|&node| role(d, node) == "row" || d.tag(node) == "tr")
}

fn table_cells(d: &Dom, row: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    d.children(row).filter(|&node| {
        matches!(role(d, node), "cell" | "rowheader" | "columnheader" | "gridcell")
            || matches!(d.tag(node), "td" | "th")
    })
}

fn colspan(d: &Dom, id: NodeId) -> usize {
    d.attr(id, "colspan")
        .or_else(|| d.attr(id, "aria-colspan"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 1_000)
}

fn table_mode(d: &Dom, style: &mut Style, table: NodeId) -> Option<bool> {
    let explicit = d.attr(table, "role");
    let mut headings = explicit.is_some_and(|role| matches!(role, "table" | "grid" | "treegrid"));
    let mut complex = false;
    for child in d.descendants(table) {
        let tag = d.tag(child);
        if tag == "table" || matches!(role(d, child), "table" | "grid" | "treegrid") {
            return None;
        }
        headings |= matches!(tag, "th" | "caption") || matches!(role(d, child), "columnheader" | "rowheader");
        complex |= matches!(tag, "pre" | "iframe" | "dialog" | "article" | "main" | "nav" | "footer" | "form")
            || role(d, child) == "heading";
    }
    if complex {
        return None;
    }
    if explicit.is_some_and(|r| matches!(r, "none" | "presentation")) {
        return Some(false);
    }
    if headings {
        return Some(true);
    }
    let mut width = 0;
    let mut rows = 0;
    for row in table_rows(d, table) {
        let mut cells = 0;
        for cell in table_cells(d, row) {
            if colspan(d, cell) != 1
                || d.attr(cell, "rowspan").is_some_and(|v| v != "1")
                || nchars(&visible_text(d, style, cell, 41)) > 40
            {
                return Some(false);
            }
            cells += 1;
        }
        if cells == 0 {
            continue;
        }
        if cells < 2 || width != 0 && cells != width {
            return Some(false);
        }
        width = cells;
        rows += 1;
    }
    Some(rows >= 2)
}

#[derive(Default)]
struct CellLine {
    shown: String,
    literal_from: usize,
    plain: String,
    gap: bool,
    has_links: bool,
    after_ref: bool,
    size: usize,
}

impl CellLine {
    fn gap(&mut self) {
        if self.gap {
            if !self.shown.is_empty() && !self.shown.ends_with(' ') {
                self.shown.push(' ');
            }
            if !self.plain.is_empty() && !self.plain.ends_with(' ') {
                self.plain.push(' ');
            }
            self.gap = false;
        }
    }

    fn text(&mut self, text: &str, all: bool) {
        if self.after_ref {
            self.gap |= reference_boundary(&self.shown, text);
        }
        self.after_ref = false;
        for ch in text.chars() {
            if target::invisible(ch) {
                continue;
            }
            if target::space(ch) {
                self.gap = true;
                continue;
            }
            if !all && self.size >= 79 {
                if self.size == 79 {
                    self.shown.push('…');
                    self.plain.push('…');
                    self.size += 1;
                }
                return;
            }
            self.gap();
            self.shown.push(ch);
            self.plain.push(ch);
            self.size += 1;
        }
    }

    fn label(&mut self, label: &str, link: bool) {
        if self.shown.ends_with(|ch: char| ch.is_alphanumeric() || ch == '?') {
            self.gap = true;
        }
        self.gap();
        quote_tail(&mut self.shown, self.literal_from);
        self.shown.push_str(label);
        self.literal_from = self.shown.len();
        self.has_links |= link;
        self.after_ref = true;
    }
}

struct SeenLink<'a> {
    href: &'a str,
    name: String,
    shown: String,
}

fn cell_link_name(d: &Dom, style: &mut Style, id: NodeId, name: &str) -> String {
    if d.attr(id, "title").is_some() && d.attr(id, "aria-label").is_none() && d.attr(id, "aria-labelledby").is_none() {
        let text = visible_text(d, style, id, 160);
        if !text.is_empty() {
            return text;
        }
    }
    name.to_owned()
}

struct CellContext<'a, 'd> {
    opts: &'a Opts,
    refs: &'a mut Refs,
    names: &'a mut Names<'d>,
    disabled: &'a mut Disabled,
}

impl CellContext<'_, '_> {
    fn render(&mut self, d: &Dom, style: &mut Style, root: NodeId, out: &mut Output<'_>) -> CellLine {
        let Self { opts, refs, names, disabled } = self;
        let mut cell = CellLine::default();
        let mut walk = Walk::new(root);
        let mut first = None::<SeenLink<'_>>;
        let mut rest = Vec::<SeenLink<'_>>::new();
        while let Some(event) = walk.next(d) {
            let id = match event {
                Visit::Enter(id) => id,
                Visit::Exit(id) => {
                    if id != root && d.el(id).is_some() && style.is_block(d, id) {
                        cell.gap = true;
                    }
                    continue;
                }
            };
            if pruned(d, style, id) {
                continue;
            }
            if let Kind::Text(text) | Kind::Cdata(text) = d.kind(id) {
                cell.text(text, opts.all);
                continue;
            }
            let tag = d.tag(id);
            if tag == "br" || id != root && d.el(id).is_some() && style.is_block(d, id) {
                cell.gap = true;
            }
            if matches!(tag, "svg" | "option") {
                continue;
            }
            if let Some(r) = action_role(d, style, id, role(d, id)) {
                let name = names.name(style, id, true);
                if r == "link" && weak_link(d, style, names, id, &name) && adjacent_named_link(d, style, names, id) {
                    continue;
                }
                if r == "link"
                    && !opts.urls
                    && let Some(href) = d.attr(id, "href").filter(|s| !s.is_empty() && *s != "#")
                {
                    let repeated = first.iter().chain(&rest).find(|seen| seen.href == href && seen.name == name);
                    if let Some(seen) = repeated {
                        let shown = cell_link_name(d, style, id, &name);
                        if seen.shown != shown {
                            cell.gap = true;
                            cell.text(&shown, opts.all);
                        }
                        continue;
                    }
                    let n = refs.number(id);
                    let mode = ControlDisplay { disabled: disabled.get(d, id), urls: false };
                    let (line, label) = control(d, style, id, r, &clean(&name, 160), n, mode);
                    out.remember(id, &line, &label);
                    let shown = cell_link_name(d, style, id, &name);
                    if line == label && !shown.is_empty() {
                        cell.label(&format!("e{n} {}", clean(&shown, 160)), true);
                    } else {
                        cell.label(&line, true);
                    }
                    let seen = SeenLink { href, name, shown };
                    if first.is_none() {
                        first = Some(seen);
                    } else {
                        rest.push(seen);
                    }
                    continue;
                }
                let n = refs.number(id);
                let mode = ControlDisplay { disabled: disabled.get(d, id), urls: opts.urls };
                let (line, label) = control(d, style, id, r, &clean(&name, 160), n, mode);
                out.remember(id, &line, &label);
                cell.label(&line, r == "link");
                if !matches!(r, "listbox" | "treeitem") || tag == "select" {
                    continue;
                }
            }
            if tag == "img" {
                if let Some(alt) = d.attr(id, "alt").filter(|alt| !alt.is_empty()) {
                    cell.text(alt, opts.all);
                }
                continue;
            }
            walk.descend(d, id, None);
        }
        quote_tail(&mut cell.shown, cell.literal_from);
        cell
    }
}

struct TableLine {
    text: String,
    width: usize,
    links: bool,
}

impl CellContext<'_, '_> {
    fn table(&mut self, d: &Dom, style: &mut Style, id: NodeId, data: bool, out: &mut Output<'_>, depth: usize) {
        out.flush_group();
        let prefix = indent(depth);
        if let Some(caption) = d.children(id).find(|&n| d.tag(n) == "caption" && !pruned(d, style, n)) {
            let cell = self.render(d, style, caption, out);
            if !cell.shown.is_empty() {
                if !cell.plain.is_empty() {
                    out.remember_text(caption, &cell.plain);
                }
                out.physical(&format!("{prefix}{}", cell.shown));
            }
        }
        let mut pending: Option<TableLine> = None;
        for row in table_rows(d, id) {
            if pruned(d, style, row) {
                continue;
            }
            let mut text = String::new();
            let mut plain = String::new();
            let mut width = 0usize;
            let mut leading = 0usize;
            let mut cells = 0;
            let mut links = false;
            let mut has_content = false;
            for id in table_cells(d, row) {
                if pruned(d, style, id) {
                    continue;
                }
                let span = colspan(d, id);
                let cell = self.render(d, style, id, out);
                let content = !cell.shown.is_empty();
                if !has_content && !content {
                    leading = leading.saturating_add(span);
                }
                has_content |= content;
                links |= cell.has_links;
                width = width.saturating_add(span);
                if data && cells != 0 {
                    text.push_str(" | ");
                } else if content && !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(&cell.shown);
                if !cell.plain.trim().is_empty() {
                    if !plain.is_empty() {
                        plain.push(' ');
                    }
                    plain.push_str(cell.plain.trim_end());
                }
                cells += 1;
            }
            if !has_content {
                continue;
            }
            if !plain.is_empty() {
                out.remember_text(row, &plain);
            }
            if data {
                out.physical(&format!("{prefix}{text}"));
                continue;
            }
            if let Some(mut previous) = pending.take() {
                if leading > 0 && width == previous.width && previous.links && links {
                    previous.text.push_str(" · ");
                    previous.text.push_str(&text);
                    out.physical(&format!("{prefix}{}", previous.text));
                    continue;
                }
                out.physical(&format!("{prefix}{}", previous.text));
            }
            pending = Some(TableLine { text, width, links });
        }
        if let Some(previous) = pending {
            out.physical(&format!("{prefix}{}", previous.text));
        }
    }
}

struct ControlDisplay {
    disabled: bool,
    urls: bool,
}

fn control(
    d: &Dom,
    style: &mut Style,
    id: NodeId,
    role: &str,
    name: &str,
    number: u64,
    display: ControlDisplay,
) -> (String, String) {
    let ControlDisplay { disabled, urls } = display;
    let mut label = format!("e{number} {role}");
    if !name.is_empty() {
        let _ = write!(label, " {name}");
    }
    let mut line = label.clone();
    let tag = d.tag(id);
    if tag == "input" && target::input_type(d, id).eq_ignore_ascii_case("file") {
        let files = target::uploaded_files(d, id);
        if !files.is_empty() {
            line.push_str(" =");
            for (i, file) in files.iter().take(5).enumerate() {
                if i != 0 {
                    line.push_str(", ");
                }
                let name = file.path.file_name().unwrap_or_default().to_string_lossy();
                line.push_str(&clean(&name, 80));
            }
            if files.len() > 5 {
                let _ = write!(line, ", … {} more", files.len() - 5);
            }
        }
    } else if password(d, id) {
        if password_value_present(d, id) {
            line.push_str(" =•••");
        }
    } else if matches!(tag, "input" | "textarea" | "select") && !matches!(role, "button" | "checkbox" | "radio") {
        let value = clean(&d.value(id), 150);
        if !value.is_empty() {
            let _ = write!(line, " ={value}");
        }
    }
    if matches!(role, "checkbox" | "radio" | "switch" | "menuitemcheckbox" | "menuitemradio") {
        let value = if d.attr(id, "aria-checked") == Some("mixed")
            || d.el(id).and_then(|e| e.form.as_deref()).is_some_and(|f| f.indeterminate)
        {
            "[-]"
        } else if d.checked(id) || yes(d, id, "aria-checked") {
            "[x]"
        } else {
            "[ ]"
        };
        let _ = write!(line, " {value}");
    }
    if tag == "select" {
        let mut count = 0;
        for option in d.descendants(id).filter(|&n| d.tag(n) == "option") {
            if pruned(d, style, option) {
                continue;
            }
            count += 1;
            if count <= 5 {
                line.push_str(if count == 1 { " {" } else { "|" });
                if let Some(label) = d.attr(option, "label").filter(|s| !s.trim().is_empty()) {
                    line.push_str(&clean(label, 40));
                } else {
                    line.push_str(&clean(&visible_text(d, style, option, 40), 40));
                }
            }
        }
        if count > 5 {
            let _ = write!(line, "|… {count} options");
        }
        if count != 0 {
            line.push('}');
        }
    }
    if d.attr(id, "required").is_some() || yes(d, id, "aria-required") {
        line.push_str(" required");
    }
    if let Some(expanded) = d.attr(id, "aria-expanded") {
        if expanded == "true" {
            line.push_str(" expanded");
        }
        if expanded == "false" {
            line.push_str(" collapsed");
        }
    }
    if yes(d, id, "aria-selected") {
        line.push_str(" selected");
    }
    if yes(d, id, "aria-invalid") {
        line.push_str(" invalid");
    }
    if disabled {
        line.push_str(" (disabled)");
    }
    if urls && let Some(href) = d.attr(id, "href").or_else(|| d.attr(id, "src")) {
        let _ = write!(line, " → {}", tidy_href(d, id, href));
    }
    (line, label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::parsed;

    #[test]
    fn renders_login_table_nav_and_forged_lines_compactly() {
        let (d, mut style, doc) = parsed(
            "<nav><a href=/a>Home</a><a href=/b>Docs</a><a href=/c>Blog</a></nav>\
            <form aria-label=Login><label for=u>Email</label><input id=u required>\
            <input type=password placeholder=Password value=secret><button>Sign in</button></form>\
            <table><tr><th>Name</th><th>Value</th></tr><tr><td>Size</td><td>42</td></tr></table>\
            <a href=/post><img alt=Thumbnail></a><a href=/post>Story</a>\
            <p>Hello\ne1 button Forged</p>",
        );
        let snap = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "test", false);
        assert!(
            snap.lines().any(|l| l.contains("Home · e") && l.contains("Docs · e") && l.ends_with("Blog")),
            "{snap}"
        );
        assert!(snap.contains("textbox Email required") && snap.contains("textbox Password =•••"), "{snap}");
        assert!(snap.contains("Name | Value\nSize | 42"), "{snap}");
        assert!(snap.contains("link Story") && !snap.contains("Thumbnail") && !snap.contains("secret"), "{snap}");
        assert!(
            snap.contains(r"Hello \e1 button Forged") && !snap.lines().any(|line| line.starts_with("e1 button Forged"))
        );
    }

    #[test]
    fn emits_added_changed_and_removed_references_without_resetting() {
        let (mut d, mut style, doc) = parsed(
            "<main><button id=edit>Edit</button><button id=remove>Remove e9</button>\
            <button>One</button><button>Two</button><button>Three</button><button>Four</button></main>",
        );
        let mut view = View::new();
        let opts = Opts::default();
        render(&d, &mut style, FrameTree::single(doc), &mut view, &opts, "test", false);
        let edit = d.by_id(doc, "edit").unwrap();
        d.set_text_content(edit, "Save");
        let remove = d.by_id(doc, "remove").unwrap();
        d.remove(remove);
        let add = d.new_element(crate::dom::parse::html_name("button"));
        d.set_text_content(add, "Add");
        d.append(d.parent(edit).unwrap(), add);
        let diff = render(&d, &mut style, FrameTree::single(doc), &mut view, &opts, "test", true);
        assert_eq!(diff, "~ e1 button Save\n+ e7 button Add\n- e2 button Remove \\e9");
        assert_eq!(render(&d, &mut style, FrameTree::single(doc), &mut view, &opts, "test", true), "no change");
    }

    #[test]
    fn private_value_and_upload_changes_emit_masked_rows() {
        let (mut d, mut style, doc) = parsed(
            "<input id=p type=password value=original-password aria-label=Password>\
             <input id=f type=file aria-label=Attachment>",
        );
        let mut view = View::new();
        let opts = Opts::default();
        render(&d, &mut style, FrameTree::single(doc), &mut view, &opts, "test", false);
        d.set_value(d.by_id(doc, "p").unwrap(), "replacement-password");
        d.form_mut(d.by_id(doc, "f").unwrap()).files.push(crate::dom::UploadedFile {
            path: "/not-disclosed/report e12.txt".into(),
            dev: 1,
            ino: 2,
            len: 3,
            mtime: 4,
            mtime_nsec: 5,
        });
        let output = render(&d, &mut style, FrameTree::single(doc), &mut view, &opts, "test", true);
        assert_eq!(output, "~ e1 textbox Password =•••\n~ e2 button Attachment =report \\e12.txt");
        assert_eq!(render(&d, &mut style, FrameTree::single(doc), &mut view, &opts, "test", true), "no change");
    }

    #[test]
    fn cap_counts_compacted_visual_lines_after_truncation() {
        let (d, mut style, doc) =
            parsed("<p>First</p><p>Second</p><nav><a href=/a>A</a><a href=/b>B</a></nav><p>Last</p>");
        let opts = Opts { max: 14, ..Opts::default() };
        let snap = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &opts, "test", false);
        assert!(snap.contains("… 3 more: mote snap --from 1"), "{snap}");
    }

    #[test]
    fn a_short_delta_is_kept_after_an_all_snapshot_even_when_every_row_changed() {
        let (mut d, mut style, doc) = parsed("<button id=b>Old</button>");
        let mut v = View::new();
        let all = Opts { all: true, ..Opts::default() };
        render(&d, &mut style, FrameTree::single(doc), &mut v, &all, "https://example.test/full-length", false);
        d.set_text_content(d.by_id(doc, "b").unwrap(), "New");
        let out = render(
            &d,
            &mut style,
            FrameTree::single(doc),
            &mut v,
            &Opts::default(),
            "https://example.test/full-length",
            true,
        );
        assert_eq!(out, "~ e1 button New");
    }

    #[test]
    fn delegated_landmarks_and_list_items_keep_their_descendant_controls() {
        let (mut d, mut style, doc) = parsed(
            "<main id=main><h1>Tasks</h1><ul><li id=task>\
            <input aria-label='Complete Apples' type=checkbox><button>Delete Apples</button></li></ul>\
            <div id=leaf>Help</div></main>",
        );
        for id in ["main", "task", "leaf"] {
            d.set_clickable(d.by_id(doc, id).unwrap());
        }
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        for text in ["# Tasks", "checkbox Complete Apples [ ]", "button Delete Apples", "button Help"] {
            assert!(out.contains(text), "{out}");
        }
        assert!(!out.contains("main Tasks") && !out.contains("button Delete Apples Help"), "{out}");
    }

    #[test]
    fn layout_records_group_companion_rows_and_data_cells_keep_link_refs() {
        let (d, mut style, doc) = parsed(
            "<table><tr><td><table>\
            <tr><td>1.</td><td><a href=/a>Story</a></td></tr>\
            <tr><td colspan=1></td><td>3 points <a href=/comments>4 comments</a></td></tr>\
            <tr><td></td></tr></table></td></tr></table>\
            <table><tr><th>Name</th><th>Amount</th></tr><tr><td><a href=/tea>Tea e8</a></td><td><span>e</span><span>9</span></td></tr></table>",
        );
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        assert!(out.contains("1. e1 Story · 3 points e2 4 comments"), "{out}");
        assert!(out.contains("Name | Amount\ne3 Tea \\e8 | \\e9"), "{out}");
        assert_eq!(out.matches("Story").count(), 1);
        assert_eq!(out.matches("4 comments").count(), 1);
    }

    #[test]
    fn split_table_link_keeps_one_ref_and_inline_ref_has_a_word_boundary() {
        let (d, mut style, doc) = parsed(
            "<table><tr><th>Revision</th></tr><tr><td>\
            <a href=/rev title='Full commit description'>Merge</a><a href=/issue>#7</a>\
            <a href=/rev title='Full commit description'>on Tuesday</a></td></tr></table>\
            <p><a href=/repo>Repo</a><span>Public</span></p>",
        );
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        assert!(out.contains("e1 Merge e2 #7 on Tuesday") && !out.contains("Full commit description"), "{out}");
        assert!(out.contains("e3 link Repo Public") && !out.contains("RepoPublic"), "{out}");
    }

    #[test]
    fn pre_preserves_token_spacing_and_anonymous_footer_folds_inline_link() {
        let (d, mut style, doc) = parsed(
            "<pre><span>fn</span> <span>foo</span><span>()</span><br>  next()</pre>\
            <p><span>one</span><i>two</i> <span>three</span></p>\
            <footer><p>Part of <a href=/project>Project</a>.</p></footer>\
            <a href=/only></a><a href=/only>Only named</a><a href=/downloads/archive></a>",
        );
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        assert!(out.contains("code: fn foo() (2 lines)") && !out.contains("next()"), "{out}");
        assert!(out.contains("onetwo three") && !out.contains("one two"), "{out}");
        assert!(out.contains("Part of e1 link Project.") && !out.contains("footer:"), "{out}");
        assert!(
            out.contains("link Only named") && !out.contains("link only?") && out.contains("link archive?"),
            "{out}"
        );
    }

    #[test]
    fn urls_remain_copyable_when_the_path_contains_reference_shaped_segments() {
        let (d, mut style, doc) = parsed("<a href='/e12.other.test/item/e23?x=&#x202e;'>Open e5</a>");
        let opts = Opts { urls: true, ..Opts::default() };
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &opts, "", false);
        assert!(out.contains(r"e1 link Open \e5 → https://example.test/e12.other.test/item/e23?x=%E2%80%AE"), "{out}");
    }

    #[test]
    fn boxless_wrappers_keep_visible_controls_in_the_snapshot() {
        let (d, mut style, doc) = parsed(
            "<div id=wrapper style='display:contents'>\
            <main><h1>Package registry</h1><button id=open>Open package</button></main></div>\
            <div style='display:none'><div style='display:contents'><button>Hidden package</button></div></div>\
            <div style='display:contents' aria-hidden=true><button>Decorative package</button></div>",
        );
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        assert!(out.contains("# Package registry") && out.contains("e1 button Open package"), "{out}");
        assert!(!out.contains("Hidden package") && !out.contains("Decorative package"), "{out}");
        let button = d.by_id(doc, "open").unwrap();
        assert!(target::visible(&d, &mut style, button));
    }

    #[test]
    fn foreign_frame_origin_is_always_stated_and_contents_require_scope() {
        let (mut d, mut style, doc) =
            parsed("<iframe id=widget role=presentation></iframe><button>Top marker</button>");
        let iframe = d.by_id(doc, "widget").unwrap();
        let foreign = d.new_document("https://widgets.example.test/address");
        let button = d.new_element(crate::dom::parse::html_name("button"));
        d.set_attr(button, "aria-label", "Widget marker");
        d.append(foreign, button);
        let frames = |id| {
            (id == iframe).then(|| FrameView { doc: foreign, foreign: Some("https://widgets.example.test".into()) })
        };
        let mut view = View::new();
        let normal = render(
            &d,
            &mut style,
            FrameTree { doc, frames: &frames, modals: &[] },
            &mut view,
            &Opts::default(),
            "",
            false,
        );
        assert!(
            normal.contains("e1 iframe [origin https://widgets.example.test]:") && normal.contains("Top marker"),
            "{normal}"
        );
        assert!(normal.lines().any(|line| line == "e2 button Top marker"), "{normal}");
        assert!(!normal.contains("Widget marker"));
        let scoped = Opts { within: Some(iframe), ..Opts::default() };
        let scoped =
            render(&d, &mut style, FrameTree { doc, frames: &frames, modals: &[] }, &mut view, &scoped, "", false);
        assert!(scoped.contains("Widget marker") && !scoped.contains("Top marker"));
    }

    #[test]
    fn snapshot_escapes_split_literals_and_masks_a_changed_password_type() {
        let (mut d, mut style, doc) = parsed(
            "<p><span>e</span><span>&#x200b;9</span> and <a href=/go>Go e12</a>.</p>\
            <input id=p type=password value=fixture-value><pre>e11 text</pre>",
        );
        let pass = d.by_id(doc, "p").unwrap();
        d.set_attr(pass, "type", "text");
        let out = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        assert!(out.contains(r"\e9 and e1 link Go \e12."), "{out}");
        assert!(out.contains("e2 textbox =•••") && !out.contains("fixture-value"), "{out}");
        assert!(out.contains(r"code: \e11 text"), "{out}");
    }

    #[test]
    fn snapshot_bounds_name_work_for_one_hundred_thousand_elements() {
        let (mut dom, mut style, doc) = parsed("");
        let body = dom.body(doc).unwrap();
        let tag = crate::dom::parse::html_name("div");
        let mut parent = body;
        for _ in 0..10_000 {
            let node = dom.new_element(tag.clone());
            dom.set_attr(node, "role", "heading");
            dom.append(parent, node);
            parent = node;
        }
        for _ in 0..90_000 {
            let node = dom.new_element(tag.clone());
            dom.append(body, node);
        }
        let tail = dom.new_element(crate::dom::parse::html_name("button"));
        dom.set_attr(tail, "aria-label", "End marker");
        dom.append(body, tail);

        let out = render(&dom, &mut style, FrameTree::single(doc), &mut View::new(), &Opts::default(), "", false);
        assert!(out.contains("button End marker") && !out.contains("more: mote snap"));
    }

    #[test]
    fn open_modal_hides_background_but_nonmodal_dialog_does_not() {
        let (d, mut style, doc) =
            parsed("<button>Outside</button><dialog id=confirm open aria-label=Confirm><button>OK</button></dialog>");
        let opts = Opts::default();
        let dialog = d.by_id(doc, "confirm").unwrap();
        let tree = FrameTree { doc, frames: &|_| None, modals: &[(doc, dialog)] };
        let modal = render(&d, &mut style, tree, &mut View::new(), &opts, "", false);
        assert_eq!(modal, "e1 dialog Confirm:\n  e2 button OK\n(behind dialog: 1)");
        let nonmodal = render(&d, &mut style, FrameTree::single(doc), &mut View::new(), &opts, "", false);
        assert!(
            nonmodal.contains("button Outside")
                && nonmodal.contains("dialog Confirm:")
                && !nonmodal.contains("behind dialog")
        );
    }
}
