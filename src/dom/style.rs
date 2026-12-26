use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hash, Hasher};
use std::ops::{Deref, Range};
use std::rc::{Rc, Weak};

use cssparser::{Delimiter, ParseError, Parser, ToCss, Token, parse_important};
use html5ever::{LocalName, ns};
use selectors::parser::{Component, Selector, SelectorList};

use super::select::{MatchRun, MoteImpl, Pseudo, parse_list, parse_nested_list};
use super::{Dom, Kind, NodeId, StyleChange, UI_POPOVER};

const BLOCK_DEPTH: u8 = 24;
const RULE_DEPTH: usize = 16;
const SELECTOR_COST: usize = 384;
const VAR_DEPTH: usize = 24;
const VAR_NODE_BUDGET: usize = 1024;
const VAR_BYTES: usize = 64 * 1024;
const INSERTED: u32 = 1 << 31;

fn with_parser<'i, T>(text: &'i str, f: impl FnOnce(&mut Parser<'i>) -> T) -> T {
    let mut p = Parser::new(text);
    p.set_nested_block_limit(BLOCK_DEPTH);
    f(&mut p)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum Prop {
    Display,
    Visibility,
    Opacity,
    Pointer,
    ContentVisibility,
    Position,
    Overflow,
    Clip,
    ClipPath,
    Width,
    Height,
    WhiteSpace,
    TextTransform,
    Content,
    ZIndex,
}

impl Prop {
    const COUNT: usize = Self::ZIndex as usize + 1;
    const FACTS: u32 = Self::Display.bit()
        | Self::Visibility.bit()
        | Self::Opacity.bit()
        | Self::Pointer.bit()
        | Self::ContentVisibility.bit();

    fn named(name: &str) -> Option<Self> {
        Some(cssparser::match_ignore_ascii_case! { name,
            "display" => Self::Display, "visibility" => Self::Visibility,
            "opacity" => Self::Opacity, "pointer-events" => Self::Pointer,
            "content-visibility" => Self::ContentVisibility, "position" => Self::Position,
            "overflow" => Self::Overflow, "clip" => Self::Clip, "clip-path" => Self::ClipPath,
            "width" => Self::Width, "height" => Self::Height, "white-space" => Self::WhiteSpace,
            "text-transform" => Self::TextTransform, "content" => Self::Content,
            "z-index" => Self::ZIndex, _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Visibility => "visibility",
            Self::Opacity => "opacity",
            Self::Pointer => "pointer-events",
            Self::ContentVisibility => "content-visibility",
            Self::Position => "position",
            Self::Overflow => "overflow",
            Self::Clip => "clip",
            Self::ClipPath => "clip-path",
            Self::Width => "width",
            Self::Height => "height",
            Self::WhiteSpace => "white-space",
            Self::TextTransform => "text-transform",
            Self::Content => "content",
            Self::ZIndex => "z-index",
        }
    }

    const fn bit(self) -> u32 {
        1 << self as u8
    }

    fn inherits(self) -> bool {
        matches!(self, Self::Visibility | Self::Pointer | Self::WhiteSpace | Self::TextTransform)
    }

    fn initial(self) -> Value {
        Value::Keyword(match self {
            Self::Display => Key::Inline,
            Self::Visibility | Self::ContentVisibility | Self::Overflow => Key::Visible,
            Self::Opacity => return Value::Number(1.0),
            Self::Pointer | Self::Clip | Self::Width | Self::Height | Self::ZIndex => Key::Auto,
            Self::Position => Key::Static,
            Self::ClipPath | Self::TextTransform => Key::None,
            Self::WhiteSpace | Self::Content => Key::Normal,
        })
    }
}

macro_rules! keywords {
    ($name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        #[repr(u8)]
        enum $name { $($variant),+ }
        impl $name {
            fn parse(s: &str) -> Option<Self> {
                Some(cssparser::match_ignore_ascii_case! { s, $($s => Self::$variant,)+ _ => return None })
            }
            fn text(self) -> &'static str { match self { $(Self::$variant => $s),+ } }
        }
    };
}

keywords! { Key {
    None => "none", Auto => "auto", Normal => "normal", Initial => "initial", Inherit => "inherit",
    Unset => "unset", Revert => "revert", RevertLayer => "revert-layer",
    Block => "block", Inline => "inline", InlineBlock => "inline-block", Contents => "contents",
    Flex => "flex", InlineFlex => "inline-flex", Grid => "grid", InlineGrid => "inline-grid",
    WebkitBox => "-webkit-box", WebkitInlineBox => "-webkit-inline-box",
    FlowRoot => "flow-root", ListItem => "list-item", Flow => "flow",
    Table => "table", InlineTable => "inline-table", TableRow => "table-row", TableCell => "table-cell",
    TableCaption => "table-caption", TableHeaderGroup => "table-header-group",
    TableFooterGroup => "table-footer-group", TableRowGroup => "table-row-group",
    TableColumn => "table-column", TableColumnGroup => "table-column-group",
    Ruby => "ruby", RubyBase => "ruby-base", RubyText => "ruby-text",
    RubyBaseContainer => "ruby-base-container", RubyTextContainer => "ruby-text-container",
    Visible => "visible", Hidden => "hidden", Collapse => "collapse",
    VisiblePainted => "visiblepainted", Painted => "painted", VisibleFill => "visiblefill",
    Fill => "fill", VisibleStroke => "visiblestroke", Stroke => "stroke", All => "all",
    BoundingBox => "bounding-box", Static => "static", Relative => "relative", Absolute => "absolute",
    Fixed => "fixed", Sticky => "sticky", Clip => "clip", Scroll => "scroll", Overlay => "overlay",
    MinContent => "min-content", MaxContent => "max-content", FitContent => "fit-content",
    Stretch => "stretch", Nowrap => "nowrap", Pre => "pre", PreWrap => "pre-wrap",
    PreLine => "pre-line", BreakSpaces => "break-spaces", CollapseSpace => "preserve",
    Wrap => "wrap", PreserveBreaks => "preserve-breaks", PreserveSpaces => "preserve-spaces",
    Uppercase => "uppercase", Lowercase => "lowercase", Capitalize => "capitalize",
    FullWidth => "full-width", FullSizeKana => "full-size-kana", MathAuto => "math-auto",
} }

impl Key {
    fn global(self) -> bool {
        matches!(self, Self::Initial | Self::Inherit | Self::Unset | Self::Revert | Self::RevertLayer)
    }

    fn allowed(self, prop: Prop) -> bool {
        use Key::*;
        self.global()
            || match prop {
                Prop::Display => matches!(
                    self,
                    None | Contents
                        | Inline
                        | Block
                        | InlineBlock
                        | FlowRoot
                        | Flex
                        | InlineFlex
                        | Grid
                        | InlineGrid
                        | WebkitBox
                        | WebkitInlineBox
                        | ListItem
                        | Table
                        | InlineTable
                        | TableRow
                        | TableCell
                        | TableCaption
                        | TableHeaderGroup
                        | TableFooterGroup
                        | TableRowGroup
                        | TableColumn
                        | TableColumnGroup
                        | Ruby
                        | RubyBase
                        | RubyText
                        | RubyBaseContainer
                        | RubyTextContainer
                ),
                Prop::Visibility => matches!(self, Visible | Hidden | Collapse),
                Prop::Opacity => false,
                Prop::Pointer => matches!(
                    self,
                    Auto | None
                        | Visible
                        | VisiblePainted
                        | Painted
                        | VisibleFill
                        | Fill
                        | VisibleStroke
                        | Stroke
                        | All
                        | BoundingBox
                ),
                Prop::ContentVisibility => matches!(self, Visible | Auto | Hidden),
                Prop::Position => matches!(self, Static | Relative | Absolute | Fixed | Sticky),
                Prop::Overflow => matches!(self, Visible | Hidden | Clip | Scroll | Auto | Overlay),
                Prop::Clip | Prop::ZIndex => self == Auto,
                Prop::ClipPath => self == None,
                Prop::Width | Prop::Height => matches!(self, Auto | MinContent | MaxContent | FitContent | Stretch),
                Prop::WhiteSpace => matches!(
                    self,
                    Normal
                        | Nowrap
                        | Pre
                        | PreWrap
                        | PreLine
                        | BreakSpaces
                        | Collapse
                        | CollapseSpace
                        | Wrap
                        | PreserveBreaks
                        | PreserveSpaces
                ),
                Prop::TextTransform => {
                    matches!(self, None | Uppercase | Lowercase | Capitalize | FullWidth | FullSizeKana | MathAuto)
                }
                Prop::Content => matches!(self, Normal | None),
            }
    }

    fn blocks(self) -> bool {
        !matches!(
            self,
            Self::None
                | Self::Contents
                | Self::Inline
                | Self::InlineBlock
                | Self::InlineFlex
                | Self::InlineGrid
                | Self::WebkitInlineBox
                | Self::InlineTable
                | Self::Ruby
                | Self::RubyBase
                | Self::RubyText
                | Self::RubyBaseContainer
                | Self::RubyTextContainer
                | Self::TableCell
        )
    }
}

#[derive(Clone)]
enum Value {
    Keyword(Key),
    Number(f32),
    Integer(i32),
    Length(f32, CssUnit),
    Text(Box<str>),
    Var(Box<str>),
}

impl Value {
    fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Keyword(k) => Cow::Borrowed(k.text()),
            Self::Number(n) => Cow::Owned(n.to_string()),
            Self::Integer(n) => Cow::Owned(n.to_string()),
            Self::Length(n, unit) => Cow::Owned(format!("{n}{}", unit.text())),
            Self::Text(s) | Self::Var(s) => Cow::Borrowed(s),
        }
    }

    fn key(&self) -> Option<Key> {
        match self {
            Self::Keyword(k) => Some(*k),
            _ => None,
        }
    }
}

keywords! { CssUnit {
    Px => "px", Em => "em", Rem => "rem", Ex => "ex", Ch => "ch", Cap => "cap",
    Lh => "lh", Rlh => "rlh", Ic => "ic", Rex => "rex", Rch => "rch", Ric => "ric",
    Vw => "vw", Vh => "vh", Vi => "vi", Vb => "vb", Vmin => "vmin", Vmax => "vmax",
    Svw => "svw", Svh => "svh", Svi => "svi", Svb => "svb", Svmin => "svmin", Svmax => "svmax",
    Lvw => "lvw", Lvh => "lvh", Lvi => "lvi", Lvb => "lvb", Lvmin => "lvmin", Lvmax => "lvmax",
    Dvw => "dvw", Dvh => "dvh", Dvi => "dvi", Dvb => "dvb", Dvmin => "dvmin", Dvmax => "dvmax",
    Cm => "cm", Mm => "mm", Q => "q", In => "in", Pc => "pc", Pt => "pt",
    Cqw => "cqw", Cqh => "cqh", Cqi => "cqi", Cqb => "cqb", Cqmin => "cqmin", Cqmax => "cqmax",
} }

fn display_pair(a: Key, b: Key) -> Option<Key> {
    use Key::*;
    Some(match (a, b) {
        (Block, Flow) | (Flow, Block) => Block,
        (Inline, Flow) | (Flow, Inline) => Inline,
        (Block, FlowRoot) | (FlowRoot, Block) => FlowRoot,
        (Inline, FlowRoot) | (FlowRoot, Inline) => InlineBlock,
        (Block, Flex) | (Flex, Block) => Flex,
        (Inline, Flex) | (Flex, Inline) => InlineFlex,
        (Block, Grid) | (Grid, Block) => Grid,
        (Inline, Grid) | (Grid, Inline) => InlineGrid,
        (Block, Table) | (Table, Block) => Table,
        (Inline, Table) | (Table, Inline) => InlineTable,
        (Block | Flow | FlowRoot, ListItem) | (ListItem, Block | Flow | FlowRoot) => ListItem,
        (Inline, Ruby) | (Ruby, Inline) => Ruby,
        _ => return Option::None,
    })
}

fn scan_value(p: &mut Parser<'_>, allow_braces: bool, found_var: &mut bool) -> Result<(), ParseError<()>> {
    while let Ok(token) = p.next() {
        if token.is_parse_error() || (!allow_braces && matches!(token, Token::CurlyBracketBlock)) {
            return Err(ParseError::custom(()));
        }
        let block = match token {
            Token::Function(name) => {
                *found_var |= name.eq_ignore_ascii_case("var");
                true
            }
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => true,
            _ => false,
        };
        if block {
            p.parse_nested_block(|p| scan_value(p, allow_braces, found_var))?;
        }
    }
    Ok(())
}

fn parsed_value(prop: Prop, raw: &str, var: bool) -> Option<Value> {
    if var {
        return Some(Value::Var(raw.into()));
    }
    with_parser(raw, |p| {
        let token = p.next().ok()?.clone();
        if let Token::Ident(ident) = &token {
            let key = Key::parse(ident)?;
            if p.is_exhausted() {
                return key.allowed(prop).then_some(Value::Keyword(key));
            }
            let next = Key::parse(p.expect_ident().ok()?)?;
            if prop == Prop::Display && p.is_exhausted() {
                return display_pair(key, next).map(Value::Keyword);
            }
            if matches!(prop, Prop::Overflow | Prop::WhiteSpace | Prop::TextTransform)
                && key.allowed(prop)
                && next.allowed(prop)
                && !key.global()
                && !next.global()
            {
                if prop != Prop::TextTransform && !p.is_exhausted() {
                    return None;
                }
                while !p.is_exhausted() {
                    let k = Key::parse(p.expect_ident().ok()?)?;
                    if !k.allowed(prop) || k.global() {
                        return None;
                    }
                }
                return Some(Value::Text(raw.into()));
            }
            return None;
        }
        let value = match (prop, token) {
            (Prop::Opacity, Token::Number { value, .. }) => Value::Number(value.clamp(0.0, 1.0)),
            (Prop::Opacity, Token::Percentage { unit_value, .. }) => Value::Number(unit_value.clamp(0.0, 1.0)),
            (Prop::ZIndex, Token::Number { int_value: Some(value), .. }) => Value::Integer(value),
            (Prop::Width | Prop::Height, Token::Number { value: 0.0, .. }) => Value::Length(0.0, CssUnit::Px),
            (Prop::Width | Prop::Height, Token::Dimension { value, unit, .. }) if value.is_finite() && value >= 0.0 => {
                Value::Length(value, CssUnit::parse(&unit)?)
            }
            (Prop::Width | Prop::Height, Token::Percentage { unit_value, .. })
                if unit_value.is_finite() && unit_value >= 0.0 =>
            {
                // Keep the original precision instead of round-tripping the percentage through a ratio.
                Value::Text(raw.into())
            }
            (Prop::Clip, Token::Function(name)) if name.eq_ignore_ascii_case("rect") => Value::Text(raw.into()),
            (Prop::ClipPath, Token::Function(_) | Token::UnquotedUrl(_)) => Value::Text(raw.into()),
            (Prop::Width | Prop::Height, Token::Function(name))
                if ["calc", "min", "max", "clamp", "fit-content"].iter().any(|n| name.eq_ignore_ascii_case(n)) =>
            {
                Value::Text(raw.into())
            }
            (Prop::Content, Token::QuotedString(_) | Token::Function(_) | Token::UnquotedUrl(_)) => {
                return Some(Value::Text(raw.into()));
            }
            _ => return None,
        };
        p.is_exhausted().then_some(value)
    })
}

struct RawDecl<'i> {
    name: cssparser::CowRcStr<'i>,
    value: &'i str,
    important: bool,
    var: bool,
}

fn declaration(text: &str, interested: impl FnOnce(&str) -> bool) -> Option<RawDecl<'_>> {
    with_parser(text, |p| {
        let name = p.expect_ident_cloned().ok()?;
        if !interested(&name) {
            return None;
        }
        p.expect_colon().ok()?;
        p.skip_whitespace();
        let start = p.position();
        let mut var = false;
        p.parse_until_before(Delimiter::Bang, |p| scan_value(p, name.starts_with("--"), &mut var)).ok()?;
        let value = p.slice_from(start).trim_end();
        let important = if p.is_exhausted() {
            false
        } else {
            parse_important(p).ok()?;
            p.expect_exhausted().ok()?;
            true
        };
        if value.is_empty() && !name.starts_with("--") {
            return None;
        }
        Some(RawDecl { name, value, important, var })
    })
}

enum Property {
    Known(Prop, bool),
    Custom(LocalName, bool),
}

struct Decl {
    name: Property,
    value: Value,
}

impl Decl {
    fn important(&self) -> bool {
        match self.name {
            Property::Known(_, flag) | Property::Custom(_, flag) => flag,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut known = None;
        let RawDecl { name, value, important, var } = declaration(text, |name| {
            if name.starts_with("--") && name.len() > 2 {
                return true;
            }
            known = Prop::named(name);
            known.is_some()
        })?;
        let (name, value) = if let Some(prop) = known {
            (Property::Known(prop, important), parsed_value(prop, value, var)?)
        } else {
            let key = LocalName::from(&*name);
            let keyword = with_parser(value, |p| {
                let k = Key::parse(p.expect_ident().ok()?)?;
                (k.global() && p.is_exhausted()).then_some(k)
            });
            (
                Property::Custom(key, important),
                match keyword {
                    Some(k) => Value::Keyword(k),
                    None if var => Value::Var(value.into()),
                    None => Value::Text(value.into()),
                },
            )
        };
        Some(Self { name, value })
    }
}

struct Item<'i> {
    head: &'i str,
    body: Option<&'i str>,
    text: &'i str,
    offset: usize,
}

struct Items<'i> {
    p: Parser<'i>,
    declarations: bool,
    invalid: bool,
}

impl<'i> Items<'i> {
    fn new(input: &'i str, declarations: bool) -> Self {
        let mut p = Parser::new(input);
        p.set_nested_block_limit(BLOCK_DEPTH);
        Self { p, declarations, invalid: false }
    }
}

impl<'i> Iterator for Items<'i> {
    type Item = Item<'i>;

    fn next(&mut self) -> Option<Self::Item> {
        let p = &mut self.p;
        'item: loop {
            p.skip_whitespace();
            let begin = p.state();
            let mut broken = false;
            let custom = match p.next().ok()? {
                Token::Semicolon | Token::CDO | Token::CDC => continue,
                Token::CloseCurlyBracket => {
                    self.invalid = true;
                    continue;
                }
                Token::Ident(name) if self.declarations && name.starts_with("--") => {
                    p.try_parse(Parser::expect_colon).is_ok()
                }
                Token::CurlyBracketBlock => {
                    p.reset(&begin);
                    false
                }
                token => {
                    broken = token.is_parse_error();
                    false
                }
            };
            let start = begin.position();
            loop {
                p.skip_whitespace();
                let end = p.position();
                match p.next() {
                    Ok(Token::CurlyBracketBlock) if !custom => {
                        let (body, closing) = p
                            .parse_nested_block(|nested| {
                                let inner = nested.position();
                                while nested.next().is_ok() {}
                                Ok::<_, ParseError<()>>((nested.slice_from(inner), nested.position()))
                            })
                            .ok()?;
                        if broken || p.position() == closing {
                            self.invalid = true;
                            continue 'item;
                        }
                        return Some(Item {
                            head: p.slice(start..end),
                            body: Some(body),
                            text: p.slice_from(start),
                            offset: start.byte_index(),
                        });
                    }
                    Ok(Token::Semicolon) => {
                        if broken {
                            self.invalid = true;
                            continue 'item;
                        }
                        return Some(Item {
                            head: p.slice(start..end),
                            body: None,
                            text: p.slice_from(start),
                            offset: start.byte_index(),
                        });
                    }
                    Ok(token) if token.is_parse_error() => broken = true,
                    Ok(_) => (),
                    Err(_) => {
                        if broken {
                            self.invalid = true;
                            return None;
                        }
                        return Some(Item {
                            head: p.slice(start..end),
                            body: None,
                            text: p.slice_from(start),
                            offset: start.byte_index(),
                        });
                    }
                }
            }
        }
    }
}

fn at_head(head: &str) -> Option<(cssparser::CowRcStr<'_>, &str)> {
    if !head.starts_with('@') {
        return None;
    }
    with_parser(head, |p| {
        let Token::AtKeyword(name) = p.next().ok()?.clone() else { return None };
        Some((name, head[p.position().byte_index()..].trim()))
    })
}

fn bounded_selector(text: &str) -> Option<usize> {
    if text.len() > 16 * 1024 {
        return None;
    }
    fn count(p: &mut Parser<'_>, cost: &mut usize) -> Result<(), ParseError<()>> {
        while let Ok(token) = p.next() {
            *cost += 1;
            if *cost > SELECTOR_COST || token.is_parse_error() {
                return Err(ParseError::custom(()));
            }
            if matches!(token, Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock) {
                p.parse_nested_block(|p| count(p, cost))?;
            }
        }
        Ok(())
    }
    let mut cost = 0;
    with_parser(text, |p| {
        p.set_nested_block_limit(12);
        count(p, &mut cost).ok()?;
        Some(cost)
    })
}

const CUSTOM_PROP: u32 = 1 << Prop::COUNT;

#[derive(Clone, Copy)]
enum SimpleKind {
    Id,
    Class,
    Tag,
}

fn simple_head(text: &str) -> Option<(SimpleKind, cssparser::CowRcStr<'_>)> {
    with_parser(text, |p| {
        let (kind, name) = match p.next()? {
            Token::IDHash(name) => (SimpleKind::Id, name.clone()),
            Token::Ident(name) => (SimpleKind::Tag, name.clone()),
            Token::Delim('.') => match p.next_including_whitespace()? {
                Token::Ident(name) => (SimpleKind::Class, name.clone()),
                _ => return Err(cssparser::BasicParseError::unexpected_token()),
            },
            _ => return Err(cssparser::BasicParseError::unexpected_token()),
        };
        p.expect_exhausted()?;
        Ok((kind, name))
    })
    .ok()
}

struct SimpleSelector {
    kind: SimpleKind,
    name: Box<str>,
    parsed: OnceCell<Option<SelectorList<MoteImpl>>>,
}

impl SimpleSelector {
    fn write(&self, text: &mut String) {
        match self.kind {
            SimpleKind::Class => text.push('.'),
            SimpleKind::Id => text.push('#'),
            SimpleKind::Tag => (),
        }
        let _ = cssparser::serialize_identifier(&self.name, text);
    }

    fn get(&self) -> Option<&Selector<MoteImpl>> {
        self.parsed
            .get_or_init(|| {
                let mut text = String::new();
                self.write(&mut text);
                parse_list(&text).ok()
            })
            .as_ref()?
            .slice()
            .first()
    }
}

enum RuleSelectors {
    Complex(SelectorList<MoteImpl>),
    Simple(Box<SimpleSelector>),
}

impl RuleSelectors {
    fn get(&self, index: u16) -> Option<&Selector<MoteImpl>> {
        match self {
            Self::Complex(list) => list.slice().get(index as usize),
            Self::Simple(simple) => simple.get(),
        }
    }

    fn write(&self, text: &mut String) {
        match self {
            Self::Complex(list) => {
                let _ = list.to_css(text);
            }
            Self::Simple(simple) => simple.write(text),
        }
    }
}

struct Rule {
    selectors: RuleSelectors,
    decls: Box<[Decl]>,
    props: u32,
}

type LayerPath = Box<[Box<str>]>;

#[derive(Clone)]
enum Directive {
    Rule(Rc<Rule>),
    Order(Box<[LayerPath]>),
    Enter(Option<LayerPath>),
    Exit,
}

#[derive(Default)]
struct RuleParser {
    out: Vec<Directive>,
}

impl RuleParser {
    fn push(&mut self, decls: &mut Vec<Decl>, selectors: impl FnOnce() -> RuleSelectors) {
        let props = decls.iter().fold(0, |bits, d| {
            bits | match d.name {
                Property::Known(p, _) => p.bit(),
                Property::Custom(..) => CUSTOM_PROP,
            }
        });
        if props & (Prop::FACTS | CUSTOM_PROP) == 0 {
            decls.clear();
        } else {
            self.out.push(Directive::Rule(Rc::new(Rule {
                selectors: selectors(),
                decls: std::mem::take(decls).into_boxed_slice(),
                props,
            })));
        }
    }

    fn item(&mut self, item: Item<'_>, parent: Option<(&SelectorList<MoteImpl>, usize)>, depth: usize) -> bool {
        if depth >= RULE_DEPTH {
            return false;
        }
        if let Some((name, condition)) = at_head(item.head) {
            match cssparser::match_ignore_ascii_case! { &*name,
                "media" => 1, "supports" => 2, "layer" => 3, "charset" => 4, _ => 0,
            } {
                1 | 2 if item.body.is_none() => return false,
                1 if media_matches(condition) => self.body(item.body.unwrap_or_default(), parent, depth + 1),
                2 if supports_matches(condition) => self.body(item.body.unwrap_or_default(), parent, depth + 1),
                3 => {
                    let paths = if condition.is_empty() {
                        Vec::new()
                    } else if let Some(p) = layer_paths(condition) {
                        p
                    } else {
                        return false;
                    };
                    if let Some(body) = item.body {
                        if paths.len() > 1 {
                            return false;
                        }
                        self.out.push(Directive::Enter(paths.into_iter().next()));
                        self.body(body, parent, depth + 1);
                        self.out.push(Directive::Exit);
                    } else if paths.is_empty() {
                        return false;
                    } else {
                        self.out.push(Directive::Order(paths.into_boxed_slice()));
                    }
                }
                4 => return false,
                _ => (),
            }
            return true;
        }
        let Some(body) = item.body else { return false };
        if parent.is_none()
            && item.head.len() <= 16 * 1024
            && let Some((kind, name)) = simple_head(item.head)
            && let Some(mut decls) = self.leaf(body)
        {
            self.push(&mut decls, || {
                RuleSelectors::Simple(Box::new(SimpleSelector { kind, name: (&*name).into(), parsed: OnceCell::new() }))
            });
            return true;
        }
        let Some(mut cost) = bounded_selector(item.head) else { return false };
        let selectors = if let Some((parent, parent_cost)) = parent {
            cost += parent_cost * item.head.bytes().filter(|c| *c == b'&').count().max(1);
            if cost > SELECTOR_COST {
                return false;
            }
            parse_nested_list(item.head).map(|nested| nested.replace_parent_selector(parent))
        } else {
            parse_list(item.head)
        };
        let Ok(selectors) = selectors else { return false };
        self.body(body, Some((&selectors, cost)), depth + 1);
        true
    }

    fn leaf(&mut self, text: &str) -> Option<Vec<Decl>> {
        let mut decls = Vec::new();
        for item in Items::new(text, true) {
            if item.body.is_some() || item.head.starts_with('@') {
                return None;
            }
            if let Some(decl) = Decl::parse(item.head) {
                decls.push(decl);
            }
        }
        Some(decls)
    }

    fn body(&mut self, text: &str, parent: Option<(&SelectorList<MoteImpl>, usize)>, depth: usize) {
        if depth >= RULE_DEPTH {
            return;
        }
        let mut decls = Vec::new();
        for item in Items::new(text, parent.is_some()) {
            if let Some((selectors, _)) = parent {
                if item.body.is_none() && !item.head.starts_with('@') {
                    if let Some(raw) = Decl::parse(item.head) {
                        decls.push(raw);
                    }
                    continue;
                }
                self.push(&mut decls, || RuleSelectors::Complex(selectors.clone()));
            }
            self.item(item, parent, depth);
        }
        if let Some((selectors, _)) = parent {
            self.push(&mut decls, || RuleSelectors::Complex(selectors.clone()));
        }
    }
}

fn layer_paths(text: &str) -> Option<Vec<LayerPath>> {
    with_parser(text, |p| {
        p.parse_comma_separated(|p| {
            let mut path = Vec::new();
            loop {
                path.push(Box::from(&**p.expect_ident()?));
                if p.is_exhausted() {
                    return Ok::<LayerPath, ParseError<()>>(path.into_boxed_slice());
                }
                if path.len() >= BLOCK_DEPTH as usize {
                    return Err(ParseError::custom(()));
                }
                p.expect_delim('.')?;
            }
        })
        .ok()
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Condition {
    Media,
    Supports,
}

fn condition_atom(p: &mut Parser<'_>, kind: Condition) -> Result<bool, ParseError<()>> {
    match p.next()? {
        Token::ParenthesisBlock => p.parse_nested_block(|p| {
            if let Ok(value) = p.try_parse(|p| {
                let value = match kind {
                    Condition::Media => media_feature(p)?,
                    Condition::Supports => supports_declaration(p)?,
                };
                p.expect_exhausted()?;
                Ok::<_, ParseError<()>>(value)
            }) {
                return Ok(value);
            }
            p.try_parse(|p| {
                let yes = condition(p, kind, true)?;
                p.expect_exhausted()?;
                Ok::<_, ParseError<()>>(yes)
            })
            .or_else(|_: ParseError<()>| {
                scan_value(p, true, &mut false)?;
                Ok(false)
            })
        }),
        Token::Function(name) => {
            let selector = kind == Condition::Supports && name.eq_ignore_ascii_case("selector");
            p.parse_nested_block(|p| {
                let start = p.position();
                scan_value(p, true, &mut false)?;
                let text = p.slice_from(start);
                Ok(selector && bounded_selector(text).is_some() && parse_list(text).is_ok())
            })
        }
        _ => Err(ParseError::custom(())),
    }
}

fn condition(p: &mut Parser<'_>, kind: Condition, allow_or: bool) -> Result<bool, ParseError<()>> {
    if p.try_parse(|p| p.expect_ident_matching("not")).is_ok() {
        return Ok(!condition_atom(p, kind)?);
    }
    let mut result = condition_atom(p, kind)?;
    let mut uses_or = None;
    while !p.is_exhausted() {
        let op = p.expect_ident()?;
        let is_or = op.eq_ignore_ascii_case("or");
        if (!is_or && !op.eq_ignore_ascii_case("and"))
            || (is_or && !allow_or)
            || uses_or.is_some_and(|previous| previous != is_or)
        {
            return Err(ParseError::custom(()));
        }
        uses_or = Some(is_or);
        let rhs = condition_atom(p, kind)?;
        result = if is_or { result || rhs } else { result && rhs };
    }
    Ok(result)
}

fn supports_declaration(p: &mut Parser<'_>) -> Result<bool, ParseError<()>> {
    let start = p.position();
    scan_value(p, true, &mut false)?;
    let raw = declaration(p.slice_from(start), |_| true).ok_or_else(|| ParseError::custom(()))?;
    if let Some(prop) = Prop::named(&raw.name) {
        return Ok(parsed_value(prop, raw.value, raw.var).is_some());
    }
    Ok(raw.name.starts_with("--") || !initial_value(&raw.name).is_empty())
}

fn supports_matches(query: &str) -> bool {
    with_parser(query, |p| p.parse_entirely(|p| condition(p, Condition::Supports, true)).unwrap_or(false))
}

#[derive(Clone, Copy)]
enum Comparison {
    Eq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
}

impl Comparison {
    fn test(self, a: f64, b: f64) -> bool {
        match self {
            Self::Eq => a == b,
            Self::Less => a < b,
            Self::LessEq => a <= b,
            Self::Greater => a > b,
            Self::GreaterEq => a >= b,
        }
    }
}

fn comparison(p: &mut Parser<'_>) -> Result<Comparison, ParseError<()>> {
    let greater = match p.next()? {
        Token::Delim('=') => return Ok(Comparison::Eq),
        Token::Delim('<') => false,
        Token::Delim('>') => true,
        _ => return Err(ParseError::custom(())),
    };
    let inclusive = p
        .try_parse(|p| match p.next_including_whitespace()? {
            Token::Delim('=') => Ok(()),
            _ => Err(ParseError::<()>::custom(())),
        })
        .is_ok();
    Ok(match (greater, inclusive) {
        (true, true) => Comparison::GreaterEq,
        (true, false) => Comparison::Greater,
        (false, true) => Comparison::LessEq,
        (false, false) => Comparison::Less,
    })
}

fn numeric_feature(name: &str) -> Option<f64> {
    Some(cssparser::match_ignore_ascii_case! { name,
        "width" | "device-width" => 1280.0, "height" | "device-height" => 800.0,
        "resolution" | "device-pixel-ratio" | "-webkit-device-pixel-ratio" => 1.0,
        "aspect-ratio" | "device-aspect-ratio" => 1280.0 / 800.0,
        "color" => 8.0, "color-index" | "monochrome" | "grid" => 0.0,
        _ => return None,
    })
}

fn media_unit(unit: &str, name: &str) -> Option<f64> {
    if name.eq_ignore_ascii_case("resolution") {
        return Some(cssparser::match_ignore_ascii_case! { unit,
            "dppx" | "x" => 1.0, "dpi" => 1.0 / 96.0, "dpcm" => 2.54 / 96.0,
            _ => return None,
        });
    }
    if !["width", "height", "device-width", "device-height"].iter().any(|n| name.eq_ignore_ascii_case(n)) {
        return None;
    }
    Some(cssparser::match_ignore_ascii_case! { unit,
        "px" => 1.0, "rem" | "em" => 16.0, "ex" | "ch" => 8.0,
        "in" => 96.0, "cm" => 96.0 / 2.54, "mm" => 96.0 / 25.4, "q" => 96.0 / 101.6,
        "pt" => 96.0 / 72.0, "pc" => 16.0,
        "vw" | "vi" | "svw" | "lvw" | "dvw" | "vmax" => 12.8,
        "vh" | "vb" | "svh" | "lvh" | "dvh" | "vmin" => 8.0,
        _ => return None,
    })
}

struct Measurement<'i> {
    number: f64,
    unit: Option<cssparser::CowRcStr<'i>>,
    ratio: bool,
}

impl Measurement<'_> {
    fn for_feature(&self, name: &str) -> Option<f64> {
        if let Some(unit) = &self.unit {
            return Some(self.number * media_unit(unit, name)?);
        }
        let ratio = name.eq_ignore_ascii_case("aspect-ratio") || name.eq_ignore_ascii_case("device-aspect-ratio");
        let length = ["width", "height", "device-width", "device-height", "resolution"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n));
        (!self.ratio || ratio).then_some(self.number).filter(|n| !length || *n == 0.0)
    }
}

fn measurement<'i>(p: &mut Parser<'i>) -> Result<Measurement<'i>, ParseError<()>> {
    let (number, unit) = match p.next()? {
        Token::Number { value, .. } => (f64::from(*value), None),
        Token::Dimension { value, unit, .. } => (f64::from(*value), Some(unit.clone())),
        _ => return Err(ParseError::custom(())),
    };
    if !number.is_finite() {
        return Err(ParseError::custom(()));
    }
    if unit.is_none() && p.try_parse(|p| p.expect_delim('/')).is_ok() {
        let divisor = f64::from(p.expect_number()?);
        if divisor <= 0.0 || !divisor.is_finite() {
            return Err(ParseError::custom(()));
        }
        return Ok(Measurement { number: number / divisor, unit: None, ratio: true });
    }
    Ok(Measurement { number, unit, ratio: false })
}

fn discrete_feature(name: &str) -> Option<&'static str> {
    Some(cssparser::match_ignore_ascii_case! { name,
        "prefers-color-scheme" => "light",
        "prefers-reduced-motion" | "prefers-contrast" | "prefers-reduced-transparency" | "prefers-reduced-data" => "no-preference",
        "hover" | "any-hover" => "hover", "pointer" | "any-pointer" => "fine",
        "orientation" => "landscape", "display-mode" => "browser", "update" => "fast",
        "overflow-block" | "overflow-inline" => "scroll", "forced-colors" | "inverted-colors" => "none",
        "scripting" => "enabled", "color-gamut" => "srgb", "dynamic-range" | "video-dynamic-range" => "standard",
        _ => return None,
    })
}

fn media_feature(p: &mut Parser<'_>) -> Result<bool, ParseError<()>> {
    if let Ok(name) = p.try_parse(|p| p.expect_ident_cloned()) {
        if p.is_exhausted() {
            return Ok(numeric_feature(&name).is_some_and(|n| n != 0.0)
                || discrete_feature(&name).is_some_and(|s| !matches!(s, "none" | "no-preference")));
        }
        if p.try_parse(|p| p.expect_colon()).is_ok() {
            if let Some(value) = discrete_feature(&name) {
                return Ok(p.expect_ident()?.eq_ignore_ascii_case(value));
            }
            let (name, op) = if name.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("min-")) {
                (&name[4..], Comparison::GreaterEq)
            } else if name.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("max-")) {
                (&name[4..], Comparison::LessEq)
            } else {
                (&*name, Comparison::Eq)
            };
            let rhs = measurement(p)?.for_feature(name);
            return Ok(numeric_feature(name).zip(rhs).is_some_and(|(a, b)| op.test(a, b)));
        }
        let op = comparison(p)?;
        let rhs = measurement(p)?.for_feature(&name);
        return Ok(numeric_feature(&name).zip(rhs).is_some_and(|(a, b)| op.test(a, b)));
    }
    let left = measurement(p)?;
    let first = comparison(p)?;
    let name = p.expect_ident_cloned()?;
    let yes = left.for_feature(&name).zip(numeric_feature(&name)).is_some_and(|(a, b)| first.test(a, b));
    if p.is_exhausted() {
        return Ok(yes);
    }
    let second = comparison(p)?;
    if !matches!(
        (first, second),
        (Comparison::Less | Comparison::LessEq, Comparison::Less | Comparison::LessEq)
            | (Comparison::Greater | Comparison::GreaterEq, Comparison::Greater | Comparison::GreaterEq)
    ) {
        return Err(ParseError::custom(()));
    }
    let right = measurement(p)?.for_feature(&name);
    Ok(yes && numeric_feature(&name).zip(right).is_some_and(|(a, b)| second.test(a, b)))
}

fn media_query(p: &mut Parser<'_>) -> Result<bool, ParseError<()>> {
    if let Ok((negated, ty)) = p.try_parse(|p| {
        let first = p.expect_ident_cloned()?;
        let not = first.eq_ignore_ascii_case("not");
        let ty = if not || first.eq_ignore_ascii_case("only") { p.expect_ident_cloned()? } else { first };
        if ["not", "only", "and", "or"].iter().any(|word| ty.eq_ignore_ascii_case(word)) {
            return Err(ParseError::<()>::custom(()));
        }
        Ok((not, ty))
    }) {
        let medium = ty.eq_ignore_ascii_case("all") || ty.eq_ignore_ascii_case("screen");
        let yes = if p.is_exhausted() {
            medium
        } else {
            p.expect_ident_matching("and")?;
            condition(p, Condition::Media, false)? && medium
        };
        return Ok(yes != negated);
    }
    condition(p, Condition::Media, true)
}

pub fn media_matches(query: &str) -> bool {
    with_parser(query, |p| {
        if p.is_exhausted() {
            return true;
        }
        loop {
            if p.parse_until_before(Delimiter::Comma, media_query).unwrap_or(false) {
                return true;
            }
            if p.expect_comma().is_err() {
                return false;
            }
        }
    })
}

#[derive(Default)]
struct Sheet {
    doc: Option<NodeId>,
    source_stamp: Option<u64>,
    active: bool,
    opaque: bool,
    shared: Option<Rc<SharedSheet>>,
    local: Option<Box<SheetRules>>,
}

struct SharedSheet {
    source: Rc<String>,
    parsed: OnceCell<SheetRules>,
}

#[derive(Clone, Default)]
struct SheetRules {
    slots: Vec<u32>,
    body: HashMap<u32, Box<[Directive]>>,
    inserted: HashMap<u32, Box<str>>,
    next_insert: u32,
    edited: bool,
}

impl SharedSheet {
    fn rules(&self) -> &SheetRules {
        self.parsed.get_or_init(|| {
            let mut parsed = SheetRules::default();
            for item in Items::new(&self.source, false) {
                if item.offset >= INSERTED as usize {
                    break;
                }
                let id = item.offset as u32;
                if parsed.install(id, item) {
                    parsed.slots.push(id);
                }
            }
            parsed
        })
    }
}

impl Sheet {
    fn rules(&self) -> Option<&SheetRules> {
        self.local.as_deref().or_else(|| self.shared.as_deref().map(SharedSheet::rules))
    }

    fn edit_rules(&mut self) -> &mut SheetRules {
        self.local.get_or_insert_with(|| {
            Box::new(self.shared.as_ref().map_or_else(SheetRules::default, |sheet| sheet.rules().clone()))
        })
    }
}

fn valid_top(item: &Item<'_>) -> bool {
    if let Some((name, rest)) = at_head(item.head) {
        return match cssparser::match_ignore_ascii_case! { &*name, "layer" => 1, "media" | "supports" => 2, "charset" => 3, _ => 0 }
        {
            1 if rest.is_empty() => item.body.is_some(),
            1 => layer_paths(rest).is_some_and(|p| item.body.is_none() || p.len() == 1),
            2 => item.body.is_some(),
            3 => false,
            _ => true,
        };
    }
    item.body.is_some()
        && item.head.len() <= 16 * 1024
        && (simple_head(item.head).is_some() || bounded_selector(item.head).is_some() && parse_list(item.head).is_ok())
}

impl SheetRules {
    fn text(&self, id: u32, original: Option<&str>) -> String {
        if let Some(text) = self.inserted.get(&id) {
            return text.to_string();
        }
        if let Some(tail) = original.and_then(|s| s.get(id as usize..))
            && let Some(item) = Items::new(tail, false).next()
        {
            return item.text.trim().into();
        }
        self.reconstruct(id)
    }

    fn install(&mut self, id: u32, item: Item<'_>) -> bool {
        let mut parser = RuleParser::default();
        if !parser.item(item, None, 0) {
            return false;
        }
        if !parser.out.is_empty() {
            self.body.insert(id, parser.out.into_boxed_slice());
        }
        true
    }

    fn reconstruct(&self, id: u32) -> String {
        let Some(directives) = self.body.get(&id) else { return String::new() };
        let mut text = String::new();
        for directive in directives {
            match directive {
                Directive::Rule(rule) => {
                    rule.selectors.write(&mut text);
                    text.push('{');
                    for decl in &rule.decls {
                        match &decl.name {
                            Property::Known(p, _) => text.push_str(p.name()),
                            Property::Custom(name, _) => {
                                let _ = cssparser::serialize_identifier(name, &mut text);
                            }
                        }
                        let _ = write!(
                            text,
                            ":{}{};",
                            decl.value.text(),
                            if decl.important() { " !important" } else { "" }
                        );
                    }
                    text.push('}');
                }
                Directive::Order(paths) => {
                    text.push_str("@layer ");
                    for (index, path) in paths.iter().enumerate() {
                        if index != 0 {
                            text.push(',');
                        }
                        write_layer_path(&mut text, path);
                    }
                    text.push(';');
                }
                Directive::Enter(path) => {
                    text.push_str("@layer");
                    if let Some(path) = path {
                        text.push(' ');
                        write_layer_path(&mut text, path);
                    }
                    text.push('{');
                }
                Directive::Exit => text.push('}'),
            }
        }
        text
    }
}

fn write_layer_path(text: &mut String, path: &LayerPath) {
    for (index, name) in path.iter().enumerate() {
        if index != 0 {
            text.push('.');
        }
        let _ = cssparser::serialize_identifier(name, text);
    }
}

#[derive(Default)]
struct Layers {
    children: Vec<Vec<usize>>,
    named: HashMap<usize, HashMap<Box<str>, usize>>,
}

impl Layers {
    fn new() -> Self {
        Self { children: vec![Vec::new()], named: HashMap::new() }
    }

    fn add(&mut self, parent: usize) -> usize {
        let id = self.children.len();
        self.children.push(Vec::new());
        self.children[parent].push(id);
        id
    }

    fn path(&mut self, mut parent: usize, path: &LayerPath) -> usize {
        for name in path {
            parent = if let Some(&id) = self.named.get(&parent).and_then(|names| names.get(&**name)) {
                id
            } else {
                let id = self.add(parent);
                self.named.entry(parent).or_default().insert(name.clone(), id);
                id
            };
        }
        parent
    }

    fn ranks(&self) -> Vec<usize> {
        // A layer's declarations follow all its sublayers in normal cascade order.
        let mut ranks = vec![0; self.children.len()];
        let mut stack = vec![(0, false)];
        let mut rank = 0;
        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                ranks[id] = rank;
                rank += 1;
            } else {
                stack.push((id, true));
                stack.extend(self.children[id].iter().rev().map(|&child| (child, false)));
            }
        }
        ranks
    }
}

#[derive(Clone, Copy)]
struct Candidate(u32);

impl Candidate {
    const SELECTOR_BITS: u32 = usize::BITS - SELECTOR_COST.leading_zeros();
    const SELECTOR_MASK: u32 = (1 << Self::SELECTOR_BITS) - 1;
    const RULE_LIMIT: usize = 1 << (u32::BITS - Self::SELECTOR_BITS);

    fn new(rule: usize, selector: usize) -> Self {
        Self((rule as u32) << Self::SELECTOR_BITS | selector as u32)
    }

    fn rule(self) -> usize {
        (self.0 >> Self::SELECTOR_BITS) as usize
    }
    fn selector(self) -> u16 {
        (self.0 & Self::SELECTOR_MASK) as u16
    }
}

type IndexBuilder = HashMap<Box<str>, Vec<Candidate>>;

#[derive(Default)]
struct PackedIndex {
    ranges: HashMap<Box<str>, Range<u32>>,
    entries: Box<[Candidate]>,
}

impl PackedIndex {
    fn pack(builder: IndexBuilder) -> Self {
        let mut ranges = HashMap::with_capacity(builder.len());
        let mut entries = Vec::with_capacity(builder.values().map(Vec::len).sum());
        for (key, list) in builder {
            let start = entries.len();
            entries.extend(list);
            ranges.insert(key, start as u32..entries.len() as u32);
        }
        Self { ranges, entries: entries.into_boxed_slice() }
    }

    fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    fn get(&self, key: &str) -> Option<&[Candidate]> {
        let range = self.ranges.get(key)?;
        self.entries.get(range.start as usize..range.end as usize)
    }
}

#[derive(Default)]
struct Buckets<B = PackedIndex> {
    ids: B,
    classes: B,
    attributes: B,
    tags: B,
    other: Vec<Candidate>,
}

fn folded(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) { Cow::Owned(s.to_ascii_lowercase()) } else { Cow::Borrowed(s) }
}

fn bucket_add(buckets: &mut IndexBuilder, key: &str, candidate: Candidate) {
    let key = folded(key);
    if let Some(bucket) = buckets.get_mut(&*key) {
        bucket.push(candidate);
    } else {
        buckets.insert(key.into(), vec![candidate]);
    }
}

impl Buckets<IndexBuilder> {
    fn pack(self) -> Buckets {
        Buckets {
            ids: PackedIndex::pack(self.ids),
            classes: PackedIndex::pack(self.classes),
            attributes: PackedIndex::pack(self.attributes),
            tags: PackedIndex::pack(self.tags),
            other: self.other,
        }
    }

    fn add_simple(&mut self, selector: &SimpleSelector, candidate: Candidate) {
        let buckets = match selector.kind {
            SimpleKind::Id => &mut self.ids,
            SimpleKind::Class => &mut self.classes,
            SimpleKind::Tag => &mut self.tags,
        };
        bucket_add(buckets, &selector.name, candidate);
    }

    fn add<'a>(&mut self, selector: &'a Selector<MoteImpl>, candidate: Candidate) -> Option<&'a str> {
        let mut class = None;
        let mut attribute = None;
        let mut tag = None;
        for component in selector.iter() {
            match component {
                Component::ID(id) => {
                    bucket_add(&mut self.ids, id.as_ref(), candidate);
                    return None;
                }
                Component::Class(name) => class = Some(name.as_ref()),
                Component::AttributeInNoNamespaceExists { local_name_lower, .. } => {
                    attribute = Some(local_name_lower.as_ref())
                }
                Component::AttributeInNoNamespace { local_name, .. } => attribute = Some(local_name.as_ref()),
                Component::AttributeOther(attr) => attribute = Some(attr.local_name_lower.as_ref()),
                Component::LocalName(name) => tag = Some(name.lower_name.as_ref()),
                _ => (),
            }
        }
        if let Some(class) = class {
            bucket_add(&mut self.classes, class, candidate);
        } else if let Some(attribute) = attribute {
            bucket_add(&mut self.attributes, attribute, candidate);
        } else if let Some(tag) = tag {
            bucket_add(&mut self.tags, tag, candidate);
        } else {
            self.other.push(candidate);
        }
        class
    }
}

impl Buckets {
    fn visit(&self, d: &Dom, el: NodeId, f: &mut impl FnMut(Candidate)) {
        self.other.iter().copied().for_each(&mut *f);
        if !self.ids.is_empty()
            && let Some(list) = d.attr(el, "id").and_then(|id| self.ids.get(&folded(id)))
        {
            list.iter().copied().for_each(&mut *f);
        }
        if !self.classes.is_empty() {
            for class in d.attr(el, "class").unwrap_or_default().split(css_whitespace).filter(|s| !s.is_empty()) {
                if let Some(list) = self.classes.get(&folded(class)) {
                    list.iter().copied().for_each(&mut *f);
                }
            }
        }
        if !self.attributes.is_empty()
            && let Some(element) = d.el(el)
        {
            for attr in &element.attrs {
                if let Some(list) = self.attributes.get(&folded(&attr.name.local)) {
                    list.iter().copied().for_each(&mut *f);
                }
            }
        }
        if !self.tags.is_empty()
            && let Some(list) = self.tags.get(&folded(d.tag(el)))
        {
            list.iter().copied().for_each(f);
        }
    }
}

fn css_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

struct ScopedRule {
    rule: Rc<Rule>,
    layer: usize,
}

#[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
enum Impact {
    #[default]
    None,
    Local,
    Siblings,
    Scope,
}

#[derive(Default)]
struct Dependencies {
    attrs: HashMap<Box<str>, Impact>,
    classes: HashMap<Box<str>, Impact>,
    tree: Impact,
    text: Impact,
    state: Impact,
    host_context: bool,
}

fn dependency(index: &mut HashMap<Box<str>, Impact>, name: &str, impact: Impact) {
    let name = folded(name);
    if let Some(previous) = index.get_mut(&*name) {
        *previous = (*previous).max(impact);
    } else {
        index.insert(name.into(), impact);
    }
}

// The selector parser bounds both nesting depth and total component count.
fn selector_components(selector: &Selector<MoteImpl>, visit: &mut impl FnMut(&Component<MoteImpl>)) {
    for c in selector.iter_raw_match_order() {
        visit(c);
        match c {
            Component::Is(list)
            | Component::Where(list)
            | Component::Negation(list)
            | Component::NonTSPseudoClass(Pseudo::HostContext(list)) => {
                for s in list.slice() {
                    selector_components(s, visit);
                }
            }
            Component::NthOf(nth) => {
                for s in nth.selectors() {
                    selector_components(s, visit);
                }
            }
            Component::Has(list) => {
                for relative in list.iter() {
                    selector_components(&relative.selector, visit);
                }
            }
            Component::Host(Some(s)) | Component::Slotted(s) => selector_components(s, visit),
            _ => (),
        }
    }
}

impl Dependencies {
    fn add(&mut self, selector: &Selector<MoteImpl>, indexed_class: Option<&str>) {
        let mut impact = Impact::Local;
        let mut host_arg = false;
        selector_components(selector, &mut |c| match c {
            Component::Has(_) => {
                impact = Impact::Scope;
                self.tree = Impact::Scope;
            }
            Component::Combinator(c) if c.is_sibling() => {
                impact = impact.max(Impact::Siblings);
                self.tree = self.tree.max(Impact::Siblings);
            }
            Component::NthOf(_) => {
                impact = impact.max(Impact::Siblings);
                self.tree = self.tree.max(Impact::Local);
            }
            Component::Nth(_) | Component::Root => self.tree = self.tree.max(Impact::Local),
            Component::Host(Some(_)) => host_arg = true,
            Component::NonTSPseudoClass(Pseudo::HostContext(_) | Pseudo::Lang(_) | Pseudo::Dir(_)) => {
                self.host_context = true;
            }
            _ => (),
        });
        self.host_context |= host_arg && impact > Impact::Local;
        selector_components(selector, &mut |c| match c {
            Component::Class(name) => {
                if impact != Impact::Local || indexed_class != Some(name.as_ref()) {
                    dependency(&mut self.classes, name.as_ref(), impact);
                }
            }
            Component::ID(_) => dependency(&mut self.attrs, "id", impact),
            Component::AttributeInNoNamespaceExists { local_name_lower, .. } => {
                dependency(&mut self.attrs, local_name_lower.as_ref(), impact);
            }
            Component::AttributeInNoNamespace { local_name, .. } => {
                dependency(&mut self.attrs, local_name.as_ref(), impact);
            }
            Component::AttributeOther(attr) => dependency(&mut self.attrs, attr.local_name_lower.as_ref(), impact),
            Component::Empty => {
                self.tree = self.tree.max(impact);
                self.text = self.text.max(impact);
            }
            Component::NonTSPseudoClass(pseudo) => self.pseudo(pseudo, impact),
            _ => (),
        });
    }

    fn pseudo(&mut self, pseudo: &Pseudo, mut impact: Impact) {
        use Pseudo::*;
        let attrs: &[&str] = match pseudo {
            Link | AnyLink => &["href"],
            Lang(_) => &["lang"],
            Dir(_) => {
                self.tree = Impact::Scope;
                self.text = Impact::Scope;
                self.state = Impact::Scope;
                impact = Impact::Scope;
                &["dir", "type", "value"]
            }
            Target | TargetWithin => {
                self.tree = Impact::Scope;
                impact = Impact::Scope;
                &["id", "name"]
            }
            FocusWithin => {
                self.tree = Impact::Scope;
                self.state = Impact::Scope;
                &[]
            }
            Focus | FocusVisible | Defined => {
                self.state = self.state.max(impact);
                &[]
            }
            Open | Closed => &["open"],
            Modal | PopoverOpen => {
                self.state = self.state.max(impact);
                &["open", "popover"]
            }
            Disabled | Enabled => &["disabled"],
            Required | Optional => &["required", "type"],
            ReadOnly | ReadWrite => &["contenteditable", "readonly", "disabled", "type"],
            PlaceholderShown => {
                self.state = self.state.max(impact);
                self.text = self.text.max(impact);
                self.tree = self.tree.max(impact);
                &["placeholder", "type", "value"]
            }
            InRange | OutOfRange => {
                self.state = self.state.max(impact);
                &["min", "max", "value", "type"]
            }
            Checked | Indeterminate | Default | Valid | Invalid | UserValid | UserInvalid => {
                self.state = Impact::Scope;
                self.tree = Impact::Scope;
                self.text = Impact::Scope;
                impact = Impact::Scope;
                &[
                    "id",
                    "type",
                    "name",
                    "form",
                    "checked",
                    "selected",
                    "disabled",
                    "readonly",
                    "required",
                    "multiple",
                    "size",
                    "value",
                    "min",
                    "max",
                    "step",
                    "minlength",
                    "maxlength",
                ]
            }
            _ => &[],
        };
        for attr in attrs {
            dependency(&mut self.attrs, attr, impact);
        }
    }

    fn attribute(&self, buckets: &Buckets, name: &str, old: Option<&str>, current: &str) -> Impact {
        let mut impact = self.attrs.get(name).copied().unwrap_or_default();
        if name == "id" && !buckets.ids.is_empty() {
            impact = impact.max(Impact::Local);
        }
        if name == "class" && impact != Impact::Scope && !(self.classes.is_empty() && buckets.classes.is_empty()) {
            let effect = |class: &str| {
                let class = folded(class);
                self.classes.get(&*class).copied().or_else(|| buckets.classes.get(&class).map(|_| Impact::Local))
            };
            let old = old.unwrap_or_default();
            if current.len() > 4096 {
                let mut previous = HashMap::new();
                for class in old.split(css_whitespace) {
                    if let Some(effect) = effect(class) {
                        previous.insert(class, effect);
                    }
                }
                for class in current.split(css_whitespace) {
                    if let Some(effect) = previous.get_mut(class) {
                        *effect = Impact::None;
                    } else if let Some(effect) = effect(class) {
                        impact = impact.max(effect);
                        if impact == Impact::Scope {
                            return impact;
                        }
                    }
                }
                return impact.max(previous.into_values().max().unwrap_or_default());
            }
            for (from, to) in [(old, current), (current, old)] {
                for class in from.split(css_whitespace).filter(|s| !s.is_empty()) {
                    if let Some(effect) = effect(class)
                        && effect > impact
                        && !to.split(css_whitespace).any(|token| token == class)
                    {
                        impact = effect;
                    }
                }
            }
        }
        impact
    }
}

struct Scope {
    owners: Box<[NodeId]>,
    index: Rc<ScopeIndex>,
}

impl Deref for Scope {
    type Target = ScopeIndex;

    fn deref(&self) -> &ScopeIndex {
        &self.index
    }
}

#[derive(Default)]
struct ScopeIndex {
    deps: Dependencies,
    rules: Vec<ScopedRule>,
    buckets: Buckets,
    hosts: Vec<Candidate>,
    slotted: Vec<Candidate>,
}

impl ScopeIndex {
    fn push(&mut self, rule: &Rc<Rule>, layer: usize, buckets: &mut Buckets<IndexBuilder>) {
        let index = self.rules.len();
        if index >= Candidate::RULE_LIMIT {
            return;
        }
        match &rule.selectors {
            RuleSelectors::Simple(simple) => {
                buckets.add_simple(simple, Candidate::new(index, 0));
            }
            RuleSelectors::Complex(selectors) => {
                for (i, selector) in selectors.slice().iter().enumerate() {
                    let candidate = Candidate::new(index, i);
                    if selector.is_slotted() {
                        self.deps.add(selector, None);
                        self.slotted.push(candidate);
                    } else if !selector.has_pseudo_element() && !selector.is_part() {
                        let indexed_class = buckets.add(selector, candidate);
                        self.deps.add(selector, indexed_class);
                        if selector.iter().any(|c| matches!(c, Component::Host(_))) {
                            self.hosts.push(candidate);
                        }
                    }
                }
            }
        }
        self.rules.push(ScopedRule { rule: Rc::clone(rule), layer });
    }

    fn build<'a>(sheets: impl Iterator<Item = &'a Sheet>) -> Self {
        let mut scope = Self::default();
        let mut buckets = Buckets::<IndexBuilder>::default();
        let mut layers = Layers::new();
        let mut path = vec![0];
        for rules in sheets.filter_map(Sheet::rules) {
            for directives in rules.slots.iter().filter_map(|id| rules.body.get(id)) {
                for directive in directives {
                    let parent = path.last().copied().unwrap_or(0);
                    match directive {
                        Directive::Rule(rule) => scope.push(rule, parent, &mut buckets),
                        Directive::Order(paths) => {
                            for name in paths {
                                layers.path(parent, name);
                            }
                        }
                        Directive::Enter(name) => {
                            let next = match name {
                                Some(name) => layers.path(parent, name),
                                None => layers.add(parent),
                            };
                            path.push(next);
                        }
                        Directive::Exit => {
                            path.pop();
                        }
                    }
                }
            }
        }
        let ranks = layers.ranks();
        for rule in &mut scope.rules {
            rule.layer = ranks[rule.layer];
        }
        scope.buckets = buckets.pack();
        scope
    }

    fn visit<'a>(
        &'a self,
        d: &Dom,
        el: NodeId,
        root: NodeId,
        reach: Reach,
        mask: u32,
        f: &mut impl FnMut(&'a Decl, Rank),
    ) {
        let mut matcher = None;
        let mut visit = |candidate: Candidate| {
            let i = candidate.rule();
            let rule = &self.rules[i];
            if rule.rule.props & mask == 0 {
                return;
            }
            let Some(selector) = rule.rule.selectors.get(candidate.selector()) else {
                return;
            };
            if matcher.get_or_insert_with(|| MatchRun::for_scope(d, root)).matches_in_known_scope(el, selector) {
                for decl in &rule.rule.decls {
                    let important = decl.important();
                    f(
                        decl,
                        Rank {
                            important,
                            context: reach.priority(important),
                            inline: false,
                            layer: if important { usize::MAX - rule.layer } else { rule.layer },
                            specificity: selector.specificity(),
                            order: i,
                        },
                    );
                }
            }
        };
        match reach {
            Reach::Local => self.buckets.visit(d, el, &mut visit),
            Reach::Host => self.hosts.iter().copied().for_each(visit),
            Reach::Slotted => self.slotted.iter().copied().for_each(visit),
        }
    }
}

fn is_shadow(d: &Dom, root: NodeId) -> bool {
    matches!(d.kind(root), Kind::Fragment { shadow: Some(_), .. })
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Reach {
    Local,
    Host,
    Slotted,
}

impl Reach {
    fn priority(self, important: bool) -> i8 {
        if self == Self::Local {
            0
        } else if important {
            1
        } else {
            -1
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct Rank {
    important: bool,
    context: i8,
    inline: bool,
    layer: usize,
    specificity: u32,
    order: usize,
}

impl Rank {
    fn inline(important: bool) -> Self {
        Self { important, context: 0, inline: true, layer: 0, specificity: 0, order: 0 }
    }

    fn group(self) -> (bool, i8, bool, usize) {
        (self.important, self.context, self.inline, self.layer)
    }
}

#[derive(Clone, Copy)]
struct Winner<'a> {
    value: &'a Value,
    rank: Rank,
}

fn elect<'a>(winner: &mut Option<Winner<'a>>, decl: &'a Decl, rank: Rank) {
    if winner.is_none_or(|w| rank >= w.rank) {
        *winner = Some(Winner { value: &decl.value, rank });
    }
}

fn inline_decls(d: &Dom, el: NodeId) -> Vec<Decl> {
    let Some(text) = d.attr(el, "style") else { return Vec::new() };
    Items::new(text, true)
        .filter_map(|item| {
            if item.body.is_some() {
                return None;
            }
            Decl::parse(item.head)
        })
        .collect()
}

const SUPPRESSED: u8 = 1;
const TRANSPARENT: u8 = 2;
const INERT: u8 = 4;
const CLOSED_DETAILS: u8 = 8;

#[derive(Clone, Copy)]
struct Facts {
    display: Key,
    visibility: Key,
    pointer: Key,
    flags: u8,
    summary: Option<NodeId>,
}

impl Facts {
    fn hidden_content(self) -> bool {
        // Screen-reader-only clipping still contributes labels and accessible names.
        self.flags & SUPPRESSED != 0 || matches!(self.visibility, Key::Hidden | Key::Collapse)
    }
}

impl Default for Facts {
    fn default() -> Self {
        Self { display: Key::Inline, visibility: Key::Visible, pointer: Key::Auto, flags: 0, summary: None }
    }
}

#[derive(Default)]
struct Memo {
    root: Option<NodeId>,
    facts: Option<Facts>,
}

#[derive(Default)]
struct SlotMap {
    by_name: HashMap<Box<str>, NodeId>,
    occupied: HashSet<NodeId>,
}

impl SlotMap {
    fn collect(d: &Dom, root: NodeId) -> Self {
        let mut map = Self::default();
        for slot in d.descendants(root).filter(|&n| d.is_html(n, "slot")) {
            let name = d.attr(slot, "name").unwrap_or_default();
            if !map.by_name.contains_key(name) {
                map.by_name.insert(name.into(), slot);
            }
        }
        if let Kind::Fragment { host: Some(host), .. } = d.kind(root) {
            for child in d.children(*host) {
                if let Some(slot) = map.slot(d, child) {
                    map.occupied.insert(slot);
                }
            }
        }
        map
    }

    fn slot(&self, d: &Dom, child: NodeId) -> Option<NodeId> {
        let name = match d.kind(child) {
            Kind::Element(_) => d.attr(child, "slot").unwrap_or_default(),
            Kind::Text(_) | Kind::Cdata(_) => "",
            _ => return None,
        };
        self.by_name.get(name).copied()
    }
}

struct ScopeEntry {
    sheets: Box<[Weak<SharedSheet>]>,
    index: Weak<ScopeIndex>,
}

pub struct Style {
    sheets: HashMap<NodeId, Sheet>,
    sheet_sources: HashMap<u64, Weak<SharedSheet>>,
    changed_sheets: HashSet<NodeId>,
    scopes: HashMap<NodeId, Scope>,
    scope_indices: HashMap<u64, ScopeEntry>,
    context_scopes: Vec<NodeId>,
    has_slotted: bool,
    memo: HashMap<NodeId, Memo>,
    flat_slots: HashMap<NodeId, SlotMap>,
    version: Option<u64>,
    path: Vec<NodeId>,
    roots: Vec<NodeId>,
}

impl Default for Style {
    fn default() -> Self {
        Self::new()
    }
}

impl Style {
    pub fn new() -> Style {
        Self {
            sheets: HashMap::new(),
            sheet_sources: HashMap::new(),
            changed_sheets: HashSet::new(),
            scopes: HashMap::new(),
            scope_indices: HashMap::new(),
            context_scopes: Vec::new(),
            has_slotted: false,
            memo: HashMap::new(),
            flat_slots: HashMap::new(),
            version: None,
            path: Vec::new(),
            roots: Vec::new(),
        }
    }

    fn shared_sheet(&mut self, css: &str, source: impl FnOnce() -> Rc<String>) -> Option<Rc<SharedSheet>> {
        if css.is_empty() {
            return None;
        }
        let key = self.sheet_sources.hasher().hash_one(css);
        if let Some(sheet) =
            self.sheet_sources.get(&key).and_then(Weak::upgrade).filter(|sheet| sheet.source.as_str() == css)
        {
            return Some(sheet);
        }
        if self.sheet_sources.len() > self.sheets.len().saturating_add(64) {
            self.sheet_sources.retain(|_, sheet| sheet.strong_count() != 0);
        }
        let sheet = Rc::new(SharedSheet { source: source(), parsed: OnceCell::new() });
        self.sheet_sources.insert(key, Rc::downgrade(&sheet));
        Some(sheet)
    }

    pub fn set_sheet(&mut self, owner: NodeId, doc: NodeId, css: &str, media: &str) {
        let source_stamp = Some(self.sheets.hasher().hash_one((css, media)));
        if self.sheets.get(&owner).is_some_and(|sheet| {
            sheet.source_stamp == source_stamp
                && sheet.doc == Some(doc)
                && sheet.shared.as_ref().map_or("", |s| s.source.as_str()) == css
                && !sheet.local.as_ref().is_some_and(|rules| rules.edited)
        }) {
            return;
        }
        let sheet = Sheet {
            doc: Some(doc),
            source_stamp,
            active: media_matches(media),
            shared: self.shared_sheet(css, || Rc::new(css.to_owned())),
            ..Sheet::default()
        };
        self.sheets.insert(owner, sheet);
        self.changed_sheets.insert(owner);
    }

    pub fn set_shared_sheet(&mut self, owner: NodeId, doc: NodeId, css: Rc<String>, media: &str) {
        let sheet = Sheet {
            doc: Some(doc),
            active: media_matches(media),
            shared: self.shared_sheet(&css, || Rc::clone(&css)),
            ..Sheet::default()
        };
        self.sheets.insert(owner, sheet);
        self.changed_sheets.insert(owner);
    }

    pub fn ensure_sheet(&mut self, owner: NodeId, doc: NodeId, css: &str, media: &str) {
        let stamp = self.sheets.hasher().hash_one((css, media));
        if let Some(sheet) = self.sheets.get_mut(&owner)
            && (sheet.source_stamp == Some(stamp)
                && (css.is_empty() || sheet.shared.as_ref().is_some_and(|s| s.source.as_str() == css))
                || sheet.source_stamp.is_none() && css.is_empty())
        {
            let active = media_matches(media);
            if sheet.doc != Some(doc) || sheet.active != active {
                self.changed_sheets.insert(owner);
            }
            sheet.doc = Some(doc);
            sheet.source_stamp = Some(stamp);
            sheet.active = active;
            return;
        }
        self.set_sheet(owner, doc, css, media);
    }

    pub fn set_sheet_opaque(&mut self, owner: NodeId, opaque: bool) {
        if let Some(sheet) = self.sheets.get_mut(&owner) {
            sheet.opaque = opaque;
        }
    }

    pub fn is_opaque(&self, owner: NodeId) -> bool {
        self.sheets.get(&owner).is_some_and(|sheet| sheet.opaque)
    }

    pub fn drop_sheet(&mut self, owner: NodeId) {
        if self.sheets.remove(&owner).is_some() {
            self.changed_sheets.insert(owner);
        }
    }

    pub fn drop_document(&mut self, doc: NodeId) {
        self.sheets.retain(|owner, sheet| {
            let keep = *owner != doc && sheet.doc != Some(doc);
            if !keep {
                self.changed_sheets.insert(*owner);
            }
            keep
        });
        self.sheet_sources.retain(|_, sheet| sheet.strong_count() != 0);
    }

    pub fn insert_rule(&mut self, owner: NodeId, idx: usize, css: &str) -> Result<usize, String> {
        if idx > self.rule_count(owner) {
            return Err("IndexSizeError: rule index is out of range".into());
        }
        let mut items = Items::new(css, false);
        let item = items.next().ok_or("SyntaxError: expected a CSS rule")?;
        if items.next().is_some() || items.invalid || !valid_top(&item) {
            return Err("SyntaxError: expected exactly one valid CSS rule".into());
        }
        let text = item.text.trim().into();
        let sheet = self.sheets.entry(owner).or_insert_with(|| Sheet { active: true, ..Sheet::default() }).edit_rules();
        if sheet.next_insert == INSERTED {
            return Err("IndexSizeError: too many rules".into());
        }
        let id = INSERTED | sheet.next_insert;
        if !sheet.install(id, item) {
            return Err("SyntaxError: invalid CSS rule".into());
        }
        sheet.next_insert += 1;
        sheet.inserted.insert(id, text);
        sheet.slots.insert(idx, id);
        sheet.edited = true;
        self.changed_sheets.insert(owner);
        Ok(idx)
    }

    pub fn delete_rule(&mut self, owner: NodeId, idx: usize) -> Result<(), String> {
        let Some(owner_sheet) =
            self.sheets.get_mut(&owner).filter(|s| s.rules().is_some_and(|rules| idx < rules.slots.len()))
        else {
            return Err("IndexSizeError: rule index is out of range".into());
        };
        let sheet = owner_sheet.edit_rules();
        let id = sheet.slots.remove(idx);
        sheet.body.remove(&id);
        sheet.inserted.remove(&id);
        sheet.edited = true;
        self.changed_sheets.insert(owner);
        Ok(())
    }

    pub fn rules(&self, d: &Dom, owner: NodeId) -> Vec<String> {
        let Some(sheet) = self.sheets.get(&owner).and_then(Sheet::rules) else { return Vec::new() };
        let source = d.is_html(owner, "style").then(|| d.text_content(owner));
        sheet.slots.iter().map(|&id| sheet.text(id, source.as_deref())).collect()
    }

    pub fn rule_count(&self, owner: NodeId) -> usize {
        self.sheets.get(&owner).and_then(Sheet::rules).map_or(0, |rules| rules.slots.len())
    }

    pub fn rule_at(&self, d: &Dom, owner: NodeId, index: usize) -> Option<String> {
        let rules = self.sheets.get(&owner)?.rules()?;
        let &id = rules.slots.get(index)?;
        let source = (id & INSERTED == 0 && d.is_html(owner, "style")).then(|| d.text_content(owner));
        Some(rules.text(id, source.as_deref()))
    }

    fn prepare(&mut self, d: &Dom) {
        let version = d.style_version();
        if self.version == Some(version) && self.changed_sheets.is_empty() {
            return;
        }
        let previous = self.version.replace(version);
        let mut sync = !self.changed_sheets.is_empty();
        if previous != Some(version) {
            let changes = previous.and_then(|previous| d.style_changes_since(previous));
            if let Some(changes) = changes {
                for change in changes {
                    match *change {
                        StyleChange::Attr { node, ref name, ref old } => {
                            if matches!(&**name, "media" | "disabled") && self.sheets.contains_key(&node) {
                                sync = true;
                            }
                            self.attribute_changed(d, node, name, old.as_deref());
                        }
                        StyleChange::Tree { parent, root } => {
                            sync |= self.sheet_moved(d, parent, root);
                            self.tree_changed(d, parent, root);
                        }
                        StyleChange::Text { node } => {
                            if let Some(parent) = d.parent(node) {
                                self.invalidate_effect(d, parent, self.effect(d, parent, |scope| scope.deps.text));
                            }
                        }
                        StyleChange::State { node } => self.state_changed(d, node),
                        StyleChange::Reset => {
                            self.memo.clear();
                            self.flat_slots.clear();
                            sync = true;
                            break;
                        }
                    }
                }
            } else {
                self.memo.clear();
                self.flat_slots.clear();
                sync = true;
            }
            // A freed subtree can no longer be walked. Its IDs are never reused.
            if self.memo.len() > d.node_count().saturating_add(64) {
                self.memo.retain(|&node, _| d.exists(node));
                self.flat_slots.retain(|&node, _| d.exists(node));
            }
        }
        if sync {
            self.sync_scopes(d);
        }
    }

    fn sheet_moved(&self, d: &Dom, parent: NodeId, root: NodeId) -> bool {
        if self.sheets.is_empty() {
            return false;
        }
        if self.sheets.contains_key(&root) {
            return true;
        }
        if !d.exists(root) {
            return self.sheets.keys().any(|&owner| !d.exists(owner));
        }
        let has_children = d.first_child(root).is_some();
        if (has_children || d.el(root).is_some_and(|el| el.shadow.is_some()))
            && d.document_of(parent) != d.document_of(root)
        {
            return true;
        }
        has_children && self.sheets.keys().any(|&owner| d.contains(root, owner))
    }

    fn sync_scopes(&mut self, d: &Dom) {
        let mut mounted: Vec<_> = self
            .sheets
            .iter_mut()
            .filter_map(|(&owner, sheet)| {
                if !d.exists(owner) {
                    return None;
                }
                let root = d.root(owner);
                if matches!(d.kind(root), Kind::Document(_)) {
                    sheet.doc = Some(root);
                } else {
                    let host = d.shadow_host(root)?;
                    sheet.doc = d.document_of(host).or(sheet.doc);
                }
                if d.attr(owner, "disabled").is_some()
                    || !d.attr(owner, "media").map_or(sheet.active, media_matches)
                    || sheet.rules().is_none_or(|rules| rules.body.is_empty())
                {
                    return None;
                }
                Some((root, owner))
            })
            .collect();
        mounted.sort_unstable_by(|&(a_root, a), &(b_root, b)| a_root.cmp(&b_root).then_with(|| d.compare(a, b)));
        let mut removed = Vec::new();
        self.scopes.retain(|&root, _| {
            let exists = mounted.binary_search_by_key(&root, |&(root, _)| root).is_ok();
            if !exists {
                removed.push(root);
            }
            exists
        });
        let mut changed = !removed.is_empty();
        for root in removed {
            self.invalidate_scope(d, root);
        }
        for group in mounted.chunk_by(|a, b| a.0 == b.0) {
            let root = group[0].0;
            if self.scopes.get(&root).is_some_and(|scope| {
                scope.owners.iter().copied().eq(group.iter().map(|&(_, owner)| owner))
                    && !scope.owners.iter().any(|owner| self.changed_sheets.contains(owner))
            }) {
                continue;
            }
            let owners: Box<[_]> = group.iter().map(|&(_, owner)| owner).collect();
            let scope = Scope { index: self.scope_index(&owners), owners };
            self.scopes.insert(root, scope);
            self.invalidate_scope(d, root);
            changed = true;
        }
        self.changed_sheets.clear();
        if changed {
            self.has_slotted = self.scopes.values().any(|s| !s.slotted.is_empty());
            self.context_scopes.clear();
            self.context_scopes.extend(
                self.scopes
                    .iter()
                    .filter_map(|(&root, scope)| (is_shadow(d, root) && scope.deps.host_context).then_some(root)),
            );
        }
    }

    fn scope_index(&mut self, owners: &[NodeId]) -> Rc<ScopeIndex> {
        let build = || Rc::new(ScopeIndex::build(owners.iter().map(|owner| &self.sheets[owner])));
        let mut hash = self.scope_indices.hasher().build_hasher();
        for owner in owners {
            let sheet = &self.sheets[owner];
            let Some(source) = sheet.shared.as_ref().filter(|_| sheet.local.is_none()) else { return build() };
            Rc::as_ptr(source).hash(&mut hash);
        }
        let key = hash.finish();
        if let Some(entry) = self.scope_indices.get(&key).filter(|entry| {
            entry.sheets.len() == owners.len()
                && entry.sheets.iter().zip(owners).all(|(sheet, owner)| {
                    self.sheets[owner].shared.as_ref().is_some_and(|s| Rc::as_ptr(s) == sheet.as_ptr())
                })
        }) && let Some(index) = entry.index.upgrade()
        {
            return index;
        }
        let index = build();
        if self.scope_indices.len() > self.scopes.len().saturating_add(64) {
            self.scope_indices.retain(|_, entry| entry.index.strong_count() != 0);
        }
        let sheets = owners.iter().filter_map(|owner| self.sheets[owner].shared.as_ref().map(Rc::downgrade)).collect();
        self.scope_indices.insert(key, ScopeEntry { sheets, index: Rc::downgrade(&index) });
        index
    }

    fn effect(&self, d: &Dom, node: NodeId, effect: impl Fn(&Scope) -> Impact) -> Impact {
        if self.scopes.is_empty() {
            return Impact::None;
        }
        let mut result = self.scopes.get(&d.root(node)).map_or(Impact::None, &effect);
        let shadows = [Some(node), d.parent(node)];
        for shadow in shadows.into_iter().flatten().filter_map(|node| d.el(node).and_then(|el| el.shadow)) {
            if let Some(scope) = self.scopes.get(&shadow) {
                result = result.max(effect(scope));
            }
        }
        for root in &self.context_scopes {
            result = result.max(effect(&self.scopes[root]));
        }
        result
    }

    fn attribute_changed(&mut self, d: &Dom, node: NodeId, name: &str, old: Option<&str>) {
        if self.memo.is_empty() && self.flat_slots.is_empty() {
            return;
        }
        let native = match name {
            "style" | "hidden" | "inert" | "open" | "popover" => Impact::Local,
            "type" if d.is_html(node, "input") => Impact::Local,
            "slot" => {
                if let Some(host) = d.parent(node)
                    && let Some(root) = d.el(host).and_then(|el| el.shadow)
                {
                    self.flat_slots.remove(&root);
                    self.invalidate_branch(d, host);
                }
                Impact::None
            }
            "name" if d.is_html(node, "slot") => {
                let root = d.root(node);
                if let Some(host) = d.shadow_host(root) {
                    self.flat_slots.remove(&root);
                    self.invalidate_branch(d, host);
                }
                Impact::None
            }
            _ => Impact::None,
        };
        let selector = if self.scopes.is_empty() {
            Impact::None
        } else {
            let folded = folded(name);
            let current = if name == "class" { d.attr(node, "class").unwrap_or_default() } else { "" };
            self.effect(d, node, |scope| scope.deps.attribute(&scope.buckets, &folded, old, current))
        };
        self.invalidate_effect(d, node, native.max(selector));
    }

    fn tree_changed(&mut self, d: &Dom, parent: NodeId, root: NodeId) {
        if self.memo.is_empty() && self.flat_slots.is_empty() {
            return;
        }
        if self.memo.contains_key(&root)
            || d.first_child(root).is_some()
            || d.el(root).is_some_and(|el| el.shadow.is_some())
        {
            self.invalidate_branch(d, root);
        }
        if !d.exists(parent) {
            return;
        }

        let mut effect = self.effect(d, parent, |scope| scope.deps.tree);
        if d.is_html(parent, "details")
            || d.is_html(parent, "fieldset")
            || matches!(d.tag(parent), "textarea" | "select" | "optgroup")
        {
            effect = effect.max(Impact::Local);
        }
        if let Some(shadow) = d.el(parent).and_then(|el| el.shadow)
            && self.flat_slots.remove(&shadow).is_some()
        {
            effect = effect.max(Impact::Local);
        }
        let scope = d.root(parent);
        if let Some(host) = d.shadow_host(scope)
            && self.flat_slots.contains_key(&scope)
            && (!d.exists(root) || d.is_html(root, "slot") || d.descendants(root).any(|n| d.is_html(n, "slot")))
        {
            self.flat_slots.remove(&scope);
            self.invalidate_branch(d, host);
        }
        self.invalidate_effect(d, parent, effect);
    }

    fn state_changed(&mut self, d: &Dom, mut node: NodeId) {
        if self.memo.is_empty() {
            return;
        }
        loop {
            let effect = self.effect(d, node, |scope| scope.deps.state);
            let native = if d.attr(node, "popover").is_some() { Impact::Local } else { Impact::None };
            self.invalidate_effect(d, node, effect.max(native));
            let Some(host) = d.shadow_host(d.root(node)) else { return };
            node = host;
        }
    }

    fn invalidate_effect(&mut self, d: &Dom, node: NodeId, impact: Impact) {
        let root = match impact {
            Impact::None => return,
            Impact::Local => node,
            Impact::Siblings => d.parent(node).unwrap_or(node),
            Impact::Scope => {
                self.invalidate_scope(d, d.root(node));
                return;
            }
        };
        let host = if self.flat_slots.is_empty() {
            None
        } else {
            let scope = d.root(root);
            self.flat_slots.get(&scope).filter(|slots| !slots.occupied.is_empty()).and_then(|_| d.shadow_host(scope))
        };
        self.invalidate_branch(d, host.unwrap_or(root));
    }

    fn invalidate_scope(&mut self, d: &Dom, root: NodeId) {
        self.invalidate_branch(d, d.shadow_host(root).unwrap_or(root));
    }

    fn invalidate_branch(&mut self, d: &Dom, root: NodeId) {
        if self.memo.is_empty() {
            return;
        }
        let mut node = root;
        loop {
            self.memo.remove(&node);
            if self.memo.is_empty() {
                return;
            }
            if let Some(child) = d.el(node).and_then(|el| el.shadow).or_else(|| d.first_child(node)) {
                node = child;
                continue;
            }
            loop {
                if node == root {
                    return;
                }
                if let Some(host) = d.shadow_host(node) {
                    if let Some(child) = d.first_child(host) {
                        node = child;
                        break;
                    }
                    node = host;
                } else if let Some(next) = d.next(node) {
                    node = next;
                    break;
                } else if let Some(parent) = d.parent(node) {
                    node = parent;
                } else {
                    return;
                }
            }
        }
    }

    fn cache_root(&mut self, d: &Dom, el: NodeId) -> NodeId {
        if let Some(root) = self.memo.get(&el).and_then(|m| m.root) {
            return root;
        }
        let mut at = el;
        let root = loop {
            if let Some(root) = self.memo.get(&at).and_then(|m| m.root) {
                break root;
            }
            self.roots.push(at);
            let Some(parent) = d.parent(at) else { break at };
            at = parent;
        };
        for id in self.roots.drain(..) {
            self.memo.entry(id).or_default().root = Some(root);
        }
        root
    }

    fn flat_parent(&mut self, d: &Dom, el: NodeId) -> Option<NodeId> {
        let parent = d.parent(el)?;
        if let Kind::Fragment { host, shadow: Some(_) } = d.kind(parent) {
            return *host;
        }
        if let Some(root) = d.el(parent).and_then(|e| e.shadow) {
            return self.flat_slots.entry(root).or_insert_with(|| SlotMap::collect(d, root)).slot(d, el);
        }
        if d.is_html(parent, "slot") {
            let root = self.cache_root(d, parent);
            if is_shadow(d, root)
                && self.flat_slots.entry(root).or_insert_with(|| SlotMap::collect(d, root)).occupied.contains(&parent)
            {
                return None;
            }
        }
        Some(parent)
    }

    fn slotted_scope(&self, d: &Dom, el: NodeId) -> Option<(NodeId, &Scope)> {
        let shadow = d.el(d.parent(el)?)?.shadow?;
        let scope = self.scopes.get(&shadow).filter(|scope| !scope.slotted.is_empty())?;
        match self.flat_slots.get(&shadow) {
            Some(map) => map.slot(d, el),
            None => d.slot_of(el),
        }?;
        Some((shadow, scope))
    }

    fn visit<'a>(
        &'a self,
        d: &Dom,
        el: NodeId,
        root: NodeId,
        inline: &'a [Decl],
        mask: u32,
        mut f: impl FnMut(&'a Decl, Rank),
    ) {
        if let Some(scope) = self.scopes.get(&root) {
            scope.visit(d, el, root, Reach::Local, mask, &mut f);
        }
        if let Some(shadow) = d.el(el).and_then(|e| e.shadow)
            && let Some(scope) = self.scopes.get(&shadow)
        {
            scope.visit(d, el, shadow, Reach::Host, mask, &mut f);
        }
        if self.has_slotted
            && let Some((shadow, scope)) = self.slotted_scope(d, el)
        {
            scope.visit(d, el, shadow, Reach::Slotted, mask, &mut f);
        }
        for decl in inline {
            f(decl, Rank::inline(decl.important()));
        }
    }

    fn winners<'a>(
        &'a self,
        d: &Dom,
        el: NodeId,
        root: NodeId,
        inline: &'a [Decl],
        mask: u32,
    ) -> [Option<Winner<'a>>; Prop::COUNT] {
        let mut winners = [None; Prop::COUNT];
        self.visit(d, el, root, inline, mask, |decl, rank| {
            if let Property::Known(prop, _) = decl.name
                && mask & prop.bit() != 0
            {
                elect(&mut winners[prop as usize], decl, rank);
            }
        });
        winners
    }

    fn winner_value<'a>(
        &'a self,
        d: &Dom,
        el: NodeId,
        root: NodeId,
        inline: &'a [Decl],
        prop: Prop,
        mut winner: Option<Winner<'a>>,
    ) -> Option<Value> {
        let mut excluded = Vec::new();
        loop {
            let best = winner?;
            let value = self.resolve_value(d, el, prop, best.value);
            if value.key() != Some(Key::RevertLayer) {
                return Some(value);
            }
            if excluded.len() == RULE_DEPTH {
                return Some(Value::Keyword(Key::Revert));
            }
            excluded.push(best.rank.group());
            let mut next = None;
            self.visit(d, el, root, inline, prop.bit(), |decl, rank| {
                if matches!(decl.name, Property::Known(p, _) if p == prop) && !excluded.contains(&rank.group()) {
                    elect(&mut next, decl, rank);
                }
            });
            winner = next;
        }
    }
}

fn ua_display(d: &Dom, el: NodeId) -> Key {
    if d.attr(el, "hidden").is_some() {
        return Key::None;
    }
    let tag = d.tag(el);
    if !d.is_html(el, tag) {
        return Key::Inline;
    }
    if d.attr(el, "popover").is_some()
        && !d.has_ui_state(el, UI_POPOVER)
        && !(tag == "dialog" && d.attr(el, "open").is_some())
    {
        return Key::None;
    }
    match tag {
        "head" | "script" | "style" | "template" | "link" | "meta" | "base" | "title" | "param" | "area"
        | "datalist" | "noscript" => Key::None,
        "dialog" if d.attr(el, "open").is_none() => Key::None,
        "input" if d.attr(el, "type").is_some_and(|s| s.eq_ignore_ascii_case("hidden")) => Key::None,
        "html" | "body" | "address" | "article" | "aside" | "blockquote" | "caption" | "center" | "dd" | "details"
        | "dialog" | "dir" | "div" | "dl" | "dt" | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1"
        | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "legend" | "listing" | "main" | "menu"
        | "nav" | "ol" | "p" | "plaintext" | "pre" | "search" | "section" | "ul" | "xmp" => Key::Block,
        "li" | "summary" => Key::ListItem,
        "table" => Key::Table,
        "thead" => Key::TableHeaderGroup,
        "tbody" => Key::TableRowGroup,
        "tfoot" => Key::TableFooterGroup,
        "tr" => Key::TableRow,
        "th" | "td" => Key::TableCell,
        "col" => Key::TableColumn,
        "colgroup" => Key::TableColumnGroup,
        "button" | "input" | "select" | "textarea" => Key::InlineBlock,
        "ruby" => Key::Ruby,
        "rt" => Key::RubyText,
        _ => Key::Inline,
    }
}

fn initial_value(name: &str) -> &'static str {
    cssparser::match_ignore_ascii_case! { name,
        "color" => "rgb(0, 0, 0)", "background-color" => "rgba(0, 0, 0, 0)",
        "background-image" | "text-decoration-line" | "box-shadow" | "text-shadow"
        | "filter" | "backdrop-filter" | "transform" | "animation-name" | "appearance"
        | "float" | "clear" | "list-style-image" | "contain" | "container-type"
        | "grid-template-columns" | "grid-template-rows" | "grid-template-areas"
        | "max-width" | "max-height" | "will-change" => "none",
        "top" | "right" | "bottom" | "left" | "inset" | "min-width" | "min-height"
        | "cursor" | "user-select" | "touch-action" | "flex-basis" | "grid-auto-columns"
        | "grid-auto-rows" | "grid-column" | "grid-row" | "aspect-ratio" => "auto",
        "justify-content" | "align-items" | "align-self" | "justify-items" | "align-content"
        | "column-gap" | "row-gap" | "gap" | "line-height" | "letter-spacing" | "word-spacing"
        | "font-style" | "font-stretch" | "mix-blend-mode" | "word-break" | "overflow-wrap" => "normal",
        "margin" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left"
        | "padding" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left"
        | "border-radius" | "text-indent" | "outline-offset" => "0px",
        "transition-duration" | "transition-delay" | "animation-duration" | "animation-delay" => "0s",
        "transition-property" => "all", "animation-iteration-count" | "flex-shrink" => "1",
        "flex-grow" | "order" => "0",
        "animation-timing-function" | "transition-timing-function" => "ease",
        "animation-direction" => "normal", "animation-fill-mode" => "none", "animation-play-state" => "running",
        "font-size" => "16px", "font-weight" => "400", "font-family" => "serif",
        "text-align" => "start", "direction" => "ltr", "writing-mode" => "horizontal-tb",
        "vertical-align" => "baseline", "content-visibility" => "visible", "box-sizing" => "content-box",
        "overflow-x" | "overflow-y" => "visible", "text-overflow" => "clip", "resize" => "none",
        "flex-direction" => "row", "flex-wrap" => "nowrap",
        "list-style-type" => "disc", "list-style-position" => "outside",
        "background-position" => "0% 0%", "background-size" => "auto", "background-repeat" => "repeat",
        "background-attachment" => "scroll", "background-clip" => "border-box",
        "background-origin" => "padding-box", "background-blend-mode" => "normal",
        "border-collapse" => "separate", "border-spacing" => "0px", "border" => "0px none rgb(0, 0, 0)",
        "border-width" | "border-top-width" | "border-left-width" | "border-right-width" | "border-bottom-width" => "0px",
        "border-style" | "border-top-style" | "border-left-style" | "border-right-style" | "border-bottom-style" => "none",
        "border-color" | "border-top-color" | "border-left-color" | "border-right-color" | "border-bottom-color" => "rgb(0, 0, 0)",
        "outline-style" => "none", "outline-width" => "0px", "outline-color" => "rgb(0, 0, 0)",
        _ => "",
    }
}

fn inline_value<'i>(text: &'i str, prop: &str) -> Option<RawDecl<'i>> {
    let mut winner = None::<RawDecl<'_>>;
    for item in Items::new(text, true) {
        if item.body.is_some() {
            continue;
        }
        let Some(decl) = declaration(item.head, |name| name.eq_ignore_ascii_case(prop)) else { continue };
        if decl.important || winner.as_ref().is_none_or(|w| !w.important) {
            winner = Some(decl);
        }
    }
    winner
}

fn inherited_key(prop: Prop, value: Option<Value>, ua: Key, parent: Key) -> Key {
    match value.as_ref().and_then(Value::key) {
        None | Some(Key::Revert) => {
            if prop.inherits() {
                parent
            } else {
                ua
            }
        }
        Some(Key::Inherit) => parent,
        Some(Key::Unset) if prop.inherits() => parent,
        Some(Key::Unset | Key::Initial) => prop.initial().key().unwrap_or(ua),
        Some(k) => k,
    }
}

impl Style {
    fn local_facts(&self, d: &Dom, el: NodeId, root: NodeId, parent: Facts) -> Facts {
        let mut flags = parent.flags & (SUPPRESSED | TRANSPARENT | INERT);
        if parent.flags & CLOSED_DETAILS != 0 && parent.summary != Some(el) {
            flags |= SUPPRESSED;
        }
        if d.el(el).is_none() {
            return Facts { flags, ..parent_without_structure(parent) };
        }
        let inline = inline_decls(d, el);
        let winners = self.winners(d, el, root, &inline, Prop::FACTS);
        let value = |p: Prop| self.winner_value(d, el, root, &inline, p, winners[p as usize]);
        let display = inherited_key(Prop::Display, value(Prop::Display), ua_display(d, el), parent.display);
        let visibility = inherited_key(Prop::Visibility, value(Prop::Visibility), Key::Visible, parent.visibility);
        let pointer = inherited_key(Prop::Pointer, value(Prop::Pointer), Key::Auto, parent.pointer);
        let closed_dialog = d.is_html(el, "dialog") && d.attr(el, "open").is_none();
        let svg_without_graphics = matches!(
            d.tag(el),
            "defs"
                | "desc"
                | "title"
                | "metadata"
                | "symbol"
                | "linearGradient"
                | "radialGradient"
                | "stop"
                | "clipPath"
                | "mask"
                | "pattern"
                | "marker"
                | "filter"
        ) && d.el(el).is_some_and(|el| el.name.ns == ns!(svg));
        if display == Key::None
            || value(Prop::ContentVisibility).and_then(|v| v.key()) == Some(Key::Hidden)
            || closed_dialog
            || svg_without_graphics
        {
            flags |= SUPPRESSED;
        }
        if matches!(value(Prop::Opacity), Some(Value::Number(n)) if n == 0.0) {
            flags |= TRANSPARENT;
        }
        if d.attr(el, "inert").is_some() {
            flags |= INERT;
        }
        let summary = if d.is_html(el, "details") && d.attr(el, "open").is_none() {
            flags |= CLOSED_DETAILS;
            d.children(el).find(|&child| d.is_html(child, "summary"))
        } else {
            None
        };
        Facts { display, visibility, pointer, flags, summary }
    }

    fn facts(&mut self, d: &Dom, el: NodeId) -> Facts {
        self.prepare(d);
        if !d.exists(el) {
            return Facts { flags: SUPPRESSED | INERT, ..Facts::default() };
        }
        if let Some(facts) = self.memo.get(&el).and_then(|m| m.facts) {
            return facts;
        }
        let mut at = el;
        let mut parent = loop {
            if let Some(facts) = self.memo.get(&at).and_then(|m| m.facts) {
                break facts;
            }
            self.path.push(at);
            let Some(next) = self.flat_parent(d, at) else {
                break if d.parent(at).is_some() {
                    Facts { flags: SUPPRESSED, ..Facts::default() }
                } else {
                    Facts::default()
                };
            };
            at = next;
        };
        while let Some(id) = self.path.pop() {
            let root = if self.scopes.is_empty() { id } else { self.cache_root(d, id) };
            parent = self.local_facts(d, id, root, parent);
            self.memo.entry(id).or_default().facts = Some(parent);
        }
        parent
    }

    pub fn hidden(&mut self, d: &Dom, el: NodeId) -> bool {
        let facts = self.facts(d, el);
        facts.display == Key::Contents || facts.hidden_content()
    }

    pub fn hidden_content(&mut self, d: &Dom, el: NodeId) -> bool {
        self.facts(d, el).hidden_content()
    }

    pub fn inert(&mut self, d: &Dom, el: NodeId) -> bool {
        let facts = self.facts(d, el);
        facts.flags & (INERT | TRANSPARENT) != 0 || facts.pointer == Key::None
    }

    pub fn is_block(&mut self, d: &Dom, el: NodeId) -> bool {
        self.facts(d, el).display.blocks()
    }

    fn specified(&mut self, d: &Dom, el: NodeId, prop: Prop) -> Option<Value> {
        let root = if self.scopes.is_empty() { el } else { self.cache_root(d, el) };
        let inline = inline_decls(d, el);
        let winner = self.winners(d, el, root, &inline, prop.bit())[prop as usize];
        self.winner_value(d, el, root, &inline, prop, winner)
    }

    pub fn computed(&mut self, d: &Dom, el: NodeId, prop: &str) -> String {
        if prop.eq_ignore_ascii_case("transition-duration") || prop.eq_ignore_ascii_case("animation-duration") {
            return "0s".into();
        }
        if prop.eq_ignore_ascii_case("animation-name") {
            return "none".into();
        }
        if prop.starts_with("--") {
            self.prepare(d);
            return self.resolve_custom(d, el, prop, &mut Resolve::new()).unwrap_or_default();
        }
        let prop = match Prop::named(prop) {
            Some(Prop::Display) => return self.facts(d, el).display.text().into(),
            Some(Prop::Visibility) => return self.facts(d, el).visibility.text().into(),
            Some(Prop::Pointer) => return self.facts(d, el).pointer.text().into(),
            None => {
                let initial = initial_value(prop);
                let Some(raw) = d.attr(el, "style").and_then(|s| inline_value(s, prop)) else { return initial.into() };
                if raw.var {
                    self.prepare(d);
                    return self.substitute(d, el, raw.value, &mut Resolve::new()).unwrap_or_else(|_| initial.into());
                }
                return match Key::parse(raw.value) {
                    Some(k) if k.global() => initial.into(),
                    _ => raw.value.into(),
                };
            }
            Some(prop) => prop,
        };
        self.prepare(d);
        let mut at = el;
        while d.exists(at) {
            let specified = self.specified(d, at, prop);
            let inherit = match &specified {
                None | Some(Value::Keyword(Key::Revert | Key::Unset)) => prop.inherits(),
                Some(Value::Keyword(Key::Inherit)) => true,
                Some(Value::Keyword(Key::Initial)) => false,
                Some(value) => return value.text().into_owned(),
            };
            if !inherit {
                break;
            }
            let Some(parent) = self.flat_parent(d, at) else { break };
            at = parent;
        }
        prop.initial().text().into_owned()
    }

    fn resolve_value(&self, d: &Dom, el: NodeId, prop: Prop, value: &Value) -> Value {
        let Value::Var(raw) = value else { return value.clone() };
        self.substitute(d, el, raw, &mut Resolve::new())
            .ok()
            .and_then(|text| parsed_value(prop, &text, false))
            .unwrap_or(Value::Keyword(Key::Unset))
    }

    fn resolve_root(&self, d: &Dom, mut el: NodeId, state: &mut Resolve) -> Result<NodeId, VarError> {
        loop {
            if let Some(root) = self.memo.get(&el).and_then(|m| m.root) {
                return Ok(root);
            }
            let Some(parent) = d.parent(el) else { return Ok(el) };
            state.visit_node()?;
            el = parent;
        }
    }

    fn resolve_custom(&self, d: &Dom, start: NodeId, name: &str, state: &mut Resolve) -> Result<String, VarError> {
        let index = state.stack.len();
        if index >= VAR_DEPTH || state.calls_left == 0 {
            return Err(VarError::Limit);
        }
        state.calls_left -= 1;
        let mut el = start;
        let mut scope = None;
        while d.exists(el) {
            state.visit_node()?;
            let root = if self.scopes.is_empty() {
                el
            } else if let Some(root) = scope {
                root
            } else {
                let root = self.resolve_root(d, el, state)?;
                scope = Some(root);
                root
            };
            let inline = inline_decls(d, el);
            let mut winner = None;
            let mut excluded = Vec::new();
            let best = loop {
                self.visit(d, el, root, &inline, CUSTOM_PROP, |decl, rank| {
                    if matches!(&decl.name, Property::Custom(n, _) if &**n == name) && !excluded.contains(&rank.group())
                    {
                        elect(&mut winner, decl, rank);
                    }
                });
                match winner {
                    Some(w) if w.value.key() == Some(Key::RevertLayer) && excluded.len() < RULE_DEPTH => {
                        excluded.push(w.rank.group());
                        winner = None;
                    }
                    other => break other,
                }
            };
            if let Some(best) = best {
                match best.value {
                    Value::Keyword(Key::Initial) => return Err(VarError::Invalid),
                    Value::Keyword(Key::Inherit | Key::Unset | Key::Revert | Key::RevertLayer) => (),
                    Value::Var(raw) => {
                        if let Some(cycle) = state.stack.iter().position(|(id, key)| *id == el && &**key == name) {
                            return Err(VarError::Cycle(cycle));
                        }
                        state.stack.push((el, name.into()));
                        let result = self.substitute(d, el, raw, state);
                        state.stack.pop();
                        return match result {
                            Err(VarError::Cycle(cycle)) if cycle == index => Err(VarError::Invalid),
                            other => other,
                        };
                    }
                    value => return Ok(value.text().into_owned()),
                }
            }
            let Some(parent) = d.flat_parent(el) else { break };
            if scope.is_some() && d.parent(el) != Some(parent) {
                scope = None;
            }
            el = parent;
        }
        Err(VarError::Invalid)
    }

    fn substitute(&self, d: &Dom, el: NodeId, text: &str, state: &mut Resolve) -> Result<String, VarError> {
        if text.len() > VAR_BYTES {
            return Err(VarError::Limit);
        }
        with_parser(text, |p| {
            let mut result = String::new();
            p.set_nested_block_limit(1 + BLOCK_DEPTH / (state.stack.len() as u8 + 1));
            p.parse_entirely(|p| {
                replace_var_tokens(p, &mut result, &mut |name| self.resolve_custom(d, el, name, state))
            })
            .map_err(|error| match error.kind {
                cssparser::ParseErrorKind::Custom(error) => error,
                _ => VarError::Invalid,
            })?;
            Ok(result)
        })
    }
}

fn parent_without_structure(parent: Facts) -> Facts {
    Facts { visibility: parent.visibility, pointer: parent.pointer, ..Facts::default() }
}

struct Resolve {
    stack: Vec<(NodeId, Box<str>)>,
    calls_left: usize,
    nodes_left: usize,
}

impl Resolve {
    fn new() -> Self {
        Self { stack: Vec::new(), calls_left: 256, nodes_left: VAR_NODE_BUDGET }
    }

    fn visit_node(&mut self) -> Result<(), VarError> {
        self.nodes_left = self.nodes_left.checked_sub(1).ok_or(VarError::Limit)?;
        Ok(())
    }
}

#[derive(Debug)]
enum VarError {
    Invalid,
    Cycle(usize),
    Limit,
}

fn append_var(out: &mut String, text: &str) -> Result<(), ParseError<VarError>> {
    if text.len() > VAR_BYTES - out.len() {
        return Err(ParseError::custom(VarError::Limit));
    }
    out.push_str(text);
    Ok(())
}

fn replace_var_tokens(
    p: &mut Parser<'_>,
    out: &mut String,
    resolve: &mut impl FnMut(&str) -> Result<String, VarError>,
) -> Result<(), ParseError<VarError>> {
    loop {
        let before = p.position();
        let Ok(token) = p.next_including_whitespace_and_comments() else { return Ok(()) };
        let close = match token {
            Token::Function(name) if name.eq_ignore_ascii_case("var") => {
                p.parse_nested_block(|p| {
                    let name = p.expect_ident_cloned()?;
                    if !name.starts_with("--") || name.len() == 2 {
                        return Err(ParseError::custom(VarError::Invalid));
                    }
                    let fallback = !p.is_exhausted();
                    if fallback {
                        p.expect_comma()?;
                    }
                    match resolve(&name) {
                        Ok(value) => {
                            append_var(out, &value)?;
                            scan_value(p, true, &mut false).map_err(|_| ParseError::custom(VarError::Invalid))
                        }
                        Err(VarError::Invalid) if fallback => replace_var_tokens(p, out, resolve),
                        Err(err) => Err(ParseError::custom(err)),
                    }
                })?;
                continue;
            }
            Token::Function(_) | Token::ParenthesisBlock => Some(")"),
            Token::SquareBracketBlock => Some("]"),
            Token::CurlyBracketBlock => Some("}"),
            token if token.is_parse_error() => return Err(ParseError::custom(VarError::Invalid)),
            _ => None,
        };
        append_var(out, p.slice_from(before))?;
        if let Some(close) = close {
            p.parse_nested_block(|p| replace_var_tokens(p, out, resolve))?;
            append_var(out, close)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::{ShadowMode, parse::html_name};

    fn append(d: &mut Dom, parent: NodeId, tag: &str) -> NodeId {
        let el = d.new_element(html_name(tag));
        d.append(parent, el);
        el
    }

    fn fixture(css: &str) -> (Dom, Style, NodeId, NodeId, NodeId) {
        let mut d = Dom::new();
        let doc = d.new_document("https://example.test/");
        let html = append(&mut d, doc, "html");
        let head = append(&mut d, html, "head");
        let owner = append(&mut d, head, "style");
        d.set_text_content(owner, css);
        let body = append(&mut d, html, "body");
        let mut styles = Style::new();
        styles.set_sheet(owner, doc, css, "");
        (d, styles, doc, owner, body)
    }

    #[test]
    fn incremental_style_matches_a_fresh_cascade_over_random_mutations() {
        let css = ".branch.collapse .leaf { display:none } \
            .leaf.covered { visibility:hidden } [data-hide] .leaf { opacity:0 }";
        let (mut d, mut style, doc, owner, body) = fixture(css);
        let mut fresh = Style::new();
        fresh.set_sheet(owner, doc, css, "");
        let mut nodes = Vec::new();
        for _ in 0..500 {
            let branch = append(&mut d, body, "article");
            d.set_attr(branch, "class", "branch");
            for _ in 0..9 {
                let leaf = append(&mut d, branch, "button");
                d.set_attr(leaf, "class", "leaf");
                nodes.push((branch, leaf));
            }
        }
        let mut seed = 0x256e_1b19_u32;
        for i in 0..10_000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let (branch, leaf) = nodes[seed as usize % nodes.len()];
            match (seed >> 16) & 7 {
                0 => d.set_attr(branch, "class", "branch collapse"),
                1 => d.set_attr(branch, "class", "branch unused"),
                2 => d.set_attr(leaf, "class", "leaf covered"),
                3 => d.set_attr(leaf, "class", "leaf unrelated"),
                4 => d.set_attr(branch, "data-hide", ""),
                5 => d.remove_attr(branch, "data-hide"),
                6 => d.set_attr(leaf, "data-unused", "ignored"),
                _ => d.append(branch, leaf),
            }
            let neighbor = nodes[((seed >> 3) as usize) % nodes.len()].1;
            fresh.version = None;
            for el in [leaf, neighbor] {
                assert_eq!(style.hidden(&d, el), fresh.hidden(&d, el), "hidden {i} {el:?}");
                assert_eq!(style.inert(&d, el), fresh.inert(&d, el), "inert {i} {el:?}");
                assert_eq!(style.computed(&d, el, "display"), fresh.computed(&d, el, "display"));
            }
        }
    }

    #[test]
    fn relative_selectors_follow_class_text_and_tree_changes() {
        let (mut d, mut s, _, _, body) = fixture(
            ".left:empty + .right {visibility:hidden} \
            article:has(.flag) > .leaf {display:none} \
            .group > :nth-child(2 of .item) {visibility:hidden}",
        );
        let group = append(&mut d, body, "article");
        d.set_attr(group, "class", "group");
        let left = append(&mut d, group, "div");
        d.set_attr(left, "class", "left item");
        let text = d.new_text("content");
        d.append(left, text);
        let right = append(&mut d, group, "button");
        d.set_attr(right, "class", "right leaf");
        let flag = append(&mut d, group, "div");
        assert!(!s.hidden(&d, right));
        d.set_text(text, "");
        assert!(s.hidden(&d, right));
        d.set_text(text, "content");
        assert!(!s.hidden(&d, right));
        d.set_attr(flag, "class", "flag");
        assert!(s.hidden(&d, right));
        d.append(body, flag);
        assert!(!s.hidden(&d, right));
        d.set_attr(right, "class", "right leaf item");
        assert!(s.hidden(&d, right));
        d.set_attr(left, "class", "left unrelated");
        assert!(!s.hidden(&d, right));
        d.set_attr(left, "class", "left item");
        assert!(s.hidden(&d, right));
        d.append(group, left);
        assert!(!s.hidden(&d, right));
    }

    #[test]
    fn inserting_first_slot_exposes_cached_light_children() {
        let (mut d, mut s, _, _, body) = fixture("");
        let host = append(&mut d, body, "div");
        let child = append(&mut d, host, "button");
        let shadow = d.attach_shadow(host, super::super::ShadowMode::Open).unwrap();
        let wrap = append(&mut d, shadow, "section");
        assert!(s.hidden(&d, child));
        let slot = append(&mut d, wrap, "slot");
        assert!(!s.hidden(&d, child));
        d.set_attr(slot, "name", "other");
        assert!(s.hidden(&d, child));
        d.set_attr(child, "slot", "other");
        assert!(!s.hidden(&d, child));
        d.remove(slot);
        assert!(s.hidden(&d, child));
    }

    #[test]
    fn cssom_edits_do_not_change_another_shadow_with_identical_sheets() {
        let (mut d, mut style, doc, _, body) = fixture("");
        let mut shadow_button = || {
            let host = append(&mut d, body, "div");
            let shadow = d.attach_shadow(host, super::super::ShadowMode::Open).unwrap();
            let owner = append(&mut d, shadow, "style");
            let button = append(&mut d, shadow, "button");
            (owner, button)
        };
        let (first, first_button) = shadow_button();
        let (second, second_button) = shadow_button();
        let css = "button { display: none }";
        style.set_sheet(first, doc, css, "");
        style.set_shared_sheet(second, doc, Rc::new(css.into()), "");
        assert!(style.hidden(&d, first_button));
        assert!(style.hidden(&d, second_button));

        style.insert_rule(first, 1, "button { display: block }").unwrap();
        assert!(!style.hidden(&d, first_button));
        assert!(style.hidden(&d, second_button));
        assert_eq!(style.rule_count(second), 1);

        style.delete_rule(second, 0).unwrap();
        assert!(!style.hidden(&d, second_button));
        style.delete_rule(first, 1).unwrap();
        assert!(style.hidden(&d, first_button));
        assert!(!style.hidden(&d, second_button));
    }

    #[test]
    fn identical_sheet_sets_in_different_orders_cascade_independently() {
        let (mut d, mut style, doc, _, body) = fixture("");
        for (values, expected) in [(["none", "grid"], "grid"), (["grid", "none"], "none")] {
            let host = append(&mut d, body, "div");
            let root = d.attach_shadow(host, ShadowMode::Open).unwrap();
            for value in values {
                let owner = append(&mut d, root, "style");
                style.set_sheet(owner, doc, &format!("button {{ display: {value} }}"), "");
            }
            let button = append(&mut d, root, "button");
            assert_eq!(style.computed(&d, button, "display"), expected);
        }
    }

    #[test]
    fn adopted_shadow_sheet_survives_dropping_its_former_document() {
        let (mut d, mut s, doc, _, body) = fixture("");
        let other = d.new_document("https://example.test/other");
        let html = append(&mut d, other, "html");
        let other_body = append(&mut d, html, "body");
        let host = append(&mut d, body, "div");
        let shadow = d.attach_shadow(host, super::super::ShadowMode::Open).unwrap();
        let owner = append(&mut d, shadow, "style");
        let button = append(&mut d, shadow, "button");
        s.set_sheet(owner, doc, "button {display:none}", "");
        assert!(s.hidden(&d, button));

        d.append(other_body, host);
        assert!(s.hidden(&d, button));
        s.drop_document(doc);
        d.drop_document(doc);
        assert!(s.hidden(&d, button));
    }

    #[test]
    fn specificity_and_important_cross_inline_and_rule_order() {
        let (mut d, mut s, _, _, body) = fixture(
            "#target {display:flex} .demo {display:grid} .strong {display:none!important} #target.strong {display:block}",
        );
        let el = append(&mut d, body, "div");
        d.set_attr(el, "id", "target");
        d.set_attr(el, "class", "demo");
        assert_eq!(s.computed(&d, el, "display"), "flex");
        d.set_attr(el, "class", "demo strong");
        d.set_attr(el, "style", "display:grid");
        assert!(s.hidden(&d, el));
        d.set_attr(el, "style", "display:grid!important");
        assert_eq!(s.computed(&d, el, "display"), "grid");
        assert!(!s.hidden(&d, el));
    }

    #[test]
    fn layer_order_reverses_for_important_and_respects_sublayers() {
        let (mut d, mut s, _, _, body) = fixture(
            r#"
            @layer first, last;
            @layer last { #a {display:flex; position:fixed!important} }
            @layer first {
                @layer sub { #a {opacity:0.5; visibility:hidden!important} }
                #a {display:none; opacity:0.75; visibility:visible!important; position:absolute!important}
            }
            #a {position:relative!important}
        "#,
        );
        let el = append(&mut d, body, "article");
        d.set_attr(el, "id", "a");
        assert_eq!(s.computed(&d, el, "display"), "flex");
        assert_eq!(s.computed(&d, el, "opacity"), "0.75");
        assert_eq!(s.computed(&d, el, "position"), "absolute");
        assert!(s.hidden(&d, el));
    }

    #[test]
    fn mixed_nesting_preserves_cascade_order_and_group_conditions() {
        let (mut d, mut s, _, _, body) = fixture(
            r#"
            .parent, #specific {
                > .child {display:grid}
                & .child {display:none}
                @media screen and (min-width: 1000px) {
                    @supports (display: flex) { .child {display:flex} }
                }
                @media print { & .child {display:none!important} }
            }
            .parent .child {display:block}
            .parent {
                display:inline;
                @media (hover: hover) { display:flex }
                display:grid;
            }
        "#,
        );
        let parent = append(&mut d, body, "section");
        let child = append(&mut d, parent, "div");
        d.set_attr(parent, "class", "parent");
        d.set_attr(child, "class", "child");
        assert_eq!(s.computed(&d, child, "display"), "flex");
        assert_eq!(s.computed(&d, parent, "display"), "grid");
    }

    #[test]
    fn hidden_uses_ancestor_display_but_child_visibility_can_override() {
        let (mut d, mut s, _, _, body) =
            fixture(".closed {display:none} .concealed {visibility:hidden} .shown {visibility:visible}");
        let outer = append(&mut d, body, "section");
        let inner = append(&mut d, outer, "span");
        let leaf = d.new_text("Still readable");
        d.append(inner, leaf);
        d.set_attr(inner, "class", "shown");
        d.set_attr(outer, "class", "closed");
        assert!(s.hidden(&d, leaf));
        assert!(s.hidden(&d, inner));
        d.set_attr(outer, "class", "concealed");
        assert!(s.hidden(&d, outer));
        assert!(!s.hidden(&d, leaf));
        d.remove_attr(inner, "class");
        assert!(s.hidden(&d, leaf));
    }

    #[test]
    fn style_and_details_changes_refresh_cached_visibility() {
        let (mut d, mut s, _, _, body) = fixture(".off {display:none}");
        let details = append(&mut d, body, "details");
        let content = append(&mut d, details, "p");
        let summary = append(&mut d, details, "summary");
        let another = append(&mut d, details, "summary");
        assert!(s.hidden(&d, content));
        assert!(!s.hidden(&d, summary));
        assert!(s.hidden(&d, another));
        d.set_attr(details, "open", "");
        assert!(!s.hidden(&d, content));
        d.set_attr(details, "class", "off");
        assert!(s.hidden(&d, content));
        d.remove_attr(details, "class");
        assert!(!s.hidden(&d, content));
    }

    #[test]
    fn cssom_preserves_positions_for_rules_without_tracked_declarations() {
        let css = ".a {display:none} .a {color:red} .a {display:flex}";
        let (mut d, mut s, _, owner, body) = fixture(css);
        let el = append(&mut d, body, "main");
        d.set_attr(el, "class", "a");
        assert_eq!(s.rules(&d, owner), [".a {display:none}", ".a {color:red}", ".a {display:flex}"]);
        assert_eq!(s.insert_rule(owner, 2, ".a {display:grid}"), Ok(2));
        assert_eq!(s.computed(&d, el, "display"), "flex");
        assert_eq!(s.insert_rule(owner, 4, ".a {display:inline}"), Ok(4));
        assert_eq!(s.computed(&d, el, "display"), "inline");
        assert!(s.insert_rule(owner, 0, "a{} b{}").is_err());
        assert!(s.insert_rule(owner, 6, "a{}").is_err());
        s.delete_rule(owner, 4).unwrap();
        s.delete_rule(owner, 3).unwrap();
        assert_eq!(s.computed(&d, el, "display"), "grid");
        assert_eq!(s.rules(&d, owner), [".a {display:none}", ".a {color:red}", ".a {display:grid}"]);
        assert_eq!(s.rule_count(owner), 3);
        assert_eq!(s.rule_at(&d, owner, 1).as_deref(), Some(".a {color:red}"));
        assert_eq!(s.rule_at(&d, owner, 2).as_deref(), Some(".a {display:grid}"));
    }

    #[test]
    fn geometry_only_rule_keeps_its_cssom_position() {
        let (mut d, mut s, _, owner, body) = fixture("div {width:30px} .off {display:none}");
        let el = append(&mut d, body, "div");
        assert_eq!(s.rule_count(owner), 2);
        assert_eq!(s.rule_at(&d, owner, 0).as_deref(), Some("div {width:30px}"));
        assert_eq!(s.computed(&d, el, "width"), "auto");
        d.set_attr(el, "style", "width:10px");
        assert_eq!(s.computed(&d, el, "width"), "10px");
    }

    #[test]
    fn rediscovering_unchanged_inline_sheet_preserves_cssom_edits() {
        let (mut d, mut s, doc, owner, body) = fixture("div {display:flex}");
        let el = append(&mut d, body, "div");
        s.delete_rule(owner, 0).unwrap();
        s.insert_rule(owner, 0, "div {display:grid}").unwrap();
        s.ensure_sheet(owner, doc, "div {display:flex}", "");
        assert_eq!(s.rules(&d, owner), ["div {display:grid}"]);
        assert_eq!(s.computed(&d, el, "display"), "grid");

        d.set_text_content(owner, "div {display:none}");
        s.ensure_sheet(owner, doc, "div {display:none}", "");
        assert_eq!(s.rules(&d, owner), ["div {display:none}"]);
        assert!(s.hidden(&d, el));
    }

    #[test]
    fn sheet_order_and_scope_follow_the_tree() {
        let (mut d, mut s, doc, owner, body) = fixture(".same {display:none}");
        let light = append(&mut d, body, "div");
        d.set_attr(light, "class", "same");
        let host = append(&mut d, body, "div");
        let root = d.attach_shadow(host, ShadowMode::Open).unwrap();
        let shadow_style = append(&mut d, root, "style");
        let shadow_css = ".same {visibility:hidden} .inner {display:none}";
        s.set_sheet(shadow_style, doc, shadow_css, "");
        let shadow = append(&mut d, root, "div");
        d.set_attr(shadow, "class", "same");
        assert!(s.hidden(&d, light));
        assert_eq!(s.computed(&d, shadow, "display"), "block");
        assert!(s.hidden(&d, shadow));
        d.set_attr(light, "class", "inner");
        assert!(!s.hidden(&d, light));
        let later = append(&mut d, body, "style");
        s.set_sheet(later, doc, ".same {display:flex}", "");
        d.set_attr(light, "class", "same");
        assert_eq!(s.computed(&d, light, "display"), "flex");
        d.append(body, owner);
        assert!(s.hidden(&d, light));
    }

    #[test]
    fn media_queries_are_evaluated_against_the_fixed_screen() {
        assert!(media_matches(""));
        assert!(media_matches("screen and (min-width: 80rem) and (max-height: 800px)"));
        assert!(media_matches("(prefers-color-scheme: light) and (prefers-reduced-motion: no-preference)"));
        assert!(!media_matches("(prefers-color-scheme: dark)"));
        assert!(media_matches("not print and (min-width: 10px)"));
        assert!(!media_matches("not screen and (min-width: 10px)"));
        assert!(media_matches("not (width: 1910px)"));
        assert!(media_matches("print, (500px < width <= 1280px) and (resolution: 96dpi)"));
        assert!(media_matches("screen and, (pointer: fine)"));
        assert!(!media_matches("screen and (hover: none), print, (min-width: 1281px)"));
    }

    #[test]
    fn malformed_and_deep_rules_do_not_hide_later_valid_rules() {
        let deep = ":is(".repeat(2048) + ".deep" + &")".repeat(2048);
        let css = format!(
            ".first {{display:grid}} .bad,, .first {{display:none}} {deep} {{display:none}} \
            .last {{display:bogus; visibility:bad]); display:flex}}"
        );
        let (mut d, mut s, _, _, body) = fixture(&css);
        let first = append(&mut d, body, "div");
        d.set_attr(first, "class", "first deep");
        let last = append(&mut d, body, "div");
        d.set_attr(last, "class", "last");
        assert_eq!(s.computed(&d, first, "display"), "grid");
        assert_eq!(s.computed(&d, last, "display"), "flex");
        assert!(!s.hidden(&d, last));
    }

    #[test]
    fn variable_substitutions_share_one_ancestor_walk_budget() {
        let (mut d, mut s, _, _, body) = fixture("");
        d.set_attr(body, "style", "--tone: red");
        let mut leaf = body;
        for _ in 0..VAR_NODE_BUDGET / 2 {
            leaf = append(&mut d, leaf, "div");
        }
        d.set_attr(leaf, "style", "--one: var(--tone); --two: var(--tone) var(--tone, blue)");
        assert_eq!(s.computed(&d, leaf, "--one"), "red");
        assert_eq!(s.computed(&d, leaf, "--two"), "");

        for _ in 0..VAR_NODE_BUDGET / 2 {
            leaf = append(&mut d, leaf, "div");
        }
        assert_eq!(s.computed(&d, leaf, "--tone"), "");
        d.set_attr(leaf, "style", "--tone: green");
        assert_eq!(s.computed(&d, leaf, "--tone"), "green");
    }

    #[test]
    fn custom_property_scope_changes_when_crossing_an_assigned_slot() {
        let (mut d, mut s, doc, _, body) = fixture("body { --tone: blue }");
        let host = append(&mut d, body, "div");
        let child = append(&mut d, host, "button");
        let shadow = d.attach_shadow(host, ShadowMode::Open).unwrap();
        let owner = append(&mut d, shadow, "style");
        s.set_sheet(owner, doc, "slot { --tone: red }", "");
        let slot = append(&mut d, shadow, "slot");
        assert_eq!(s.computed(&d, child, "--tone"), "red");

        d.set_attr(slot, "name", "named");
        assert_eq!(s.computed(&d, child, "--tone"), "");
        d.set_attr(child, "slot", "named");
        assert_eq!(s.computed(&d, child, "--tone"), "red");
    }

    #[test]
    fn ignored_declarations_and_custom_blocks_keep_following_properties() {
        let (mut d, mut s, _, owner, body) = fixture(
            r#"
            .item {
                background: url("data:image/svg+xml;a=b"), var(--bg, radial-gradient(white, black));
                --block: { key: "a;b"; };
                d\69 splay: grid;
            }
            .item + .item { display: flex }
        "#,
        );
        let early = append(&mut d, body, "section");
        let late = append(&mut d, body, "section");
        d.set_attr(early, "class", "item");
        d.set_attr(late, "class", "item");
        assert_eq!(s.rule_count(owner), 2);
        assert_eq!(s.computed(&d, early, "display"), "grid");
        assert_eq!(s.computed(&d, early, "--block"), r#"{ key: "a;b"; }"#);
        assert_eq!(s.computed(&d, late, "display"), "flex");
        d.set_attr(late, "style", "view-transition-name: var(--unused); color: navy !important; color: teal;");
        assert_eq!(s.computed(&d, late, "color"), "navy");
    }

    #[test]
    fn custom_properties_follow_cascade_and_fallback() {
        let (mut d, mut s, _, _, body) = fixture(
            r#"
            .theme {--mode: flex; --MODE: grid; --loop:var(--self); --self:var(--loop, none)}
            .child {display:var(--mode); visibility:var(--missing, visible)}
        "#,
        );
        let parent = append(&mut d, body, "div");
        d.set_attr(parent, "class", "theme");
        let child = append(&mut d, parent, "div");
        d.set_attr(child, "class", "child");
        assert_eq!(s.computed(&d, child, "display"), "flex");
        assert_eq!(s.computed(&d, child, "--MODE"), "grid");
        d.set_attr(
            child,
            "style",
            "display: var(--loop, grid); color:blue; width:10px; animation-name:wait; transition-duration:5s",
        );
        assert_eq!(s.computed(&d, child, "display"), "grid");
        assert_eq!(s.computed(&d, child, "color"), "blue");
        assert_eq!(s.computed(&d, child, "width"), "10px");
        assert_eq!(s.computed(&d, child, "animation-name"), "none");
        assert_eq!(s.computed(&d, child, "transition-duration"), "0s");
    }

    #[test]
    fn escaped_and_attribute_selectors_match_after_dom_changes() {
        let (mut d, mut s, _, _, body) = fixture(r".\6f ff {display:none} aside[data-mode=off] {visibility:hidden}");
        let leaf = append(&mut d, body, "aside");
        assert!(!s.hidden(&d, leaf));
        d.set_attr(leaf, "class", "off");
        assert_eq!(s.computed(&d, leaf, "display"), "none");
        d.remove_attr(leaf, "class");
        d.set_attr(leaf, "data-mode", "off");
        assert_eq!(s.computed(&d, leaf, "visibility"), "hidden");
    }

    #[test]
    fn selector_lists_preserve_specificity_and_source_order_across_buckets() {
        let (mut d, mut s, _, owner, body) = fixture(
            "[data-state], .toolbar > button, #submit {display:none} \
             .toolbar > button {display:flex}",
        );
        d.set_attr(body, "class", "toolbar");
        let button = append(&mut d, body, "button");
        d.set_attr(button, "data-state", "idle");
        assert_eq!(s.computed(&d, button, "display"), "flex");
        d.set_attr(button, "id", "submit");
        assert!(s.hidden(&d, button));

        s.delete_rule(owner, 0).unwrap();
        assert!(!s.hidden(&d, button));
        s.insert_rule(owner, 1, "[data-state], #submit {display:none}").unwrap();
        assert!(s.hidden(&d, button));
    }

    #[test]
    fn boxes_and_non_rendered_svg_follow_visibility() {
        let (mut d, mut s, _, _, body) = fixture(".group {display:contents}");
        let container = append(&mut d, body, "div");
        d.set_attr(container, "class", "group");
        let child = append(&mut d, container, "button");
        assert!(s.hidden(&d, container));
        assert!(!s.hidden_content(&d, container));
        assert!(!s.hidden(&d, child));
        d.set_attr(container, "style", "visibility:hidden");
        assert!(s.hidden_content(&d, container));
        assert!(s.hidden_content(&d, child));

        let source = append(&mut d, body, "source");
        assert!(!s.hidden(&d, source));
        let title = d.new_element(html5ever::QualName::new(None, ns!(svg), "title".into()));
        d.append(body, title);
        assert!(s.hidden(&d, title));
        assert_eq!(s.computed(&d, title, "display"), "inline");
    }

    #[test]
    fn popover_box_appears_when_the_native_state_opens() {
        let (mut d, mut s, _, _, body) = fixture("");
        let popover = append(&mut d, body, "div");
        d.set_attr(popover, "popover", "auto");
        let child = append(&mut d, popover, "button");
        assert!(s.hidden(&d, child));
        d.set_popover_open(popover, true);
        assert!(!s.hidden(&d, child));
    }

    #[test]
    fn clipped_label_is_available_and_inert_attributes_affect_descendants() {
        let (mut d, mut s, _, _, body) =
            fixture(".sr {clip:rect(0 0 0 0); width:1px; height:1px; position:absolute; overflow:hidden}");
        let parent = append(&mut d, body, "button");
        let label = append(&mut d, parent, "span");
        d.set_attr(label, "class", "sr");
        assert!(!s.hidden(&d, label));
        d.set_attr(parent, "style", "pointer-events:none");
        assert!(s.inert(&d, label));
        d.set_attr(label, "style", "pointer-events:auto");
        assert!(!s.inert(&d, label));
        d.set_attr(parent, "inert", "");
        assert!(s.inert(&d, label));
    }
}
