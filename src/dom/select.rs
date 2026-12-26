use super::{Dom, Kind, NodeId, UI_INTERACTED, UI_MODAL, UI_POPOVER, html_space};
use cssparser::{ParseError, Parser as CssParser, ToCss, Token, serialize_identifier, serialize_string};
use html5ever::{LocalName, ns};
use precomputed_hash::PrecomputedHash;
use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::BloomFilter;
use selectors::context::{
    MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode, SelectorCaches,
};
use selectors::matching::{
    CompoundSelectorMatchingResult, ElementSelectorFlags, SubjectOrPseudoElement, matches_complex_selector,
    matches_compound_selector_from, matches_selector,
};
use selectors::parser::{
    Component, NonTSPseudoClass, ParseRelative, PseudoElement, RelativeSelector, Selector, SelectorImpl, SelectorKey,
    SelectorParseErrorKind,
};
use selectors::relative_selector::cache::RelativeSelectorCachedMatch;
use selectors::visitor::SelectorVisitor;
use selectors::{Element, OpaqueElement, Parser, SelectorList};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub struct SelError(pub String);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Atom(LocalName);

impl From<&str> for Atom {
    fn from(s: &str) -> Self {
        Self(s.into())
    }
}
impl AsRef<str> for Atom {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
impl std::borrow::Borrow<str> for Atom {
    fn borrow(&self) -> &str {
        self.as_ref()
    }
}
impl PrecomputedHash for Atom {
    fn precomputed_hash(&self) -> u32 {
        self.0.get_hash() as u32
    }
}
impl ToCss for Atom {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        serialize_identifier(self.as_ref(), dest)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttrValue(Box<str>);

impl From<&str> for AttrValue {
    fn from(s: &str) -> Self {
        Self(s.into())
    }
}
impl AsRef<str> for AttrValue {
    fn as_ref(&self) -> &str {
        &self.0
    }
}
impl ToCss for AttrValue {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        serialize_string(&self.0, dest)
    }
}

macro_rules! pseudo_classes {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub enum Pseudo {
            $($variant),+,
            Unsupported(Box<str>, Option<Box<str>>),
            Lang(Box<[Box<str>]>),
            Dir(Direction),
            HostContext(SelectorList<MoteImpl>),
        }
        impl Pseudo {
            fn parse(name: &str) -> Option<Self> {
                $(if name.eq_ignore_ascii_case($name) { return Some(Self::$variant); })+
                None
            }
        }
        impl ToCss for Pseudo {
            fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
                match self {
                    $(Self::$variant => dest.write_str(concat!(":", $name))),+,
                    Self::Unsupported(name, args) => pseudo_css(dest, ":", name, args.as_deref()),
                    Self::Lang(ranges) => {
                        dest.write_str(":lang(")?;
                        for (i, range) in ranges.iter().enumerate() {
                            if i != 0 { dest.write_str(", ")?; }
                            serialize_string(range, dest)?;
                        }
                        dest.write_char(')')
                    }
                    Self::Dir(dir) => dest.write_str(if *dir == Direction::Ltr { ":dir(ltr)" } else { ":dir(rtl)" }),
                    Self::HostContext(list) => {
                        dest.write_str(":-mote-host-context(")?;
                        list.to_css(dest)?;
                        dest.write_char(')')
                    }
                }
            }
        }
    };
}

pseudo_classes! {
    Checked => "checked", Disabled => "disabled", Enabled => "enabled", Required => "required",
    Optional => "optional", ReadOnly => "read-only", ReadWrite => "read-write", PlaceholderShown => "placeholder-shown",
    Focus => "focus", FocusVisible => "focus-visible", FocusWithin => "focus-within",
    Target => "target", TargetWithin => "target-within", Indeterminate => "indeterminate",
    Default => "default", Valid => "valid", Invalid => "invalid", UserValid => "user-valid",
    UserInvalid => "user-invalid", InRange => "in-range", OutOfRange => "out-of-range",
    Open => "open", Closed => "closed", Modal => "modal", PopoverOpen => "popover-open",
    Defined => "defined", Link => "link", AnyLink => "any-link",
    Hover => "hover", Active => "active", Visited => "visited",
}

impl NonTSPseudoClass for Pseudo {
    fn is_active_or_hover(&self) -> bool {
        matches!(self, Self::Active | Self::Hover)
    }
    fn is_user_action_state(&self) -> bool {
        self.is_active_or_hover() || matches!(self, Self::Focus | Self::FocusVisible | Self::FocusWithin)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Ltr,
    Rtl,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PseudoPart {
    name: Box<str>,
    args: Option<Box<str>>,
}

fn pseudo_css(out: &mut impl fmt::Write, prefix: &str, name: &str, args: Option<&str>) -> fmt::Result {
    out.write_str(prefix)?;
    serialize_identifier(name, out)?;
    if let Some(args) = args {
        out.write_char('(')?;
        out.write_str(args)?;
        out.write_char(')')?;
    }
    Ok(())
}

impl ToCss for PseudoPart {
    fn to_css<W: fmt::Write>(&self, dest: &mut W) -> fmt::Result {
        pseudo_css(dest, "::", &self.name, self.args.as_deref())
    }
}

impl PseudoElement for PseudoPart {
    fn is_before_or_after(&self) -> bool {
        matches!(&*self.name, "before" | "after")
    }
    fn valid_after_slotted(&self) -> bool {
        self.is_before_or_after()
    }
    fn accepts_state_pseudo_classes(&self) -> bool {
        true
    }
    fn valid_after_before_or_after(&self) -> bool {
        &*self.name == "marker"
    }
    fn is_in_pseudo_element_tree(&self) -> bool {
        self.name.starts_with("view-transition-")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MoteImpl;

impl SelectorImpl for MoteImpl {
    type ExtraMatchingData<'a> = ();
    type AttrValue = AttrValue;
    type Identifier = Atom;
    type LocalName = Atom;
    type NamespaceUrl = Atom;
    type NamespacePrefix = Atom;
    type BorrowedLocalName = str;
    type BorrowedNamespaceUrl = str;
    type NonTSPseudoClass = Pseudo;
    type PseudoElement = PseudoPart;
}

struct Grammar {
    nested: bool,
}
type CssError = ParseError<SelectorParseErrorKind>;

fn unsupported() -> CssError {
    ParseError::custom(SelectorParseErrorKind::UnsupportedPseudoClassOrElement)
}

const UNRENDERED_CLASSES: &[&str] = &[
    "autofill",
    "-webkit-autofill",
    "-moz-autofill",
    "fullscreen",
    "-webkit-full-screen",
    "-moz-full-screen",
    "picture-in-picture",
    "playing",
    "paused",
    "seeking",
    "buffering",
    "stalled",
    "muted",
    "volume-locked",
    "local-link",
    "past",
    "current",
    "future",
    "blank",
    "has-slotted",
    "active-view-transition",
    "interest-source",
    "interest-target",
    "window-inactive",
    "-moz-window-inactive",
    "-moz-drag-over",
    "-moz-focusring",
    "-moz-ui-valid",
    "-moz-ui-invalid",
    "-webkit-full-screen-ancestor",
    "-webkit-full-screen-document",
    "heading",
    "xr-overlay",
    "horizontal",
    "vertical",
    "increment",
    "decrement",
    "start",
    "end",
    "double-button",
    "single-button",
    "no-button",
    "corner-present",
];

const PSEUDO_ELEMENTS: &[&str] = &[
    "before",
    "after",
    "first-letter",
    "first-line",
    "marker",
    "selection",
    "backdrop",
    "placeholder",
    "file-selector-button",
    "grammar-error",
    "spelling-error",
    "target-text",
    "details-content",
    "checkmark",
    "picker-icon",
    "column",
    "scroll-marker",
    "scroll-marker-group",
    "view-transition",
    "cue",
    "cue-region",
    "-moz-placeholder",
    "-moz-selection",
    "-moz-focus-inner",
    "-moz-focus-outer",
    "-moz-progress-bar",
    "-moz-range-thumb",
    "-moz-range-track",
    "-moz-range-progress",
];

impl<'i> Parser<'i> for Grammar {
    type Impl = MoteImpl;
    type Error = SelectorParseErrorKind;

    fn parse_slotted(&self) -> bool {
        true
    }
    fn parse_part(&self) -> bool {
        true
    }
    fn parse_nth_child_of(&self) -> bool {
        true
    }
    fn parse_is_and_where(&self) -> bool {
        true
    }
    fn parse_has(&self) -> bool {
        true
    }
    fn parse_host(&self) -> bool {
        true
    }
    fn parse_parent_selector(&self) -> bool {
        self.nested
    }
    fn is_is_alias(&self, name: &str) -> bool {
        ["matches", "-webkit-any", "-moz-any"].iter().any(|alias| name.eq_ignore_ascii_case(alias))
    }

    fn parse_non_ts_pseudo_class(&self, name: &str) -> Result<Pseudo, CssError> {
        if let Some(pseudo) = Pseudo::parse(name) {
            return Ok(pseudo);
        }
        if ["-webkit-any-link", "-moz-any-link"].iter().any(|known| name.eq_ignore_ascii_case(known)) {
            return Ok(Pseudo::AnyLink);
        }
        if UNRENDERED_CLASSES.iter().any(|known| name.eq_ignore_ascii_case(known)) {
            return Ok(Pseudo::Unsupported(name.to_ascii_lowercase().into_boxed_str(), None));
        }
        Err(unsupported())
    }

    fn parse_non_ts_functional_pseudo_class(
        &self,
        name: &str,
        input: &mut CssParser<'i>,
        _after_part: bool,
    ) -> Result<Pseudo, CssError> {
        let start = input.position();
        let name = name.to_ascii_lowercase();
        match name.as_str() {
            "lang" => {
                let list = input.parse_comma_separated(|arg| -> Result<Box<str>, CssError> {
                    let range = match arg.next()? {
                        Token::Ident(s) | Token::QuotedString(s) => s.as_ref(),
                        Token::Delim('*') => "*",
                        _ => return Err(unsupported()),
                    };
                    Ok(range.to_ascii_lowercase().into_boxed_str())
                })?;
                return Ok(Pseudo::Lang(list.into_boxed_slice()));
            }
            "dir" => {
                let ident = input.expect_ident()?;
                let dir = if ident.eq_ignore_ascii_case("ltr") {
                    Direction::Ltr
                } else if ident.eq_ignore_ascii_case("rtl") {
                    Direction::Rtl
                } else {
                    return Err(unsupported());
                };
                return Ok(Pseudo::Dir(dir));
            }
            "-mote-host-context" => {
                return host_context_argument(self, input).map(Pseudo::HostContext);
            }
            "state" | "active-view-transition-type" => {
                input.expect_ident()?;
            }
            "current" => {
                SelectorList::parse_disallow_pseudo(self, input, ParseRelative::No)?;
            }
            "nth-col" | "nth-last-col" => {
                cssparser::parse_nth(input)?;
            }
            "heading" => {
                input.parse_comma_separated(|arg| -> Result<(), CssError> {
                    if !(1..=6).contains(&arg.expect_integer()?) {
                        return Err(unsupported());
                    }
                    Ok(())
                })?;
            }
            _ => return Err(unsupported()),
        }
        Ok(Pseudo::Unsupported(name.into_boxed_str(), Some(input.slice_from(start).into())))
    }

    fn parse_pseudo_element(&self, name: &str) -> Result<PseudoPart, CssError> {
        let name = name.to_ascii_lowercase();
        if name.starts_with("-webkit-") || PSEUDO_ELEMENTS.contains(&name.as_str()) {
            Ok(PseudoPart { name: name.into_boxed_str(), args: None })
        } else {
            Err(unsupported())
        }
    }

    fn parse_functional_pseudo_element(
        &self,
        name: &str,
        arguments: &mut CssParser<'i>,
    ) -> Result<PseudoPart, CssError> {
        let name = name.to_ascii_lowercase();
        let start = arguments.position();
        match name.as_str() {
            "cue" | "cue-region" => {
                SelectorList::parse_disallow_pseudo(self, arguments, ParseRelative::No)?;
            }
            "highlight" => {
                arguments.expect_ident()?;
            }
            "picker" => {
                arguments.expect_ident_matching("select")?;
            }
            "scroll-button" => match arguments.next()? {
                Token::Ident(direction)
                    if ["up", "down", "left", "right", "block-start", "block-end", "inline-start", "inline-end"]
                        .iter()
                        .any(|x| direction.eq_ignore_ascii_case(x)) => {}
                Token::Delim('*') => {}
                _ => return Err(unsupported()),
            },
            "view-transition-group"
            | "view-transition-group-children"
            | "view-transition-image-pair"
            | "view-transition-old"
            | "view-transition-new" => match arguments.next()? {
                Token::Ident(_) | Token::Delim('*') => {}
                _ => return Err(unsupported()),
            },
            _ => return Err(unsupported()),
        }
        Ok(PseudoPart { name: name.into_boxed_str(), args: Some(arguments.slice_from(start).into()) })
    }
}

pub fn parse_list(source: &str) -> Result<SelectorList<MoteImpl>, SelError> {
    parse(source, false)
}
pub fn parse_nested_list(source: &str) -> Result<SelectorList<MoteImpl>, SelError> {
    parse(source, true)
}

fn host_context_argument(grammar: &Grammar, input: &mut CssParser<'_>) -> Result<SelectorList<MoteImpl>, CssError> {
    let list = SelectorList::parse_disallow_pseudo(grammar, input, ParseRelative::No)?;
    if list.len() != 1 || list.slice()[0].iter_raw_match_order().any(Component::is_combinator) {
        return Err(unsupported());
    }
    Ok(list)
}

fn parse(source: &str, nested: bool) -> Result<SelectorList<MoteImpl>, SelError> {
    if source.len() > 65_536 {
        return Err(SelError("Selector exceeds the size limit".into()));
    }
    let grammar = Grammar { nested };
    let source = adapt_host_context(source, &grammar)?;
    let mut input = CssParser::new(&source);
    let relative = if nested { ParseRelative::ForNesting } else { ParseRelative::No };
    SelectorList::parse(&grammar, &mut input, relative).map_err(|e| SelError(format!("Invalid selector: {:?}", e.kind)))
}

fn adapt_host_context<'a>(source: &'a str, grammar: &Grammar) -> Result<Cow<'a, str>, SelError> {
    // Servo only exposes a featureless shadow host to its own :host parser. The
    // unconditional :is arm carries the argument's specificity into that selector.
    #[derive(Clone, Copy)]
    struct HostSpan {
        name: usize,
        args: usize,
        end: usize,
    }
    fn scan(
        input: &mut CssParser<'_>,
        top: bool,
        nested_host: bool,
        budget: &mut usize,
        spans: &mut Vec<HostSpan>,
    ) -> Result<(), ParseError<&'static str>> {
        let mut colons = 0usize;
        loop {
            let name = input.position().byte_index();
            let Ok(token) = input.next_including_whitespace_and_comments() else {
                break;
            };
            let previous_colons = colons;
            colons = match token {
                Token::Comment(_) => continue,
                Token::WhiteSpace(_) => 0,
                Token::Colon => previous_colons + 1,
                _ => 0,
            };
            if matches!(token, Token::WhiteSpace(_)) {
                continue;
            }
            if top && matches!(token, Token::Comma) {
                *budget = 128;
                continue;
            }
            let is_host = match token {
                Token::Function(name) if name.eq_ignore_ascii_case("-mote-host-context") => {
                    return Err(ParseError::custom("Unknown pseudo-class"));
                }
                Token::Function(name) => previous_colons == 1 && name.eq_ignore_ascii_case("host-context"),
                _ => false,
            };
            let block = matches!(
                token,
                Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock
            );
            *budget =
                budget.checked_sub(1).ok_or_else(|| ParseError::custom("Selector exceeds the complexity limit"))?;
            if block {
                if is_host && nested_host {
                    return Err(ParseError::custom("Nested :host-context()"));
                }
                let args = input.position().byte_index();
                input.parse_nested_block(|inner| scan(inner, false, nested_host || is_host, budget, spans))?;
                if is_host {
                    spans.push(HostSpan { name, args, end: input.position().byte_index() });
                }
            }
        }
        Ok(())
    }

    let mut spans = Vec::new();
    scan(&mut CssParser::new(source), true, false, &mut 128, &mut spans)
        .map_err(|e| SelError(format!("Invalid selector: {:?}", e.kind)))?;
    if spans.is_empty() {
        return Ok(Cow::Borrowed(source));
    }
    let mut out = String::with_capacity(source.len());
    let mut pos = 0;
    for span in spans {
        let closing = span
            .end
            .checked_sub(1)
            .filter(|&n| n >= span.args && source.as_bytes()[n] == b')')
            .ok_or_else(|| SelError("Invalid :host-context()".into()))?;
        let args = &source[span.args..closing];
        CssParser::new(args)
            .parse_entirely(|input| host_context_argument(grammar, input))
            .map_err(|e| SelError(format!("Invalid :host-context(): {:?}", e.kind)))?;
        out.push_str(&source[pos..span.name]);
        out.push_str("host(:where(:-mote-host-context(");
        out.push_str(&source[span.args..span.end]);
        out.push_str("):is(*,");
        out.push_str(args);
        out.push_str("))");
        pos = span.end;
    }
    out.push_str(&source[pos..]);
    Ok(Cow::Owned(out))
}

#[derive(Clone, Copy)]
struct DomEl<'a> {
    dom: &'a Dom,
    id: NodeId,
    html_doc: bool,
    virtual_scope: Option<NodeId>,
    target: &'a Cell<Option<(NodeId, Option<NodeId>)>>,
    cutoff: Option<&'a Cell<bool>>,
    depth: u16,
}

impl fmt::Debug for DomEl<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.id, f)
    }
}

impl<'a> DomEl<'a> {
    fn at(self, id: NodeId) -> Self {
        Self { id, ..self }
    }

    fn siblings(self, start: Option<NodeId>, next: impl Fn(&Dom, NodeId) -> Option<NodeId>) -> Option<Self> {
        std::iter::successors(start, |&n| next(self.dom, n)).find(|&n| self.dom.el(n).is_some()).map(|n| self.at(n))
    }

    fn attr(self, name: &str) -> Option<&'a str> {
        self.dom.attr(self.id, name)
    }

    fn html(self, name: &str) -> bool {
        self.dom.is_html(self.id, name)
    }

    fn allows_required(self) -> bool {
        if self.html("select") || self.html("textarea") {
            return true;
        }
        self.html("input")
            && !["hidden", "range", "color", "submit", "reset", "button", "image"]
                .iter()
                .any(|ty| self.dom.input_type(self.id, ty))
    }

    fn text_input(self, type_names: &[&str]) -> bool {
        self.html("textarea") || (self.html("input") && type_names.iter().any(|ty| self.dom.input_type(self.id, ty)))
    }

    fn focus_matches(self, within: bool) -> bool {
        let Some(mut focused) = self.dom.focus else {
            return false;
        };
        loop {
            if self.id == focused {
                return true;
            }
            let parent =
                if within { self.dom.flat_parent(focused) } else { self.dom.shadow_host(self.dom.root(focused)) };
            let Some(parent) = parent else {
                return false;
            };
            focused = parent;
        }
    }

    fn target_node(self) -> Option<NodeId> {
        let doc = self.dom.document_of(self.id)?;
        if let Some((cached, node)) = self.target.get()
            && cached == doc
        {
            return node;
        }
        let node = if let Kind::Document(data) = self.dom.kind(doc) {
            data.url.split_once('#').and_then(|(_, fragment)| {
                let fragment = fragment.split_once(":~:").map_or(fragment, |(fragment, _)| fragment);
                if fragment.is_empty() {
                    return None;
                }
                let decoded = percent_decode(fragment);
                self.dom.by_id(doc, &decoded).or_else(|| {
                    self.dom
                        .descendants(doc)
                        .find(|&n| self.dom.is_html(n, "a") && self.dom.attr(n, "name") == Some(decoded.as_ref()))
                })
            })
        } else {
            None
        };
        self.target.set(Some((doc, node)));
        node
    }

    fn language(self) -> Option<&'a str> {
        let mut n = Some(self.id);
        while let Some(id) = n {
            if let Some(language) = self.dom.attr_ns(id, &ns!(xml), "lang").or_else(|| self.dom.attr(id, "lang")) {
                return Some(language);
            }
            n = self.dom.owner_parent(id);
        }
        None
    }

    fn direction(self) -> Direction {
        let d = self.dom;
        let mut current = Some(self.id);
        while let Some(id) = current {
            let el = self.at(id);
            let dir = el.attr("dir");
            if dir.is_some_and(|s| s.eq_ignore_ascii_case("rtl")) {
                return Direction::Rtl;
            }
            if dir.is_some_and(|s| s.eq_ignore_ascii_case("ltr")) {
                return Direction::Ltr;
            }
            if dir.is_some_and(|s| s.eq_ignore_ascii_case("auto")) || el.html("bdi") && dir.is_none() {
                let strong = if el.html("input") || el.html("textarea") {
                    first_strong(&d.value(id))
                } else {
                    let mut n = d.first_child(id);
                    let mut direction = None;
                    while let Some(child) = n {
                        let el = self.at(child);
                        if el.html("bdi")
                            || el.html("script")
                            || el.html("style")
                            || el.html("textarea")
                            || el
                                .attr("dir")
                                .is_some_and(|s| ["ltr", "rtl", "auto"].iter().any(|v| s.eq_ignore_ascii_case(v)))
                        {
                            n = d.next_in_tree(child, id);
                            continue;
                        }
                        if let Kind::Text(s) | Kind::Cdata(s) = d.kind(child) {
                            direction = first_strong(s);
                            if direction.is_some() {
                                break;
                            }
                        }
                        n = d.first_child(child).or_else(|| d.next_in_tree(child, id));
                    }
                    direction
                };
                return strong.unwrap_or(Direction::Ltr);
            }
            if d.input_type(id, "tel") {
                return Direction::Ltr;
            }
            current = d.owner_parent(id);
        }
        Direction::Ltr
    }

    fn radio_state(self) -> (bool, bool) {
        let d = self.dom;
        let Some(name) = self.attr("name").filter(|s| !s.is_empty()) else {
            return (self.attr("required").is_some(), d.checked(self.id));
        };
        let root = d.root(self.id);
        let form = d.form_owner(self.id);
        let mut required = self.attr("required").is_some();
        let mut checked = d.checked(self.id);
        if !(checked && required) {
            for id in d.descendants(root) {
                if id != self.id
                    && d.input_type(id, "radio")
                    && d.attr(id, "name") == Some(name)
                    && d.form_owner(id) == form
                {
                    required |= d.attr(id, "required").is_some();
                    checked |= d.checked(id);
                    if required && checked {
                        break;
                    }
                }
            }
        }
        (required, checked)
    }

    fn indeterminate(self) -> bool {
        let d = self.dom;
        if d.input_type(self.id, "checkbox") {
            d.form(self.id).is_some_and(|f| f.indeterminate)
        } else if d.input_type(self.id, "radio") {
            !self.radio_state().1
        } else {
            self.html("progress") && self.attr("value").is_none()
        }
    }

    fn submit_button(self) -> bool {
        if self.html("button") {
            !self.attr("type").is_some_and(|ty| ty.eq_ignore_ascii_case("button") || ty.eq_ignore_ascii_case("reset"))
        } else {
            self.dom.input_type(self.id, "submit") || self.dom.input_type(self.id, "image")
        }
    }

    fn default_control(self) -> bool {
        let d = self.dom;
        if d.input_type(self.id, "checkbox") || d.input_type(self.id, "radio") {
            return self.attr("checked").is_some();
        }
        if self.html("option") {
            return self.attr("selected").is_some();
        }
        if !self.submit_button() {
            return false;
        }
        let Some(form) = d.form_owner(self.id) else {
            return false;
        };
        d.descendants(d.root(form)).find(|&n| self.at(n).submit_button() && d.form_owner(n) == Some(form))
            == Some(self.id)
    }

    fn selects_value(self) -> bool {
        let d = self.dom;
        if self.attr("multiple").is_some() {
            return d.options(self.id).any(|opt| d.selected_state(opt));
        }
        let Some(opt) = d.single_selected(self.id) else {
            return false;
        };
        let size = self.attr("size").and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(1);
        size > 1
            || d.next_option(self.id, None) != Some(opt)
            || d.parent(opt) != Some(self.id)
            || !d.option_value(opt).is_empty()
    }

    fn control_validity(self) -> Option<bool> {
        let d = self.dom;
        let ty = if self.html("input") { d.input_kind(self.id) } else { "" };
        let textarea = self.html("textarea");
        let select = self.html("select");
        let is_editable_input = matches!(
            ty,
            "text"
                | "search"
                | "tel"
                | "url"
                | "email"
                | "password"
                | "number"
                | "date"
                | "month"
                | "week"
                | "time"
                | "datetime-local"
        );
        let state = d.form(self.id);
        let custom = state.is_some_and(|f| !f.custom_validity.is_empty());
        if matches!(ty, "hidden" | "button" | "reset" | "image")
            || ty.is_empty()
                && !textarea
                && !select
                && !self.submit_button()
                && (!custom || self.html("output") || self.html("button"))
            || d.disabled(self.id)
            || (textarea || is_editable_input) && self.attr("readonly").is_some()
            || d.ancestors(self.id).any(|id| d.is_html(id, "datalist"))
        {
            return None;
        }
        if custom {
            return Some(false);
        }
        let required = self.attr("required").is_some();
        if ty == "radio" {
            let (required, checked) = self.radio_state();
            return Some(!required || checked);
        }
        if select {
            return Some(!required || self.selects_value());
        }
        if ty == "checkbox" {
            return Some(!required || d.checked(self.id));
        }
        if ty == "file" {
            return Some(!required || state.is_some_and(|f| !f.files.is_empty()));
        }
        let typed_constraints = matches!(ty, "email" | "url") || is_range_control(ty) && ty != "range";
        let length_constraints = d.has_ui_state(self.id, UI_INTERACTED)
            && (textarea || matches!(ty, "text" | "search" | "tel" | "url" | "email" | "password"))
            && (self.attr("minlength").is_some() || self.attr("maxlength").is_some());
        if !typed_constraints && !length_constraints && !(required && self.allows_required()) {
            return Some(true);
        }
        let value = d.value(self.id);
        if value.is_empty() {
            return Some(!required || !self.allows_required());
        }
        if ty == "email" {
            let valid = if self.attr("multiple").is_some() {
                value.split(',').all(|v| valid_email(v.trim_matches(html_space)))
            } else {
                valid_email(&value)
            };
            if !valid {
                return Some(false);
            }
        } else if ty == "url" && url::Url::parse(&value).is_err() {
            return Some(false);
        }
        if is_range_control(ty) && ty != "range" {
            let Some(value) = numeric_input(ty, &value) else {
                return Some(false);
            };
            let (min, max) = self.range_bounds(ty);
            if range_excludes(ty, min, max, value) {
                return Some(false);
            }
            let step_attr = self.attr("step").unwrap_or("");
            if !step_attr.eq_ignore_ascii_case("any") {
                let scale = if matches!(ty, "time" | "datetime-local") { 60.0 } else { 1.0 };
                let step = numeric_input("number", step_attr).filter(|s| *s > 0.0).unwrap_or(scale);
                let base = min.or_else(|| self.attr("value").and_then(|v| numeric_input(ty, v))).unwrap_or(0.0);
                let count = (value - base) / step;
                if (count - count.round()).abs() > 1e-7 {
                    return Some(false);
                }
            }
        }
        if length_constraints {
            let parse_len = |attr| self.attr(attr).and_then(|s| s.trim().parse::<usize>().ok());
            let len = value.encode_utf16().count();
            if parse_len("minlength").is_some_and(|n| len < n) || parse_len("maxlength").is_some_and(|n| len > n) {
                return Some(false);
            }
        }
        // HTML pattern uses JavaScript RegExp syntax and is checked by core.js.
        Some(true)
    }

    fn validity(self) -> Option<bool> {
        let d = self.dom;
        if self.html("fieldset") {
            return Some(!d.descendants(self.id).any(|n| self.at(n).control_validity() == Some(false)));
        }
        if self.html("form") {
            return Some(
                !d.descendants(d.root(self.id))
                    .any(|n| self.at(n).control_validity() == Some(false) && d.form_owner(n) == Some(self.id)),
            );
        }
        self.control_validity()
    }

    fn range_bounds(self, ty: &str) -> (Option<f64>, Option<f64>) {
        let min = self.attr("min").and_then(|s| numeric_input(ty, s));
        let max = self.attr("max").and_then(|s| numeric_input(ty, s));
        if ty == "range" { (min.or(Some(0.0)), max.or(Some(100.0))) } else { (min, max) }
    }

    fn in_range(self) -> Option<bool> {
        if !self.html("input") {
            return None;
        }
        let ty = self.dom.input_kind(self.id);
        if !is_range_control(ty) {
            return None;
        }
        let (min, max) = self.range_bounds(ty);
        if min.is_none() && max.is_none() {
            return None;
        }
        if ty == "range" {
            return Some(true);
        }
        let value = numeric_input(ty, &self.dom.value(self.id));
        Some(!value.is_some_and(|value| range_excludes(ty, min, max, value)))
    }

    fn editable(self) -> bool {
        if self.html("input") || self.html("textarea") {
            return self.text_input(&[
                "text",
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
            ]) && self.attr("readonly").is_none()
                && !self.dom.disabled(self.id);
        }
        std::iter::once(self.id)
            .chain(self.dom.ancestors(self.id))
            .filter_map(|n| self.dom.attr(n, "contenteditable"))
            .find_map(|v| {
                if v.is_empty() || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("plaintext-only") {
                    Some(true)
                } else if v.eq_ignore_ascii_case("false") {
                    Some(false)
                } else {
                    None
                }
            })
            .unwrap_or(false)
    }
}

impl Element for DomEl<'_> {
    type Impl = MoteImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::new(self.dom.kind(self.id))
    }

    fn parent_element(&self) -> Option<Self> {
        let p = self.dom.parent(self.id)?;
        (self.dom.el(p).is_some() || self.virtual_scope == Some(p)).then(|| self.at(p))
    }

    fn parent_node_is_shadow_root(&self) -> bool {
        self.dom.parent(self.id).and_then(|n| self.dom.shadow_host(n)).is_some()
    }
    fn containing_shadow_host(&self) -> Option<Self> {
        self.dom.shadow_host(self.dom.root(self.id)).map(|n| self.at(n))
    }
    fn is_pseudo_element(&self) -> bool {
        false
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.siblings(self.dom.prev(self.id), Dom::prev)
    }
    fn next_sibling_element(&self) -> Option<Self> {
        self.siblings(self.dom.next(self.id), Dom::next)
    }

    fn first_element_child(&self) -> Option<Self> {
        let mut child = self.siblings(self.dom.first_child(self.id), Dom::next)?;
        if let Some(cutoff) = self.cutoff {
            if self.depth >= 96 {
                cutoff.set(true);
                return None;
            }
            child.depth += 1;
        }
        Some(child)
    }

    fn is_html_element_in_html_document(&self) -> bool {
        self.html_doc && self.dom.el(self.id).is_some_and(|el| el.name.ns == ns!(html))
    }

    fn has_local_name(&self, local: &str) -> bool {
        self.dom.el(self.id).is_some_and(|el| &*el.name.local == local)
    }
    fn has_namespace(&self, ns: &str) -> bool {
        self.dom.el(self.id).is_some_and(|el| &*el.name.ns == ns)
    }
    fn is_same_type(&self, other: &Self) -> bool {
        self.dom.el(self.id).zip(self.dom.el(other.id)).is_some_and(|(a, b)| a.name.expanded() == b.name.expanded())
    }

    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&Atom>,
        local: &Atom,
        operation: &AttrSelectorOperation<&AttrValue>,
    ) -> bool {
        self.dom.el(self.id).is_some_and(|el| {
            el.attrs.iter().any(|a| {
                &*a.name.local == local.as_ref()
                    && (match ns {
                        NamespaceConstraint::Any => true,
                        NamespaceConstraint::Specific(ns) => &*a.name.ns == ns.as_ref(),
                    })
                    && operation.eval_str(&a.value)
            })
        })
    }

    fn match_non_ts_pseudo_class(&self, pc: &Pseudo, context: &mut MatchingContext<MoteImpl>) -> bool {
        let d = self.dom;
        match pc {
            Pseudo::Checked => {
                (self.dom.input_type(self.id, "checkbox") || self.dom.input_type(self.id, "radio"))
                    && self.dom.checked(self.id)
                    || self.dom.option_selected(self.id)
            }
            Pseudo::Disabled => self.dom.disabled(self.id),
            Pseudo::Enabled => self.dom.can_disable(self.id) && !self.dom.disabled(self.id),
            Pseudo::Required => self.allows_required() && self.attr("required").is_some(),
            Pseudo::Optional => self.allows_required() && self.attr("required").is_none(),
            Pseudo::ReadOnly => !self.editable(),
            Pseudo::ReadWrite => self.editable(),
            Pseudo::PlaceholderShown => {
                self.attr("placeholder").is_some()
                    && self.text_input(&["text", "search", "tel", "url", "email", "password", "number"])
                    && self.dom.value(self.id).is_empty()
            }
            Pseudo::Focus => self.focus_matches(false),
            Pseudo::FocusVisible => d.focus_visible && self.focus_matches(false),
            Pseudo::FocusWithin => self.focus_matches(true),
            Pseudo::Target => self.target_node() == Some(self.id),
            Pseudo::TargetWithin => self.target_node().is_some_and(|n| d.contains(self.id, n)),
            Pseudo::Indeterminate => self.indeterminate(),
            Pseudo::Default => self.default_control(),
            Pseudo::Valid => self.validity() == Some(true),
            Pseudo::Invalid => self.validity() == Some(false),
            Pseudo::UserValid => d.has_ui_state(self.id, UI_INTERACTED) && self.validity() == Some(true),
            Pseudo::UserInvalid => d.has_ui_state(self.id, UI_INTERACTED) && self.validity() == Some(false),
            Pseudo::InRange => self.in_range() == Some(true),
            Pseudo::OutOfRange => self.in_range() == Some(false),
            Pseudo::Open => (self.html("details") || self.html("dialog")) && self.attr("open").is_some(),
            Pseudo::Closed => (self.html("details") || self.html("dialog")) && self.attr("open").is_none(),
            Pseudo::Modal => {
                self.html("dialog")
                    && d.has_ui_state(self.id, UI_MODAL)
                    && self.attr("open").is_some()
                    && d.connected(self.id)
            }
            Pseudo::PopoverOpen => {
                d.has_ui_state(self.id, UI_POPOVER) && self.attr("popover").is_some() && d.connected(self.id)
            }
            Pseudo::Lang(ranges) => {
                let language = self.language().unwrap_or("");
                ranges.iter().any(|range| language_matches(language, range))
            }
            Pseudo::Dir(dir) => self.direction() == *dir,
            Pseudo::HostContext(list) => {
                let mut current = Some(self.id);
                while let Some(n) = current {
                    if d.el(n).is_some()
                        && list.slice().iter().any(|selector| matches_selector(selector, 0, None, self.at(n), context))
                    {
                        return true;
                    }
                    current = d.owner_parent(n);
                }
                false
            }
            Pseudo::Defined => d.defined(self.id),
            Pseudo::Link | Pseudo::AnyLink => self.is_link(),
            Pseudo::Hover | Pseudo::Active | Pseudo::Visited | Pseudo::Unsupported(..) => false,
        }
    }

    fn match_pseudo_element(&self, _pe: &PseudoPart, _context: &mut MatchingContext<MoteImpl>) -> bool {
        false
    }
    fn apply_selector_flags(&self, _flags: ElementSelectorFlags) {}

    fn is_link(&self) -> bool {
        ((self.html("a") || self.html("area") || self.html("link")) && self.attr("href").is_some())
            || (self.dom.el(self.id).is_some_and(|el| el.name.ns == ns!(svg) && &*el.name.local == "a")
                && (self.attr("href").is_some() || self.dom.attr_ns(self.id, &ns!(xlink), "href").is_some()))
    }

    fn is_html_slot_element(&self) -> bool {
        self.html("slot")
    }
    fn assigned_slot(&self) -> Option<Self> {
        self.dom.slot_of(self.id).map(|n| self.at(n))
    }
    fn has_id(&self, id: &Atom, case: CaseSensitivity) -> bool {
        self.attr("id").is_some_and(|v| case.eq(v.as_bytes(), id.as_ref().as_bytes()))
    }
    fn has_class(&self, name: &Atom, case: CaseSensitivity) -> bool {
        self.attr("class").is_some_and(|v| v.split(html_space).any(|s| case.eq(s.as_bytes(), name.as_ref().as_bytes())))
    }
    fn has_custom_state(&self, _name: &Atom) -> bool {
        false
    }
    fn imported_part(&self, _name: &Atom) -> Option<Atom> {
        None
    }
    fn is_part(&self, _name: &Atom) -> bool {
        false
    }

    fn is_empty(&self) -> bool {
        !self.dom.children(self.id).any(|n| match self.dom.kind(n) {
            Kind::Element(_) => true,
            Kind::Text(data) | Kind::Cdata(data) => !data.is_empty(),
            _ => false,
        })
    }

    fn is_root(&self) -> bool {
        self.dom.parent(self.id).is_some_and(|p| matches!(self.dom.kind(p), Kind::Document(_)))
    }
    fn add_element_unique_hashes(&self, _filter: &mut BloomFilter) -> bool {
        false
    }
}

fn first_strong(text: &str) -> Option<Direction> {
    text.chars().find_map(|c| match c {
        '\u{200e}' => Some(Direction::Ltr),
        '\u{200f}' | '\u{061c}' => Some(Direction::Rtl),
        c if c.is_alphabetic() => Some(
            if matches!(c as u32,
                0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff
            ) {
                Direction::Rtl
            } else {
                Direction::Ltr
            },
        ),
        _ => None,
    })
}

fn language_matches(language: &str, range: &str) -> bool {
    if range.is_empty() || language.is_empty() {
        return language == range;
    }
    let mut tags = language.split('-');
    let mut ranges = range.split('-');
    let (Some(tag), Some(first)) = (tags.next(), ranges.next()) else {
        return false;
    };
    if first != "*" && !tag.eq_ignore_ascii_case(first) {
        return false;
    }
    for part in ranges {
        if part == "*" {
            continue;
        }
        loop {
            let Some(tag) = tags.next() else {
                return false;
            };
            if tag.eq_ignore_ascii_case(part) {
                break;
            }
            if tag.len() == 1 {
                return false;
            }
        }
    }
    true
}

fn percent_decode(src: &str) -> Cow<'_, str> {
    fn digit(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let Some(start) = src.as_bytes().iter().position(|&b| b == b'%') else {
        return Cow::Borrowed(src);
    };
    let mut bytes = Vec::with_capacity(src.len());
    bytes.extend_from_slice(&src.as_bytes()[..start]);
    let mut rest = &src.as_bytes()[start..];
    while let Some((&byte, tail)) = rest.split_first() {
        if let [hi, lo, after @ ..] = tail
            && byte == b'%'
            && let (Some(hi), Some(lo)) = (digit(*hi), digit(*lo))
        {
            bytes.push((hi << 4) | lo);
            rest = after;
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    match String::from_utf8(bytes) {
        Ok(s) => Cow::Owned(s),
        Err(err) => Cow::Owned(String::from_utf8_lossy(err.as_bytes()).into_owned()),
    }
}

fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&b))
        && domain.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn is_range_control(ty: &str) -> bool {
    matches!(ty, "number" | "range" | "date" | "month" | "week" | "time" | "datetime-local")
}

fn range_excludes(ty: &str, min: Option<f64>, max: Option<f64>, value: f64) -> bool {
    if ty == "time"
        && let (Some(min), Some(max)) = (min, max)
        && max < min
    {
        return value < min && value > max;
    }
    min.is_some_and(|n| value < n) || max.is_some_and(|n| value > n)
}

fn numeric_input(ty: &str, s: &str) -> Option<f64> {
    fn digits(s: &str, width: usize) -> Option<i64> {
        (s.len() == width && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
    }
    fn year(s: &str) -> Option<i64> {
        let y = digits(s, s.len())?;
        (s.len() >= 4 && (1..=999_999_999).contains(&y)).then_some(y)
    }
    fn day_number(y: i64, m: i64, d: i64) -> i64 {
        let y = y - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let year_in_era = y.rem_euclid(400);
        let month_from_march = if m > 2 { m - 3 } else { m + 9 };
        era * 146_097 + year_in_era * 365 + year_in_era / 4 - year_in_era / 100 + (153 * month_from_march + 2) / 5 + d
            - 1
            - 719_468
    }
    match ty {
        "date" | "month" => {
            let (y, rest) = s.split_once('-')?;
            let y = year(y)?;
            let (m, d) = if ty == "month" { (rest, "01") } else { rest.split_once('-')? };
            let m = digits(m, 2)?;
            let d = digits(d, 2)?;
            let days = match m {
                1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
                4 | 6 | 9 | 11 => 30,
                2 => {
                    if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) {
                        29
                    } else {
                        28
                    }
                }
                _ => return None,
            };
            if !(1..=days).contains(&d) {
                return None;
            }
            Some((if ty == "month" { (y - 1970) * 12 + m - 1 } else { day_number(y, m, d) }) as f64)
        }
        "week" => {
            let (y, week) = s.split_once("-W")?;
            let y = year(y)?;
            let week = digits(week, 2)?;
            let monday = |y| {
                let d = day_number(y, 1, 4);
                d - (d + 3).rem_euclid(7)
            };
            let first = monday(y);
            let next = monday(y + 1);
            if week == 0 || first + (week - 1) * 7 >= next {
                return None;
            }
            Some(((first + 3) / 7 + week - 1) as f64)
        }
        "time" => {
            let mut parts = s.split(':');
            let h = digits(parts.next()?, 2)?;
            let m = digits(parts.next()?, 2)?;
            if h >= 24 || m >= 60 {
                return None;
            }
            let rest = parts.next();
            if parts.next().is_some() {
                return None;
            }
            let seconds = if let Some(rest) = rest {
                let (sec, frac) = rest.split_once('.').map_or((rest, None), |(sec, frac)| (sec, Some(frac)));
                let sec = digits(sec, 2)?;
                if sec >= 60 {
                    return None;
                }
                if let Some(frac) = frac {
                    if !(1..=3).contains(&frac.len()) {
                        return None;
                    }
                    sec as f64 + digits(frac, frac.len())? as f64 / 10_u32.pow(frac.len() as u32) as f64
                } else {
                    sec as f64
                }
            } else {
                0.0
            };
            Some((h * 3600 + m * 60) as f64 + seconds)
        }
        "datetime-local" => {
            let (date, time) = s.split_once(['T', ' '])?;
            Some(numeric_input("date", date)? * 86_400.0 + numeric_input("time", time)?)
        }
        _ => {
            if s.starts_with('+') || s.split(['e', 'E']).next().is_some_and(|s| s.ends_with('.')) {
                return None;
            }
            s.parse::<f64>().ok().filter(|v| v.is_finite())
        }
    }
}

fn doc_mode(d: &Dom, root: NodeId) -> (bool, QuirksMode) {
    match d.document_of(root).map(|doc| d.kind(doc)) {
        Some(Kind::Document(info)) => {
            (info.content_type == "text/html", if info.quirks { QuirksMode::Quirks } else { QuirksMode::NoQuirks })
        }
        _ => (true, QuirksMode::NoQuirks),
    }
}

fn context(quirks: QuirksMode, caches: &mut SelectorCaches) -> MatchingContext<'_, MoteImpl> {
    MatchingContext::new(
        MatchingMode::Normal,
        None,
        caches,
        quirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    )
}

fn scoped(d: &Dom, root: NodeId) -> Option<NodeId> {
    if matches!(d.kind(root), Kind::Document(_)) { d.document_element(root) } else { Some(root) }
}

pub(super) struct MatchRun<'a> {
    root: NodeId,
    dom: &'a Dom,
    html_doc: bool,
    target: Cell<Option<(NodeId, Option<NodeId>)>>,
    quirks: QuirksMode,
    scope: Option<OpaqueElement>,
    host: Option<OpaqueElement>,
    cutoff: Cell<bool>,
    caches: SelectorCaches,
}

impl<'a> MatchRun<'a> {
    pub(super) fn for_scope(d: &'a Dom, root: NodeId) -> Self {
        Self::new(d, root, scoped(d, root))
    }

    pub(super) fn matches_in_known_scope(&mut self, el: NodeId, selector: &Selector<MoteImpl>) -> bool {
        if selector.is_part() {
            return false;
        }
        let virtual_scope = (selector.has_scope_selector()
            && matches!(self.dom.kind(self.root), Kind::Fragment { .. }))
        .then_some(self.root);
        self.test(
            el,
            selector,
            virtual_scope,
            self.host.is_some_and(|host| host == OpaqueElement::new(self.dom.kind(el))),
        )
    }

    fn new(d: &'a Dom, root: NodeId, scope: Option<NodeId>) -> Self {
        let (html_doc, quirks) = doc_mode(d, root);
        Self {
            root,
            dom: d,
            html_doc,
            quirks,
            target: Cell::new(None),
            scope: scope.map(|n| OpaqueElement::new(d.kind(n))),
            host: d.shadow_host(root).map(|n| OpaqueElement::new(d.kind(n))),
            cutoff: Cell::new(false),
            caches: SelectorCaches::default(),
        }
    }

    fn test(
        &mut self,
        id: NodeId,
        selector: &Selector<MoteImpl>,
        virtual_scope: Option<NodeId>,
        featureless: bool,
    ) -> bool {
        let el = DomEl {
            dom: self.dom,
            id,
            html_doc: self.html_doc,
            virtual_scope,
            target: &self.target,
            cutoff: Some(&self.cutoff),
            depth: 0,
        };
        let mut ctx = context(self.quirks, &mut self.caches);
        ctx.scope_element = self.scope;
        ctx.current_host = self.host;
        ctx.featureless = featureless;
        let result = matches_selector(selector, 0, None, el, &mut ctx);
        if !self.cutoff.replace(false) {
            return result;
        }

        // Servo's relative-selector subtree walk is recursive. For unusually deep
        // trees, replace those traversals with verified, iterative cache entries.
        self.caches = SelectorCaches::default();
        let mut list = Relatives(Vec::new());
        selector.visit(&mut list);
        let mut seen = (list.0.len() > 1).then(HashSet::new);
        for relative in &list.0 {
            if seen.as_mut().is_none_or(|seen| seen.insert(SelectorKey::new(&relative.selector))) {
                let mut ctx = context(self.quirks, &mut self.caches);
                ctx.scope_element = self.scope;
                ctx.current_host = self.host;
                let base = DomEl { cutoff: None, ..el };
                fill_relative_cache(base, self.root, relative, &mut ctx);
                if let Some(host) = base.dom.shadow_host(self.root) {
                    fill_relative_cache(base, base.dom.root(host), relative, &mut ctx);
                }
            }
        }
        let mut ctx = context(self.quirks, &mut self.caches);
        ctx.scope_element = self.scope;
        ctx.current_host = self.host;
        ctx.featureless = featureless;
        let result = matches_selector(selector, 0, None, el, &mut ctx);
        !self.cutoff.replace(false) && result
    }
}

struct Relatives(Vec<RelativeSelector<MoteImpl>>);
impl SelectorVisitor for Relatives {
    type Impl = MoteImpl;
    fn visit_simple_selector(&mut self, selector: &Component<MoteImpl>) -> bool {
        if let Component::NonTSPseudoClass(Pseudo::HostContext(list)) = selector {
            for inner in list.slice() {
                inner.visit(self);
            }
        }
        true
    }
    fn visit_relative_selector_list(&mut self, list: &[RelativeSelector<MoteImpl>]) -> bool {
        self.0.extend_from_slice(list);
        true
    }
}

fn fill_relative_cache(
    base: DomEl<'_>,
    root: NodeId,
    relative: &RelativeSelector<MoteImpl>,
    ctx: &mut MatchingContext<'_, MoteImpl>,
) {
    let d = base.dom;
    let hint = relative.match_hint;
    let simple = relative.selector.iter_raw_match_order().filter(|c| c.is_combinator()).count() == 1;
    let simple_match = |ctx: &mut MatchingContext<MoteImpl>, el| {
        matches!(
            matches_compound_selector_from(&relative.selector, 2, ctx, el),
            CompoundSelectorMatchingResult::FullyMatched
        )
    };
    let deep_last = |mut n| {
        while let Some(child) = d.last_child(n) {
            n = child;
        }
        n
    };
    let mut current = Some(deep_last(root));
    while let Some(id) = current {
        current = if id == root { None } else { d.prev(id).map(deep_last).or_else(|| d.parent(id)) };
        if d.el(id).is_none() {
            continue;
        }
        let el = base.at(id);
        let r = ctx.nest_for_relative_selector(el.opaque(), |ctx| {
            if simple {
                if hint.is_descendant_direction() {
                    let mut child = el.first_element_child();
                    while let Some(n) = child {
                        if simple_match(ctx, n)
                            || hint.is_subtree()
                                && ctx
                                    .selector_caches
                                    .relative_selector
                                    .lookup(n.opaque(), relative)
                                    .is_some_and(|result| result.matched())
                        {
                            return true;
                        }
                        child = n.next_sibling_element();
                    }
                } else if let Some(n) = el.next_sibling_element() {
                    return simple_match(ctx, n)
                        || !hint.is_next_sibling()
                            && ctx
                                .selector_caches
                                .relative_selector
                                .lookup(n.opaque(), relative)
                                .is_some_and(|result| result.matched());
                }
                return false;
            }
            let mut test = |n| {
                let node = base.at(n);
                d.el(n).is_some()
                    && matches_complex_selector(relative.selector.iter(), node, ctx, SubjectOrPseudoElement::Yes)
                        .to_bool(false)
            };
            if hint.is_descendant_direction() {
                if hint.is_subtree() { d.descendants(id).any(test) } else { d.children(id).any(test) }
            } else {
                let mut sibling = el.next_sibling_element();
                while let Some(n) = sibling {
                    if test(n.id) || hint.is_subtree() && d.descendants(n.id).any(&mut test) {
                        return true;
                    }
                    if hint.is_next_sibling() {
                        break;
                    }
                    sibling = n.next_sibling_element();
                }
                false
            }
        });
        ctx.selector_caches.relative_selector.add(
            el.opaque(),
            relative,
            if r { RelativeSelectorCachedMatch::Matched } else { RelativeSelectorCachedMatch::NotMatched },
        );
    }
}

pub fn match_one(d: &Dom, el: NodeId, selector: &Selector<MoteImpl>) -> bool {
    let root = if selector.is_slotted() {
        let Some(slot) = d.slot_of(el) else {
            return false;
        };
        d.root(slot)
    } else {
        d.root(el)
    };
    match_in_scope(d, el, selector, root)
}

pub fn match_in_scope(d: &Dom, el: NodeId, selector: &Selector<MoteImpl>, root: NodeId) -> bool {
    if d.el(el).is_none() || selector.is_part() {
        return false;
    }
    let host = d.shadow_host(root) == Some(el);
    let in_scope = if selector.is_slotted() {
        d.slot_of(el).is_some_and(|slot| d.root(slot) == root)
    } else {
        host || d.root(el) == root
    };
    in_scope && MatchRun::for_scope(d, root).matches_in_known_scope(el, selector)
}

const SELECTOR_CACHE_BYTES: usize = 128 * 1024;
const SELECTOR_CACHE_ENTRIES: usize = 256;

#[derive(Default)]
pub struct SelectorCache {
    parsed: HashMap<Rc<str>, Result<SelectorList<MoteImpl>, SelError>>,
    order: VecDeque<Rc<str>>,
    bytes: usize,
}

impl SelectorCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn compiled(&mut self, sel: &str) -> Result<SelectorList<MoteImpl>, SelError> {
        if sel.len() > 16 * 1024 {
            return parse_list(sel);
        }
        if let Some(compiled) = self.parsed.get(sel) {
            return compiled.clone();
        }
        while self.parsed.len() >= SELECTOR_CACHE_ENTRIES || self.bytes + sel.len() > SELECTOR_CACHE_BYTES {
            if let Some(old) = self.order.pop_front() {
                self.bytes -= old.len();
                self.parsed.remove(old.as_ref());
            }
        }
        let key: Rc<str> = Rc::from(sel);
        self.bytes += key.len();
        let compiled = parse_list(sel);
        self.parsed.insert(key.clone(), compiled.clone());
        self.order.push_back(key);
        compiled
    }

    pub fn query(&mut self, d: &Dom, root: NodeId, sel: &str) -> Result<Option<NodeId>, SelError> {
        self.query_into(d, root, sel, |_| true)
    }

    pub fn query_all(&mut self, d: &Dom, root: NodeId, sel: &str) -> Result<Vec<NodeId>, SelError> {
        let mut nodes = Vec::new();
        self.query_into(d, root, sel, |n| {
            nodes.push(n);
            false
        })?;
        Ok(nodes)
    }

    fn query_into(
        &mut self,
        d: &Dom,
        root: NodeId,
        sel: &str,
        mut found: impl FnMut(NodeId) -> bool,
    ) -> Result<Option<NodeId>, SelError> {
        let tree = d.root(root);
        if let Some((prefix, ident)) = fast_selector(sel.trim_matches(html_space)) {
            let (html, quirks) = doc_mode(d, tree);
            let case = quirks.classes_and_ids_case_sensitivity();
            if prefix == b'#' && case == CaseSensitivity::CaseSensitive {
                return Ok(d.visit_id(root, ident, found));
            }
            return Ok(d
                .descendant_elements(root)
                .find_map(|(n, el)| (fast_matches(el, prefix, ident, html, case) && found(n)).then_some(n)));
        }
        if let Some((items, count)) = fast_selector_list(sel) {
            let (html, quirks) = doc_mode(d, tree);
            let case = quirks.classes_and_ids_case_sensitivity();
            return Ok(d.descendant_elements(root).find_map(|(n, el)| {
                (items[..count].iter().any(|&(prefix, ident)| fast_matches(el, prefix, ident, html, case)) && found(n))
                    .then_some(n)
            }));
        }
        let parsed = self.compiled(sel)?;
        let mut run = MatchRun::new(d, tree, scoped(d, root));
        if let [selector] = parsed.slice()
            && run.quirks.classes_and_ids_case_sensitivity() == CaseSensitivity::CaseSensitive
            && !selector.has_pseudo_element()
            && !selector.is_slotted()
            && !selector.is_part()
            && let Some(id) = selector
                .iter_raw_match_order()
                .take_while(|component| !component.is_combinator())
                .find_map(|component| if let Component::ID(id) = component { Some(id) } else { None })
        {
            let virtual_scope =
                (selector.has_scope_selector() && matches!(d.kind(root), Kind::Fragment { .. })).then_some(root);
            return Ok(d.visit_id(root, id.as_ref(), |n| run.test(n, selector, virtual_scope, false) && found(n)));
        }
        let fragment = matches!(d.kind(root), Kind::Fragment { .. }).then_some(root);
        Ok(d.descendant_elements(root).find_map(|(n, _)| {
            (parsed.slice().iter().any(|sel| {
                if sel.is_slotted() || sel.has_pseudo_element() {
                    return false;
                }
                run.test(n, sel, fragment.filter(|_| sel.has_scope_selector()), false)
            }) && found(n))
            .then_some(n)
        }))
    }

    pub fn matches(&mut self, d: &Dom, el: NodeId, sel: &str) -> Result<bool, SelError> {
        let root = d.root(el);
        if let Some((prefix, ident)) = fast_selector(sel.trim_matches(html_space)) {
            let (html, quirks) = doc_mode(d, root);
            return Ok(d
                .el(el)
                .is_some_and(|el| fast_matches(el, prefix, ident, html, quirks.classes_and_ids_case_sensitivity())));
        }
        let list = self.compiled(sel)?;
        let mut run = MatchRun::new(d, root, Some(el));
        Ok(d.el(el).is_some()
            && list
                .slice()
                .iter()
                .any(|sel| !sel.is_slotted() && !sel.has_pseudo_element() && run.test(el, sel, None, false)))
    }

    pub fn closest(&mut self, d: &Dom, el: NodeId, sel: &str) -> Result<Option<NodeId>, SelError> {
        let root = d.root(el);
        if let Some((prefix, ident)) = fast_selector(sel.trim_matches(html_space)) {
            let (html, quirks) = doc_mode(d, root);
            let case = quirks.classes_and_ids_case_sensitivity();
            return Ok(std::iter::once(el)
                .chain(d.ancestors(el))
                .find(|&n| d.el(n).is_some_and(|el| fast_matches(el, prefix, ident, html, case))));
        }
        let list = self.compiled(sel)?;
        let mut run = MatchRun::new(d, root, Some(el));
        Ok(std::iter::once(el).chain(d.ancestors(el)).find(|&n| {
            d.el(n).is_some()
                && list
                    .slice()
                    .iter()
                    .any(|sel| !sel.is_slotted() && !sel.has_pseudo_element() && run.test(n, sel, None, false))
        }))
    }
}

fn fast_matches(el: &super::Element, prefix: u8, ident: &str, html: bool, case: CaseSensitivity) -> bool {
    let attr = |name: &str| el.attrs.iter().find(|a| a.name.ns == ns!() && &*a.name.local == name).map(|a| &*a.value);
    let html = html && el.name.ns == ns!(html);
    let matches_name = |name: &str| {
        if html {
            name.len() == ident.len() && name.bytes().zip(ident.bytes()).all(|(a, b)| a == b.to_ascii_lowercase())
        } else {
            name == ident
        }
    };
    match prefix {
        b'#' => attr("id").is_some_and(|v| case.eq(v.as_bytes(), ident.as_bytes())),
        b'.' => attr("class").is_some_and(|v| v.split(html_space).any(|s| case.eq(s.as_bytes(), ident.as_bytes()))),
        b'[' => el.attrs.iter().any(|a| a.name.ns == ns!() && matches_name(&a.name.local)),
        _ => matches_name(&el.name.local),
    }
}

fn fast_selector_list(sel: &str) -> Option<([(u8, &str); 4], usize)> {
    let (first, rest) = sel.split_once(',')?;
    let mut items = [(0, ""); 4];
    items[0] = fast_selector(first.trim_matches(html_space))?;
    let mut count = 1;
    for part in rest.split(',') {
        *items.get_mut(count)? = fast_selector(part.trim_matches(html_space))?;
        count += 1;
    }
    Some((items, count))
}

fn fast_selector(sel: &str) -> Option<(u8, &str)> {
    let prefix = sel.as_bytes().first().copied()?;
    let (prefix, ident) = match prefix {
        b'#' | b'.' => (prefix, &sel[1..]),
        b'[' => (prefix, sel[1..].strip_suffix(']')?.trim_matches(html_space)),
        _ => (0, sel),
    };
    let mut bytes = ident.bytes();
    let first = bytes.next()?;
    (matches!(first, b'a'..=b'z' | b'A'..=b'Z' | b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some((prefix, ident))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{
        SharedDom,
        parse::{html_name, parse_fragment},
    };

    fn document(html: &str, url: &str) -> (SharedDom, NodeId) {
        let d = SharedDom::default();
        let doc = d.borrow_mut().new_document(url);
        let mut parser = super::super::parse::DocParser::new(d.clone(), doc, false);
        parser.feed(html);
        parser.end();
        assert_eq!(parser.step(), super::super::parse::Step::Done);
        (d, doc)
    }

    #[test]
    fn nonrendered_standard_selectors_do_not_invalidate_a_selector_list() {
        let (d, doc) = document("<main class='winner'><video></video></main>", "about:blank");
        let d = d.borrow();
        let mut s = SelectorCache::new();
        let list = ".winner, :fullscreen, :autofill, :-webkit-autofill, video:playing, video:paused, :picture-in-picture, \
            main::first-line, main::selection, main::-webkit-scrollbar-thumb:hover, main::highlight(hello), main::part(segment)";
        assert_eq!(s.query_all(&d, doc, list).unwrap(), s.query_all(&d, doc, ".winner").unwrap());
        assert!(s.query(&d, doc, ":mote-invented").is_err());
        assert!(s.query(&d, doc, "main::mote-invented").is_err());
        assert!(s.query(&d, doc, "main:dir(sideways)").is_err());
        assert!(s.query(&d, doc, "main::before(heading)").is_err());
        let mut styles = crate::dom::style::Style::new();
        let winner = s.query(&d, doc, ".winner").unwrap().unwrap();
        styles.set_sheet(winner, doc, &format!("{list} {{ display: none }}"), "");
        assert_eq!(styles.computed(&d, winner, "display"), "none");
    }

    #[test]
    fn target_and_focus_pseudos_follow_current_document_and_focus_modality() {
        let (d, doc) = document(
            "<main><span id='a b'></span><a name=legacy></a><input id=edit></main>",
            "https://example.test/#a%20b",
        );
        let mut d = d.borrow_mut();
        let mut s = SelectorCache::new();
        assert_eq!(s.query(&d, doc, ":target").unwrap(), d.by_id(doc, "a b"));
        assert!(s.query(&d, doc, "main:target-within").unwrap().is_some());
        let style_version = d.style_version();
        d.set_document_url(doc, "https://example.test/#legacy");
        assert!(d.style_version() > style_version);
        assert_eq!(s.query(&d, doc, ":target").unwrap(), s.query(&d, doc, "[name=legacy]").unwrap());
        let input = d.by_id(doc, "edit").unwrap();
        d.set_focus(Some(input));
        assert_eq!(s.query(&d, doc, "main:focus-within > input:focus-visible").unwrap(), Some(input));
        d.set_focus_visible(false);
        assert_eq!(s.query(&d, doc, ":focus-visible").unwrap(), None);
        assert_eq!(s.query(&d, doc, "input:focus").unwrap(), Some(input));
        let mut styles = crate::dom::style::Style::new();
        styles.set_sheet(input, doc, "main:target-within { display: none }", "");
        let main = s.query(&d, doc, "main").unwrap().unwrap();
        assert_eq!(styles.computed(&d, main, "display"), "none");
        d.set_document_url(doc, "https://example.test/#missing");
        assert_eq!(s.query(&d, doc, ":target").unwrap(), None);
        assert_ne!(styles.computed(&d, main, "display"), "none");
    }

    #[test]
    fn modal_popover_open_and_language_pseudos_match_compound_selectors() {
        let (d, doc) = document(
            "<main lang=en-Latn-US><dialog open id=modal></dialog><details id=details></details>\
             <div id=pop popover dir=auto><span dir=ltr>skip</span> שלום <b id=rtl></b></div></main>",
            "about:blank",
        );
        let mut d = d.borrow_mut();
        let mut s = SelectorCache::new();
        let dialog = d.by_id(doc, "modal").unwrap();
        let pop = d.by_id(doc, "pop").unwrap();
        let rtl = d.by_id(doc, "rtl").unwrap();
        assert_eq!(s.query(&d, doc, "dialog:open").unwrap(), Some(dialog));
        assert_eq!(s.query(&d, doc, "dialog:modal").unwrap(), None);
        assert_eq!(s.query(&d, doc, "details:closed").unwrap(), d.by_id(doc, "details"));
        d.set_modal(dialog, true);
        d.set_popover_open(pop, true);
        assert_eq!(s.query(&d, doc, "main:lang(fr, 'en-US') > dialog:modal:open").unwrap(), Some(dialog));
        assert_eq!(s.query(&d, doc, "[popover]:popover-open > b:dir(rtl)").unwrap(), Some(rtl));
        d.remove_attr(dialog, "open");
        d.remove_attr(pop, "popover");
        assert_eq!(s.query(&d, doc, ":modal, :popover-open").unwrap(), None);
        let mut styles = crate::dom::style::Style::new();
        styles.set_sheet(pop, doc, "b:dir(rtl) { display: none }", "");
        assert_eq!(styles.computed(&d, rtl, "display"), "none");
        let text = d.children(pop).find(|&n| matches!(d.kind(n), Kind::Text(_))).unwrap();
        d.set_text(text, "Latin");
        assert_ne!(styles.computed(&d, rtl, "display"), "none");
    }

    #[test]
    fn constraint_and_default_pseudos_reflect_live_form_state() {
        let (d, doc) = document(
            "<form><input id=amount type=number min=1 max=10 value=12 required><input id=check type=checkbox checked>\
             <input type=radio name=group><input type=radio name=group required><progress></progress>\
             <button id=first>one</button><button id=second>two</button></form>",
            "about:blank",
        );
        let mut d = d.borrow_mut();
        let mut s = SelectorCache::new();
        let amount = d.by_id(doc, "amount").unwrap();
        let check = d.by_id(doc, "check").unwrap();
        d.form_mut(check).indeterminate = true;
        assert_eq!(s.query_all(&d, doc, ":indeterminate").unwrap().len(), 4);
        assert_eq!(s.query(&d, doc, "#amount:invalid:out-of-range:read-write").unwrap(), Some(amount));
        assert!(s.query(&d, doc, "form:invalid").unwrap().is_some());
        assert_eq!(s.query(&d, doc, ":user-invalid").unwrap(), None);
        d.mark_user_interaction(amount);
        assert_eq!(s.query(&d, doc, "#amount:user-invalid").unwrap(), Some(amount));
        let mut styles = crate::dom::style::Style::new();
        styles.set_sheet(amount, doc, "#amount:invalid { display: none }", "");
        assert_eq!(styles.computed(&d, amount, "display"), "none");
        d.set_value(amount, "3");
        assert_ne!(styles.computed(&d, amount, "display"), "none");
        assert_eq!(s.query(&d, doc, "#amount:user-valid:in-range").unwrap(), Some(amount));
        d.set_custom_validity(amount, "invalid from script");
        assert_eq!(s.query(&d, doc, "#amount:user-invalid:in-range").unwrap(), Some(amount));
        d.set_checked(check, false);
        assert_eq!(s.query(&d, doc, "#check:default:not(:checked)").unwrap(), Some(check));
        assert_eq!(s.query(&d, doc, "button:default").unwrap(), d.by_id(doc, "first"));
        let form = d.form_owner(amount).unwrap();
        d.reset_form(form);
        d.set_value(amount, "3");
        assert_eq!(s.query(&d, doc, "#amount:invalid:not(:user-invalid)").unwrap(), Some(amount));
    }

    #[test]
    fn matches_relative_nth_of_negation_and_live_form_state() {
        let d = SharedDom::default();
        let root = parse_fragment(
            &d,
            "<ul><li class=a><input type=checkbox checked><li class=b><li class=a><li class=a id=last><input type=checkbox checked></ul>",
            &html_name("div"),
        );
        let mut s = SelectorCache::new();
        let mut d = d.borrow_mut();
        let last = s.query(&d, root, "#last").unwrap().unwrap();
        let input = s.query(&d, last, ":checked").unwrap().unwrap();
        assert_eq!(s.query_all(&d, root, "li:has(> :checked):not(.b):nth-child(2n+1 of .a)").unwrap().len(), 2);
        d.set_checked(input, false);
        assert_eq!(s.query_all(&d, root, "li:has(> :checked):not(.b):nth-child(2n+1 of .a)").unwrap().len(), 1);
    }

    #[test]
    fn matching_a_deep_has_selector_does_not_use_native_stack_for_tree_depth() {
        let mut d = Dom::new();
        let root = d.new_fragment();
        let start = d.new_element(html_name("div"));
        d.set_attr(start, "id", "start");
        d.append(root, start);
        let mut parent = start;
        for _ in 0..2048 {
            let el = d.new_element(html_name("span"));
            d.append(parent, el);
            parent = el;
        }
        let last = d.new_element(html_name("em"));
        d.set_attr(last, "class", "last");
        d.append(parent, last);
        let mut s = SelectorCache::new();
        assert_eq!(s.query(&d, root, "#start:has(.last)").unwrap(), d.by_id(root, "start"));
        assert_eq!(s.query(&d, root, "#start:has(.absent)").unwrap(), None);
    }

    #[test]
    fn fast_selector_paths_respect_scopes_duplicate_ids_and_quirks() {
        let (d, doc) = document(
            "<!doctype html><main><b id=dup class=Child></b><i><b id=dup class=Child></b></i></main><b id=dup></b>",
            "about:blank",
        );
        let d = d.borrow();
        let mut query = SelectorCache::new();
        let main = query.query(&d, doc, "main").unwrap().unwrap();
        let nodes = query.query_all(&d, main, "b#dup.Child").unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(query.query_all(&d, main, "#dup > b").unwrap(), []);
        assert_eq!(query.query_all(&d, main, "b, i, b").unwrap(), [nodes[0], d.parent(nodes[1]).unwrap(), nodes[1]]);
        assert_eq!(query.query_all(&d, main, "[ CLASS ]").unwrap(), nodes);
        assert_eq!(query.query_all(&d, main, "b, [class]").unwrap(), nodes);
        assert_eq!(query.closest(&d, nodes[1], "[CLASS]").unwrap(), Some(nodes[1]));
        assert!(query.query_all(&d, main, "b, i,").is_err());
        assert!(!query.matches(&d, nodes[0], ".child").unwrap());
        assert_eq!(query.closest(&d, nodes[1], "MAIN").unwrap(), Some(main));
        let (d, doc) = document("<b id=Dup class=Child></b>", "about:blank");
        let d = d.borrow();
        let b = query.query(&d, doc, "b#dup.child").unwrap().unwrap();
        assert!(query.matches(&d, b, ".child").unwrap());
    }

    #[test]
    fn shadow_styles_only_cross_at_host_and_slotted_selectors() {
        let mut d = Dom::new();
        let doc = d.new_document("about:blank");
        let host = d.new_element(html_name("section"));
        let theme = d.new_element(html_name("main"));
        d.append(doc, theme);
        d.append(theme, host);
        d.set_attr(theme, "class", "theme");
        d.set_attr(host, "class", "outside");
        let inner = d.new_element(html_name("span"));
        let light = d.new_element(html_name("p"));
        let slot = d.new_element(html_name("slot"));
        let shadow = d.attach_shadow(host, crate::dom::ShadowMode::Open).unwrap();
        d.append(shadow, inner);
        d.append(shadow, slot);
        d.append(host, light);
        let matches = |id, selector| match_in_scope(&d, id, &parse_list(selector).unwrap().slice()[0], shadow);
        assert!(!matches(inner, ".outside span"));
        assert!(matches(inner, ":host(.outside) > span"));
        assert!(matches(host, ":host(.outside)"));
        assert!(matches(inner, ":host-context(.theme) > span:first-child"));
        assert!(!matches(inner, ":host-context(.theme) > span:only-child"));
        assert!(matches(host, ":host-context(.theme)"));
        assert!(!matches(inner, ":host-context(.absent) > span"));
        assert!(matches(light, "slot::slotted(p)"));
        assert!(!matches(light, "p"));
        let mut cache = SelectorCache::new();
        assert_eq!(cache.query(&d, doc, "span").unwrap(), None);
        assert_eq!(cache.query(&d, doc, ":host-context(.theme)").unwrap(), None);
        assert_eq!(cache.query(&d, shadow, "p").unwrap(), None);
        assert!(parse_list(":host-context(.theme > .other)").is_err());
        assert!(parse_list(":host-context(:mote-invented)").is_err());
        assert!(parse_list(":-mote-host-context(.theme)").is_err());
        let specificity = |text| parse_list(text).unwrap().slice()[0].specificity();
        assert_eq!(specificity(":host-context(.theme) > span"), specificity(":host(.theme) > span"));
    }
}
