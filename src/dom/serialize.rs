use super::{Dom, Kind, NodeId};
use html5ever::{QualName, ns};
use std::collections::HashMap;

pub fn inner_html(d: &Dom, id: NodeId) -> String {
    html(d, id, false, false)
}

pub fn outer_html(d: &Dom, id: NodeId) -> String {
    html(d, id, true, false)
}

pub fn redacted_outer_html(d: &Dom, id: NodeId) -> String {
    html(d, id, true, true)
}

pub fn redacted_inner_html(d: &Dom, id: NodeId) -> String {
    html(d, id, false, true)
}

fn html(d: &Dom, id: NodeId, inclusive: bool, redact: bool) -> String {
    let mut out = String::new();
    if inclusive || !is_void(d, id) {
        walk(d, id, inclusive, true, |id, close| write_html(d, id, close, &mut out, redact));
    }
    out
}

pub fn to_xml(d: &Dom, id: NodeId) -> String {
    let mut writer = XmlWriter::new();
    walk(d, id, true, false, |id, close| writer.write(d, id, close));
    writer.out
}

fn content(d: &Dom, n: NodeId) -> NodeId {
    d.el(n).and_then(|el| el.template).unwrap_or(n)
}

fn walk(d: &Dom, root: NodeId, inclusive: bool, html: bool, mut visit: impl FnMut(NodeId, bool)) {
    if !d.exists(root) {
        return;
    }
    let mut next = if inclusive { Some(root) } else { d.first_child(content(d, root)) };
    while let Some(mut n) = next {
        visit(n, false);
        if (!html || !is_void(d, n))
            && let Some(child) = d.first_child(content(d, n))
        {
            next = Some(child);
            continue;
        }
        loop {
            visit(n, true);
            if n == root {
                return;
            }
            if let Some(sibling) = d.next(n) {
                next = Some(sibling);
                break;
            }
            let Some(mut parent) = d.parent(n) else {
                return;
            };
            if parent != root
                && let Kind::Fragment { host: Some(host), shadow: None } = d.kind(parent)
            {
                parent = *host;
            }
            if !inclusive && parent == root {
                return;
            }
            n = parent;
        }
    }
}

fn is_void(d: &Dom, id: NodeId) -> bool {
    d.el(id).is_some_and(|el| el.name.ns == ns!(html) && is_void_name(&el.name.local))
}

pub(super) fn is_void_name(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw(d: &Dom, id: NodeId) -> bool {
    d.parent(id).and_then(|parent| d.el(parent)).is_some_and(|el| {
        el.name.ns == ns!(html)
            && matches!(
                &*el.name.local,
                "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript"
            )
    })
}

fn escaped(out: &mut String, value: &str, attr: bool, html: bool) {
    let mut start = 0;
    for (i, c) in value.char_indices() {
        let entity = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' if html || !attr => "&gt;",
            '"' if attr => "&quot;",
            '\u{a0}' if html => "&nbsp;",
            '\r' if !html => "&#13;",
            '\n' if !html && attr => "&#10;",
            '\t' if !html && attr => "&#9;",
            _ => continue,
        };
        out.push_str(&value[start..i]);
        out.push_str(entity);
        start = i + c.len_utf8();
    }
    out.push_str(&value[start..]);
}

fn name(out: &mut String, prefix: &str, local: &str) {
    if !prefix.is_empty() {
        out.push_str(prefix);
        out.push(':');
    }
    out.push_str(local);
}

fn comment(out: &mut String, data: &str) {
    out.push_str("<!--");
    out.push_str(data);
    out.push_str("-->");
}

fn doctype(out: &mut String, name: &str, public: &str, system: &str) {
    out.push_str("<!DOCTYPE ");
    out.push_str(name);
    if !public.is_empty() {
        out.push_str(" PUBLIC ");
        literal(out, public);
    }
    if !system.is_empty() || !public.is_empty() {
        if public.is_empty() {
            out.push_str(" SYSTEM ");
        } else {
            out.push(' ');
        }
        literal(out, system);
    }
    out.push('>');
}

fn literal(out: &mut String, data: &str) {
    let quote = if data.contains('"') && !data.contains('\'') { '\'' } else { '"' };
    out.push(quote);
    out.push_str(data);
    out.push(quote);
}

fn pi(out: &mut String, target: &str, data: &str, html: bool) {
    out.push_str("<?");
    out.push_str(target);
    if !data.is_empty() {
        out.push(' ');
        out.push_str(data);
    }
    out.push_str(if html { ">" } else { "?>" });
}

fn write_html(d: &Dom, id: NodeId, close: bool, out: &mut String, redact: bool) {
    if let Kind::Element(el) = d.kind(id) {
        if close && is_void(d, id) {
            return;
        }
        out.push_str(if close { "</" } else { "<" });
        let prefix = if [ns!(html), ns!(svg), ns!(mathml)].contains(&el.name.ns) {
            ""
        } else {
            el.name.prefix.as_deref().unwrap_or("")
        };
        name(out, prefix, &el.name.local);
        if !close {
            let redact_value = redact && d.was_password(id);
            for a in &el.attrs {
                let prefix = if a.name.ns == ns!(xml) {
                    "xml"
                } else if a.name.ns == ns!(xlink) {
                    "xlink"
                } else if a.name.ns == ns!(xmlns) && &*a.name.local != "xmlns" {
                    "xmlns"
                } else {
                    a.name.prefix.as_deref().unwrap_or("")
                };
                out.push(' ');
                name(out, prefix, &a.name.local);
                out.push_str("=\"");
                let value = if redact_value && a.name.ns == ns!() && &*a.name.local == "value" {
                    "[redacted]"
                } else {
                    &a.value
                };
                escaped(out, value, true, true);
                out.push('"');
            }
        }
        out.push('>');
    } else if !close {
        match d.kind(id) {
            Kind::Text(data) | Kind::Cdata(data) => {
                if is_raw(d, id) {
                    out.push_str(data);
                } else {
                    escaped(out, data, false, true);
                }
            }
            Kind::Comment(data) => comment(out, data),
            Kind::Pi { target, data } => pi(out, target, data, true),
            Kind::Doctype { name, .. } => doctype(out, name, "", ""),
            _ => {}
        }
    }
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

struct XmlFrame {
    mark: usize,
    prefix: Option<String>,
    closed: bool,
}

struct XmlWriter {
    out: String,
    scope: HashMap<String, String>,
    undo: Vec<(String, Option<String>)>,
    frames: Vec<XmlFrame>,
    sequence: usize,
}

impl XmlWriter {
    fn new() -> Self {
        Self { out: String::new(), scope: HashMap::new(), undo: Vec::new(), frames: Vec::new(), sequence: 0 }
    }

    fn binding(&self, prefix: &str) -> Option<&str> {
        if prefix == "xml" {
            Some(XML_NS)
        } else {
            self.scope.get(prefix).map(String::as_str).or_else(|| prefix.is_empty().then_some(""))
        }
    }

    fn bind(&mut self, prefix: &str, uri: &str) {
        self.undo.push((prefix.into(), self.scope.insert(prefix.into(), uri.into())));
    }

    fn declare(&mut self, prefix: &str, uri: &str) {
        self.bind(prefix, uri);
        self.out.push_str(" xmlns");
        if !prefix.is_empty() {
            self.out.push(':');
            self.out.push_str(prefix);
        }
        self.out.push_str("=\"");
        escaped(&mut self.out, uri, true, false);
        self.out.push('"');
    }

    fn fresh(&mut self) -> String {
        loop {
            self.sequence += 1;
            let prefix = format!("ns{}", self.sequence);
            if self.binding(&prefix).is_none() {
                return prefix;
            }
        }
    }

    fn prefix<'a>(&mut self, qname: &'a QualName, attribute: bool, bound_here: usize) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        let uri = &*qname.ns;
        if uri == XML_NS {
            return Cow::Borrowed("xml");
        }
        if uri.is_empty() {
            return Cow::Borrowed("");
        }
        let given = qname.prefix.as_deref().filter(|p| !matches!(*p, "xml" | "xmlns"));
        if let Some(p) = given {
            if self.binding(p) == Some(uri) || !self.undo[bound_here..].iter().any(|(key, _)| key == p) {
                return Cow::Borrowed(p);
            }
        } else if !attribute
            && (self.binding("") == Some(uri) || !self.undo[bound_here..].iter().any(|(key, _)| key.is_empty()))
        {
            return Cow::Borrowed("");
        }
        if let Some((prefix, _)) = self
            .scope
            .iter()
            .filter(|(p, value)| !p.is_empty() && value.as_str() == uri)
            .min_by(|(a, _), (b, _)| a.cmp(b))
        {
            return Cow::Owned(prefix.clone());
        }
        Cow::Owned(self.fresh())
    }

    fn write(&mut self, d: &Dom, id: NodeId, close: bool) {
        if let Kind::Element(el) = d.kind(id) {
            if close {
                if let Some(frame) = self.frames.pop() {
                    if !frame.closed {
                        self.out.push_str("</");
                        name(
                            &mut self.out,
                            frame.prefix.as_deref().or(el.name.prefix.as_deref()).unwrap_or(""),
                            &el.name.local,
                        );
                        self.out.push('>');
                    }
                    while self.undo.len() > frame.mark {
                        if let Some((key, old)) = self.undo.pop() {
                            if let Some(old) = old {
                                self.scope.insert(key, old);
                            } else {
                                self.scope.remove(&key);
                            }
                        }
                    }
                }
                return;
            }
            let mark = self.undo.len();
            let qname = &el.name;
            let namespace_attr = |a: &super::Attr| a.name.ns == ns!(xmlns);
            let declared_prefix = |q: &QualName| {
                if q.prefix.is_some() { q.local.clone() } else { html5ever::LocalName::from("") }
            };
            for a in el.attrs.iter().filter(|a| namespace_attr(a)) {
                let prefix = declared_prefix(&a.name);
                if prefix.is_empty() && qname.ns.is_empty() && !a.value.is_empty() {
                    continue;
                }
                self.bind(&prefix, &a.value);
            }
            let prefix = self.prefix(qname, false, mark);
            self.out.push('<');
            name(&mut self.out, &prefix, &qname.local);
            for a in el.attrs.iter().filter(|a| namespace_attr(a)) {
                let prefix = declared_prefix(&a.name);
                if prefix.is_empty() && qname.ns.is_empty() && !a.value.is_empty() {
                    continue;
                }
                self.out.push_str(" xmlns");
                if !prefix.is_empty() {
                    self.out.push(':');
                    self.out.push_str(&prefix);
                }
                self.out.push_str("=\"");
                escaped(&mut self.out, &a.value, true, false);
                self.out.push('"');
            }
            if self.binding(&prefix) != Some(&*qname.ns) {
                self.declare(&prefix, &qname.ns);
            }
            for a in el.attrs.iter().filter(|a| !namespace_attr(a)) {
                let prefix = self.prefix(&a.name, true, mark);
                if !prefix.is_empty() && self.binding(&prefix) != Some(&*a.name.ns) {
                    self.declare(&prefix, &a.name.ns);
                }
                self.out.push(' ');
                name(&mut self.out, &prefix, &a.name.local);
                self.out.push_str("=\"");
                escaped(&mut self.out, &a.value, true, false);
                self.out.push('"');
            }
            let closed = d.first_child(content(d, id)).is_none();
            let renamed = (prefix.as_ref() != qname.prefix.as_deref().unwrap_or("")).then(|| prefix.into_owned());
            self.frames.push(XmlFrame { mark, prefix: renamed, closed });
            self.out.push_str(if closed { "/>" } else { ">" });
        } else if !close {
            match d.kind(id) {
                Kind::Text(data) => escaped(&mut self.out, data, false, false),
                Kind::Cdata(data) => {
                    self.out.push_str("<![CDATA[");
                    let mut runs = data.split("]]>");
                    if let Some(first) = runs.next() {
                        self.out.push_str(first);
                    }
                    for piece in runs {
                        self.out.push_str("]]]]><![CDATA[>");
                        self.out.push_str(piece);
                    }
                    self.out.push_str("]]>");
                }
                Kind::Comment(data) => comment(&mut self.out, data),
                Kind::Pi { target, data } => pi(&mut self.out, target, data, false),
                Kind::Doctype { name, public, system } => doctype(&mut self.out, name, public, system),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{
        SharedDom,
        parse::{html_name, parse_fragment, parse_xml},
    };

    #[test]
    fn html_round_trip_covers_template_raw_text_and_escaping() {
        let d = SharedDom::default();
        let sample = "<template><b a=\"&quot;&amp;\">&lt;&gt;&nbsp;</b></template><br><script>if(a<b){}</script>";
        let a = parse_fragment(&d, sample, &html_name("div"));
        let encoded = inner_html(&d.borrow(), a);
        assert_eq!(encoded, sample);
        let b = parse_fragment(&d, &encoded, &html_name("div"));
        assert_eq!(outer_html(&d.borrow(), b), encoded);
    }

    #[test]
    fn an_xml_subtree_serializes_with_its_own_namespace_bindings() {
        let d = SharedDom::default();
        let doc = parse_xml(
            &d,
            "<root xmlns:p='urn:item' xmlns:q='urn:attr'><p:item q:x='&amp;'><![CDATA[<ok>]]></p:item></root>",
        );
        let subtree = {
            let d = d.borrow();
            d.first_child(d.document_element(doc).unwrap()).unwrap()
        };
        let encoded = to_xml(&d.borrow(), subtree);
        let roundtrip = parse_xml(&d, &encoded);
        let d = d.borrow();
        let root = d.document_element(roundtrip).unwrap();
        assert_eq!(&*d.el(root).unwrap().name.ns, "urn:item");
        assert_eq!(d.attr_ns(root, "urn:attr", "x"), Some("&"));
        assert_eq!(d.text_content(root), "<ok>");
    }
}
