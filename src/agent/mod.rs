mod act;
mod handoff;
pub mod plan;
mod read;
mod snap;
mod target;

use std::{
    collections::{BTreeMap, HashMap},
    hash::RandomState,
};

use serde::{Deserialize, Serialize};

use crate::dom::NodeId;

pub use act::command_budget;
pub use act::exec;
pub use read::{ReadOpts, read};
pub use snap::{changes, snapshot};
pub use target::{clean, find_target};

#[derive(Default)]
pub struct Refs {
    numbers: HashMap<NodeId, u64>,
    nodes: HashMap<u64, NodeId>,
    next: u64,
}

impl Refs {
    fn number(&mut self, id: NodeId) -> u64 {
        *self.numbers.entry(id).or_insert_with(|| {
            self.next += 1;
            self.nodes.insert(self.next, id);
            self.next
        })
    }

    fn get(&self, target: &str) -> Option<NodeId> {
        self.nodes.get(&target.strip_prefix('e')?.parse().ok()?).copied()
    }

    fn retain(&mut self, mut live: impl FnMut(NodeId) -> bool) {
        self.numbers.retain(|&id, number| {
            if live(id) {
                true
            } else {
                self.nodes.remove(number);
                false
            }
        });
    }
}

#[derive(Default)]
pub struct View {
    refs: Refs,
    last: Option<snap::Baseline>,
    private_hash: RandomState,
    trail: handoff::Trail,
}

impl View {
    pub fn new() -> View {
        Self::default()
    }
}

pub struct Opts {
    pub max: usize,
    pub all: bool,
    pub urls: bool,
    pub from: usize,
    pub within: Option<NodeId>,
}

impl Default for Opts {
    fn default() -> Self {
        Self { max: 6_000, all: false, urls: false, from: 0, within: None }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Step {
    pub cmd: String,
    pub args: Vec<String>,
    pub flags: BTreeMap<String, String>,
}

fn flag(step: &Step, name: &str) -> bool {
    step.flags.contains_key(name)
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use crate::dom::{
        Dom, NodeId,
        parse::{DocParser, Step},
        style::Style,
    };

    use super::Refs;

    pub(super) fn parsed(html: &str) -> (Dom, Style, NodeId) {
        let mut dom = Dom::new();
        let doc = dom.new_document("https://example.test/");
        let shared = Rc::new(RefCell::new(dom));
        let mut parser = DocParser::new(shared.clone(), doc, false);
        parser.feed(html);
        parser.end();
        while !matches!(parser.step(), Step::Done) {}
        drop(parser);
        let dom = shared.take();
        (dom, Style::new(), doc)
    }

    #[test]
    fn expired_refs_do_not_change_or_reuse_numbers() {
        let (dom, _, doc) = parsed("<p>One</p><p>Two</p><p>Three</p>");
        let mut refs = Refs::default();
        let mut paragraphs = dom.descendants(doc).filter(|&id| dom.tag(id) == "p");
        let a = paragraphs.next().unwrap();
        let b = paragraphs.next().unwrap();
        let c = paragraphs.next().unwrap();
        assert_eq!((refs.number(a), refs.number(b)), (1, 2));
        refs.retain(|id| id != a);
        assert_eq!(refs.get("e1"), None);
        assert_eq!((refs.number(b), refs.number(c)), (2, 3));
    }
}
