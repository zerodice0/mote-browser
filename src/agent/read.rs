use std::{fmt::Write, ops::Range};

use crate::{
    dom::{Dom, Kind, NodeId, style::Style},
    page::Page,
};

use super::{
    View,
    target::{
        Frames, Visit, Walk, format_url, invisible, pruned, quote_markdown_refs, quote_refs, resolve_url, role, space,
        visible, visible_text,
    },
};

pub struct ReadOpts {
    pub max: usize,
    pub from: usize,
    pub find: Option<String>,
    pub within: Option<NodeId>,
    pub links: bool,
}

impl Default for ReadOpts {
    fn default() -> Self {
        Self { max: 8_000, from: 0, find: None, within: None, links: false }
    }
}

pub fn read(p: &mut Page, _v: &mut View, o: &ReadOpts) -> String {
    let (dom, style, _) = p.shared();
    let frames = |id| {
        if o.within == Some(id) { p.frame_doc(id) } else { super::target::same_frame(p, id) }
    };
    markdown(&dom.borrow(), &mut style.borrow_mut(), p.doc(), &frames, o)
}

#[derive(Default)]
struct Block {
    text: String,
    spans: Vec<(Range<usize>, Span)>,
}

#[derive(Clone, Copy)]
enum Span {
    Url,
    Code,
}

impl Block {
    fn span(&mut self, value: &str, kind: Span) {
        if value.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(value);
        self.spans.push((start..self.text.len(), kind));
    }

    fn clear(&mut self) {
        self.text.clear();
        self.spans.clear();
    }
}

struct PageText<'a> {
    opts: &'a ReadOpts,
    out: String,
    total: usize,
    shown: usize,
    previous: Option<Block>,
    previous_shown: bool,
    previous_match: bool,
    needle: Option<String>,
}

impl<'a> PageText<'a> {
    fn new(opts: &'a ReadOpts) -> Self {
        Self {
            opts,
            out: String::new(),
            total: 0,
            shown: 0,
            previous: None,
            previous_shown: false,
            previous_match: false,
            needle: opts.find.as_ref().map(|s| s.to_lowercase()).filter(|s| !s.is_empty()),
        }
    }

    fn block(&mut self, block: &mut Block) {
        let text = block.text.trim_end();
        if text.trim().is_empty() {
            block.clear();
            return;
        }
        if let Some(needle) = &self.needle {
            let matches = text.to_lowercase().contains(needle);
            if matches
                && !self.previous_shown
                && let Some(previous) = self.previous.take()
            {
                self.emit(&previous);
            }
            let shown = matches || self.previous_match;
            if shown {
                self.emit(block);
                block.clear();
                self.previous = None;
            } else {
                self.previous = Some(std::mem::take(block));
            }
            self.previous_match = matches;
            self.previous_shown = shown;
        } else {
            self.emit(block);
            block.clear();
        }
    }

    fn emit(&mut self, block: &Block) {
        if self.total != 0 {
            self.append("\n\n");
        }
        let text = block.text.trim_end();
        let mut from = 0;
        for (range, kind) in &block.spans {
            let start = range.start.min(text.len());
            let end = range.end.min(text.len());
            self.append(&quote_markdown_refs(&text[from..start]));
            let span = &text[start..end];
            match kind {
                Span::Code => self.append(&quote_refs(span)),
                Span::Url => self.append(span),
            }
            from = end;
        }
        self.append(&quote_markdown_refs(&text[from..]));
    }

    fn append(&mut self, text: &str) {
        let chars = if text.is_ascii() { text.len() } else { text.chars().count() };
        let from = self.opts.from.saturating_sub(self.total).min(chars);
        let len = (chars - from).min(self.opts.max.saturating_sub(self.shown));
        self.total = self.total.saturating_add(chars);
        if len == 0 {
            return;
        }
        let (start, end) = if text.is_ascii() {
            (from, from + len)
        } else {
            let mut chars = text.char_indices();
            let start = chars.nth(from).map_or(text.len(), |(i, _)| i);
            let end = chars.nth(len - 1).map_or(text.len(), |(i, _)| i);
            (start, end)
        };
        self.out.push_str(&text[start..end]);
        self.shown += len;
    }

    fn finish(mut self) -> String {
        let next = self.opts.from.saturating_add(self.shown);
        let remaining = self.total.saturating_sub(next);
        if remaining != 0 {
            if !self.out.is_empty() {
                self.out.push_str("\n\n");
            }
            let _ = write!(self.out, "… {remaining} more chars: mote read --from {next}");
        } else if self.total == 0 && self.needle.is_some() {
            self.out.push_str("No matching paragraphs; try mote read without --find");
        }
        self.out
    }
}

fn choose_root(d: &Dom, style: &mut Style, doc: NodeId) -> NodeId {
    let fallback = d.body(doc).unwrap_or(doc);
    let mut article = None;
    let mut walk = Walk::new(fallback);
    while let Some(visit) = walk.next(d) {
        let Visit::Enter(id) = visit else { continue };
        if pruned(d, style, id) || skipped(d, id) {
            continue;
        }
        match role(d, id) {
            "main" => return id,
            "article" if article.is_none() => article = Some(id),
            _ => (),
        }
        walk.descend(d, id, None);
    }
    article.unwrap_or(fallback)
}

fn skipped(d: &Dom, id: NodeId) -> bool {
    matches!(d.tag(id), "nav" | "footer" | "script" | "style" | "template" | "svg" | "form")
        || matches!(role(d, id), "navigation" | "contentinfo" | "menubar")
}

fn markdown(d: &Dom, style: &mut Style, doc: NodeId, frames: &Frames<'_>, opts: &ReadOpts) -> String {
    let root = opts.within.unwrap_or_else(|| choose_root(d, style, doc));
    if !visible(d, style, root) {
        return String::new();
    }
    let mut walker = Walk::new(root);
    let mut text = PageText::new(opts);
    let mut paragraph = Block::default();
    let mut boundaries = Vec::new();
    let mut lists: Vec<(NodeId, Option<i64>)> = Vec::new();
    let mut items = Vec::new();
    let mut quotes = 0usize;
    let mut trailing_space = false;
    while let Some(event) = walker.next(d) {
        let id = match event {
            Visit::Enter(id) => id,
            Visit::Exit(id) => {
                if items.last() == Some(&id) {
                    items.pop();
                    end_line(&mut paragraph.text);
                }
                if let Some(&(list, _)) = lists.last()
                    && id == list
                {
                    lists.pop();
                    if lists.is_empty() {
                        text.block(&mut paragraph);
                    }
                }
                if boundaries.last() == Some(&id) {
                    boundaries.pop();
                    end_block(&mut text, &mut paragraph, !items.is_empty());
                    trailing_space = false;
                }
                if d.tag(id) == "blockquote" {
                    quotes = quotes.saturating_sub(1);
                    end_block(&mut text, &mut paragraph, !items.is_empty());
                    trailing_space = false;
                }
                continue;
            }
        };
        if pruned(d, style, id) || id != root && skipped(d, id) {
            continue;
        }
        match d.kind(id) {
            Kind::Text(s) | Kind::Cdata(s) => {
                if !s.trim_matches(|c| space(c) || invisible(c)).is_empty() {
                    start_line(&mut paragraph.text, quotes);
                    inline(&mut paragraph.text, s, &mut trailing_space);
                } else if !paragraph.text.is_empty() && s.contains(space) {
                    trailing_space = true;
                }
                continue;
            }
            Kind::Document(_) | Kind::Fragment { .. } | Kind::Element(_) => (),
            _ => continue,
        }
        let tag = d.tag(id);
        if role(d, id) == "heading" {
            end_block(&mut text, &mut paragraph, !items.is_empty());
            let body = visible_text(d, style, id, usize::MAX);
            if !body.is_empty() {
                let level = d
                    .attr(id, "aria-level")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or_else(|| tag.strip_prefix('h').and_then(|n| n.parse().ok()).unwrap_or(2))
                    .clamp(1, 6);
                start_line(&mut paragraph.text, quotes);
                paragraph.text.extend(std::iter::repeat_n('#', level));
                paragraph.text.push(' ');
                inline(&mut paragraph.text, &body, &mut false);
                end_block(&mut text, &mut paragraph, !items.is_empty());
            }
            continue;
        }
        match tag {
            "pre" => {
                end_block(&mut text, &mut paragraph, !items.is_empty());
                let code = code_text(d, style, id);
                let fence = "`".repeat(fence_size(&code).max(3));
                let start = paragraph.text.len();
                start_line(&mut paragraph.text, quotes);
                paragraph.text.push_str(&fence);
                paragraph.text.push('\n');
                for line in code.split('\n') {
                    start_line(&mut paragraph.text, quotes);
                    let line = if line.contains(|c| space(c) && c != '\t' && c != ' ') {
                        std::borrow::Cow::Owned(
                            line.chars().map(|c| if space(c) && c != '\t' { ' ' } else { c }).collect::<String>(),
                        )
                    } else {
                        std::borrow::Cow::Borrowed(line)
                    };
                    paragraph.text.push_str(&line);
                    paragraph.text.push('\n');
                }
                start_line(&mut paragraph.text, quotes);
                paragraph.text.push_str(&fence);
                paragraph.spans.push((start..paragraph.text.len(), Span::Code));
                end_block(&mut text, &mut paragraph, !items.is_empty());
                continue;
            }
            "code" => {
                let code = visible_text(d, style, id, usize::MAX);
                if !code.is_empty() {
                    start_line(&mut paragraph.text, quotes);
                    emit_space(&mut paragraph.text, &mut trailing_space);
                    let delim = "`".repeat(fence_size(&code));
                    paragraph.text.push_str(&delim);
                    let padding = code.starts_with('`') || code.ends_with('`');
                    if padding {
                        paragraph.text.push(' ');
                    }
                    paragraph.span(&code, Span::Code);
                    if padding {
                        paragraph.text.push(' ');
                    }
                    paragraph.text.push_str(&delim);
                }
                continue;
            }
            "a" => {
                let name = visible_text(d, style, id, usize::MAX);
                if !name.is_empty() {
                    start_line(&mut paragraph.text, quotes);
                    emit_space(&mut paragraph.text, &mut trailing_space);
                    if opts.links
                        && let Some(href) = d.attr(id, "href").filter(|s| !s.trim().is_empty())
                    {
                        markdown_link(d, id, href, &name, &mut paragraph);
                        continue;
                    }
                    inline(&mut paragraph.text, &name, &mut trailing_space);
                }
                continue;
            }
            "img" => {
                if let Some(alt) =
                    d.attr(id, "alt").filter(|s| !s.trim_matches(|c| space(c) || invisible(c)).is_empty())
                {
                    start_line(&mut paragraph.text, quotes);
                    inline(&mut paragraph.text, alt, &mut trailing_space);
                }
                continue;
            }
            "table" => {
                end_block(&mut text, &mut paragraph, !items.is_empty());
                table(d, style, id, opts.links, quotes, &mut paragraph);
                end_block(&mut text, &mut paragraph, !items.is_empty());
                continue;
            }
            "ul" | "ol" | "menu" => {
                end_block(&mut text, &mut paragraph, !lists.is_empty());
                lists.push((id, (tag == "ol").then(|| d.attr(id, "start").and_then(|s| s.parse().ok()).unwrap_or(1))));
            }
            "li" if !lists.is_empty() => {
                end_line(&mut paragraph.text);
                start_line(&mut paragraph.text, quotes);
                paragraph.text.extend(std::iter::repeat_n(' ', lists.len().saturating_sub(1).min(20) * 2));
                if let Some((_, Some(n))) = lists.last_mut() {
                    if let Some(value) = d.attr(id, "value").and_then(|s| s.parse().ok()) {
                        *n = value;
                    }
                    let _ = write!(paragraph.text, "{n}. ");
                    *n = n.saturating_add(1);
                } else {
                    paragraph.text.push_str("- ");
                }
                items.push(id);
            }
            "blockquote" => {
                end_block(&mut text, &mut paragraph, !items.is_empty());
                quotes += 1;
            }
            "br" => {
                end_line(&mut paragraph.text);
                trailing_space = false;
                continue;
            }
            "hr" => {
                end_block(&mut text, &mut paragraph, !items.is_empty());
                continue;
            }
            "button" | "textarea" | "select" | "input" => continue,
            _ if id != root && style.is_block(d, id) => {
                if !items.is_empty()
                    && paragraph.text.ends_with(' ')
                    && paragraph.text.rsplit('\n').next().is_some_and(|line| {
                        let line = line.trim_start();
                        line == "- " || line.strip_suffix(". ").is_some_and(|n| n.parse::<i64>().is_ok())
                    })
                {
                    // Keep the first block of a list item after its marker.
                } else {
                    end_block(&mut text, &mut paragraph, !items.is_empty());
                }
                boundaries.push(id);
            }
            _ => (),
        }
        if tag == "iframe" {
            if let Some(doc) = frames(id) {
                walker.descend(d, id, Some(doc));
            }
        } else {
            walker.descend(d, id, None);
        }
    }
    text.block(&mut paragraph);
    text.finish()
}

fn start_line(out: &mut String, quotes: usize) {
    if (out.is_empty() || out.ends_with('\n')) && quotes != 0 {
        for _ in 0..quotes.min(20) {
            out.push_str("> ");
        }
    }
}

fn end_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn end_block(text: &mut PageText<'_>, out: &mut Block, list: bool) {
    if list {
        end_line(&mut out.text);
    } else {
        text.block(out);
    }
}

fn emit_space(out: &mut String, trailing: &mut bool) {
    if *trailing && !out.is_empty() && !out.ends_with([' ', '\n']) {
        out.push(' ');
    }
    *trailing = false;
}

fn inline(out: &mut String, text: &str, trailing: &mut bool) {
    for c in text.chars() {
        if invisible(c) {
            continue;
        }
        if space(c) {
            *trailing = true;
            continue;
        }
        emit_space(out, trailing);
        if matches!(c, '\\' | '[' | ']' | '*' | '_' | '`' | '<' | '>' | '|' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
}

pub(super) fn code_text(d: &Dom, style: &mut Style, id: NodeId) -> String {
    let mut out = String::new();
    let mut walk = Walk::new(id);
    while let Some(event) = walk.next(d) {
        let Visit::Enter(node) = event else { continue };
        if node != id && pruned(d, style, node) {
            continue;
        }
        match d.kind(node) {
            Kind::Text(text) | Kind::Cdata(text) if text.contains(invisible) => {
                out.extend(text.chars().filter(|&c| !invisible(c)))
            }
            Kind::Text(text) | Kind::Cdata(text) => out.push_str(text),
            Kind::Element(_) if d.tag(node) == "br" => out.push('\n'),
            Kind::Element(_) => walk.descend(d, node, None),
            _ => (),
        }
    }
    out
}

fn fence_size(code: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for c in code.bytes() {
        if c == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest + 1
}

fn markdown_link(d: &Dom, id: NodeId, href: &str, name: &str, out: &mut Block) {
    let Some(url) = resolve_url(d, id, href) else {
        inline(&mut out.text, name, &mut false);
        return;
    };
    out.text.push('[');
    inline(&mut out.text, name, &mut false);
    out.text.push_str("](<");
    out.span(&format_url(url.as_str()), Span::Url);
    out.text.push_str(">)");
}

fn table(d: &Dom, style: &mut Style, id: NodeId, links: bool, quotes: usize, out: &mut Block) {
    let mut head = true;
    let mut walk = Walk::new(id);
    while let Some(event) = walk.next(d) {
        let Visit::Enter(row) = event else { continue };
        if row != id && (d.tag(row) == "table" || pruned(d, style, row)) {
            continue;
        }
        if d.tag(row) == "caption" {
            let name = visible_text(d, style, row, usize::MAX);
            if !name.is_empty() {
                start_line(&mut out.text, quotes);
                inline(&mut out.text, &name, &mut false);
                end_line(&mut out.text);
            }
            continue;
        }
        if role(d, row) != "row" {
            walk.descend(d, row, None);
            continue;
        }
        let cells =
            d.children(row).filter(|&c| matches!(role(d, c), "cell" | "rowheader" | "columnheader" | "gridcell"));
        let mut count = 0;
        for cell in cells {
            if pruned(d, style, cell) {
                continue;
            }
            if count == 0 {
                start_line(&mut out.text, quotes);
                out.text.push('|');
            }
            out.text.push(' ');
            if links {
                cell_links(d, style, cell, out);
            } else {
                inline(&mut out.text, &visible_text(d, style, cell, usize::MAX), &mut false);
            }
            out.text.push_str(" |");
            count += 1;
        }
        if count != 0 {
            end_line(&mut out.text);
            if head {
                start_line(&mut out.text, quotes);
                out.text.push('|');
                for _ in 0..count {
                    out.text.push_str(" --- |");
                }
                end_line(&mut out.text);
                head = false;
            }
        }
    }
}

fn cell_links(d: &Dom, style: &mut Style, cell: NodeId, out: &mut Block) {
    let mut walk = Walk::new(cell);
    let mut gap = false;
    while let Some(event) = walk.next(d) {
        let Visit::Enter(node) = event else { continue };
        if pruned(d, style, node) {
            continue;
        }
        match d.kind(node) {
            Kind::Text(text) | Kind::Cdata(text) => inline(&mut out.text, text, &mut gap),
            Kind::Element(_) if d.tag(node) == "br" => gap = true,
            Kind::Element(_) if d.tag(node) == "img" => {
                if let Some(alt) = d.attr(node, "alt") {
                    inline(&mut out.text, alt, &mut gap);
                }
            }
            Kind::Element(_) => {
                if role(d, node) == "link"
                    && let Some(href) = d.attr(node, "href")
                {
                    let name = visible_text(d, style, node, usize::MAX);
                    if !name.is_empty() {
                        emit_space(&mut out.text, &mut gap);
                        markdown_link(d, node, href, &name, out);
                    }
                    continue;
                }
                if node != cell && style.is_block(d, node) {
                    gap = true;
                }
                walk.descend(d, node, None);
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::parsed;

    #[test]
    fn extracts_main_markdown_and_can_include_link_destinations() {
        let (d, mut style, doc) = parsed(
            "<nav>Menu</nav><p>Outside</p><main><h1>Guide</h1>\
            <ul><li>One</li><li>Two</li></ul><blockquote>Quote</blockquote>\
            <table><tr><th>Item</th><th>Price</th></tr><tr><td>Tea</td><td>4</td></tr></table>\
            <pre><code>let x = 3;\nprint(x);</code></pre><p>Read <a href=/details>details</a></p>\
            <footer>Footer</footer></main>",
        );
        let opts = ReadOpts { links: true, ..ReadOpts::default() };
        let text = markdown(&d, &mut style, doc, &|_| None, &opts);
        assert!(text.starts_with("# Guide\n\n- One\n- Two\n\n> Quote"), "{text}");
        assert!(text.contains("| Item | Price |\n| --- | --- |\n| Tea | 4 |"), "{text}");
        assert!(text.contains("```\nlet x = 3;\nprint(x);\n```"), "{text}");
        assert!(text.contains("Read [details](<https://example.test/details>)"), "{text}");
        assert!(!text.contains("Menu") && !text.contains("Footer") && !text.contains("Outside"));
    }

    #[test]
    fn quotes_page_references_but_preserves_resolved_link_destinations() {
        let (d, mut style, doc) = parsed(
            "<main><h1>Title e3&#x2066;</h1>\
            <p>Press <span>e</span><span>&#x200b;</span><span>12를</span> <img alt='e4&#xe0041;'> e6_key.</p>\
            <pre>e&#x202e;5&#x2069; and e7_id</pre>\
            <p><code>e8</code> <a href='/e9.other.test/item/e12?q=&#x200b;'>Go e10&#x202a;</a></p>\
            <table><tr><td><span>e</span>11</td></tr></table></main>",
        );
        let opts = ReadOpts { links: true, ..Default::default() };
        let out = markdown(&d, &mut style, doc, &|_| None, &opts);
        for expected in [
            r"# Title \e3",
            r"Press \e12를 \e4 e6\_key.",
            r"\e5 and e7_id",
            r"`\e8` [Go \e10](<https://example.test/e9.other.test/item/e12?q=%E2%80%8B>)",
            r"| \e11 |",
        ] {
            assert!(out.contains(expected), "missing {expected:?} in {out:?}");
        }
        assert!(!out.chars().any(invisible));
        let opts = ReadOpts { find: Some("Press e12를".into()), ..Default::default() };
        assert!(markdown(&d, &mut style, doc, &|_| None, &opts).contains(r"Press \e12를"));
        let opts = ReadOpts { find: Some("e5 and e7_id".into()), ..Default::default() };
        assert!(markdown(&d, &mut style, doc, &|_| None, &opts).contains(r"\e5 and e7_id"));
    }

    #[test]
    fn finds_adjacent_paragraphs_and_pages_by_unicode_character() {
        let (d, mut style, doc) = parsed("<article><p>skip</p><p>앞</p><p>Match</p><p>뒤</p><p>skip</p></article>");
        let opts = ReadOpts { find: Some("match".into()), max: 2, ..ReadOpts::default() };
        let text = markdown(&d, &mut style, doc, &|_| None, &opts);
        assert_eq!(text, "앞\n\n\n… 9 more chars: mote read --from 2");
        let opts = ReadOpts { from: 2, max: 20, ..opts };
        let text = markdown(&d, &mut style, doc, &|_| None, &opts);
        assert_eq!(text, "\nMatch\n\n뒤");
    }
}
