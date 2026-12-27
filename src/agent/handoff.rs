//! Lets a browser with a screen continue from here.
//!
//! The actions made since the document loaded are kept as a plan for `browser_run` of a11y-autopilot, which repeats
//! them in a new Chrome tab. Repeating is only safe while the server has not seen them, and only useful while every
//! step names the same element there, so a step that cannot be repeated ends the plan instead of being guessed.

use serde_json::{Value as Json, json};

use crate::{dom::NodeId, page::Page};

use super::{
    View,
    target::{self, Names},
};

const MAX_STEPS: usize = 200;
const TARGET_TIMEOUT_MS: u64 = 10_000;
/// `Names` cuts longer names, and a cut name does not match the whole one in Chrome.
const NAME_LIMIT: usize = 160;

#[derive(Default)]
pub(super) struct Trail {
    navigation: Option<u64>,
    items: Vec<Json>,
    cut: Option<String>,
    left_out: usize,
    evals: usize,
    scrolls: usize,
    /// Whether the page opened a dialog during the last command.
    pub(super) asked: bool,
}

/// One action, read from the page before it runs: afterwards the element may be gone.
pub(super) struct Draft {
    label: String,
    navigation: u64,
    step: Result<Step, String>,
}

enum Step {
    Scroll,
    Act { target: Option<Json>, op: Option<Json>, expect: Option<&'static str>, typed: Option<NodeId> },
}

impl Trail {
    fn begin(&mut self, p: &Page) {
        if self.navigation != Some(p.nav_count()) {
            *self = Self { navigation: Some(p.nav_count()), ..Self::default() };
            p.forget_sent();
        }
    }

    pub(super) fn eval(&mut self, p: &Page) {
        self.begin(p);
        self.evals += 1;
    }

    pub(super) fn stop(&mut self, p: &Page, label: &str, reason: &str) {
        self.begin(p);
        if self.cut.is_none() {
            self.cut = Some(format!("`{label}`: {reason}"));
        } else {
            self.left_out += 1;
        }
    }

    /// `target` is the element the action was aimed at, `None` for a key sent to whatever has focus.
    pub(super) fn draft(
        &mut self,
        p: &Page,
        command: &str,
        id: NodeId,
        target: Option<&str>,
        values: &[String],
    ) -> Draft {
        self.begin(p);
        let label = target.map_or_else(|| command.into(), |t| format!("{command} {}", target::clean(t, 80)));
        let step = if self.cut.is_some() {
            Err(String::new())
        } else if self.items.len() == MAX_STEPS {
            Err(format!("a plan holds {MAX_STEPS} actions"))
        } else {
            step(p, command, id, target.is_some(), values)
        };
        Draft { label, navigation: p.nav_count(), step }
    }

    pub(super) fn failed(&mut self, p: &Page, draft: &Draft) {
        if p.nav_count() == draft.navigation {
            self.stop(p, &draft.label, "it failed partway");
        }
    }

    pub(super) fn done(&mut self, p: &Page, command: &str, draft: Draft) {
        if p.nav_count() != draft.navigation {
            return;
        }
        let step = if self.asked { Err("the page opened a dialog".into()) } else { draft.step };
        match step {
            Err(reason) => self.stop(p, &draft.label, &reason),
            Ok(Step::Scroll) => self.scrolls += 1,
            Ok(Step::Act { target, op, expect, typed }) => {
                let mut steps = Vec::with_capacity(2);
                if let Some(target) = &target {
                    steps.push(json!({
                        "op": "wait",
                        "until": { "target": target, "state": "exists" },
                        "timeoutMs": TARGET_TIMEOUT_MS,
                    }));
                }
                steps.extend(op);
                let mut item = json!({ "id": format!("{} {command}", self.items.len() + 1), "steps": steps });
                if let Some(target) = target {
                    let d = p.dom();
                    let value = typed.filter(|&id| d.exists(id)).map(|id| d.value(id));
                    if let Some(state) = expect {
                        item["expect"] = json!({ "target": target, "state": state });
                    } else if let Some(value) = value.filter(|v| !v.is_empty() && !v.contains('\n')) {
                        item["expect"] = json!({ "target": target, "equals": literal(&value) });
                    }
                }
                self.items.push(item);
            }
        }
    }
}

/// The plan as one line of JSON, then one line for each thing the plan leaves out.
pub(super) fn handoff(p: &Page, v: &View) -> Result<String, String> {
    let current = p.url();
    if !current.starts_with("http://") && !current.starts_with("https://") {
        return Err("handoff needs an open http or https page".into());
    }
    let (loaded, repeatable) = p.loaded();
    let trail = Some(&v.trail).filter(|trail| trail.navigation == Some(p.nav_count()));
    let acted = trail.is_some_and(|trail| !trail.items.is_empty() || trail.cut.is_some() || trail.evals != 0);
    let (sent, elsewhere) = p.sent();
    let mut notes = Vec::new();
    let mut items: &[Json] = trail.map_or(&[], |trail| &trail.items);
    if !repeatable {
        items = &[];
        notes.push("Only the URL is handed over: this page is the answer to a submitted form.".into());
    } else if let Some(sent) = sent.filter(|_| acted) {
        items = &[];
        notes.push(format!(
            "Only the URL is handed over: the page has sent {}, and repeating the actions could send it twice.",
            target::clean(&sent, 200)
        ));
    } else if let Some(trail) = trail {
        if let Some(cut) = &trail.cut {
            let later = match trail.left_out {
                0 => String::new(),
                1 => " The action after it is left out too.".into(),
                n => format!(" The {n} actions after it are left out too."),
            };
            notes.push(format!("The plan stops before {cut}.{later}"));
        }
        if let Some(elsewhere) = elsewhere.filter(|_| !items.is_empty()) {
            notes.push(format!(
                "Repeating the actions may repeat {}, which went to another site.",
                target::clean(&elsewhere, 200)
            ));
        }
        if trail.evals != 0 {
            notes.push("Changes made with eval are not in the plan.".into());
        }
        if trail.scrolls != 0 {
            notes.push("Scrolling is not in the plan.".into());
        }
    }
    // Without steps to repeat, the address the page moved itself to is closer to what it shows now.
    let url = if items.is_empty() { &current } else { &loaded };
    let mut out = json!({ "url": url, "stopOnMismatch": true, "items": items }).to_string();
    for note in notes {
        out.push('\n');
        out.push_str(&note);
    }
    Ok(out)
}

fn step(p: &Page, command: &str, id: NodeId, targeted: bool, values: &[String]) -> Result<Step, String> {
    let d = p.dom();
    if d.root(id) != p.doc() {
        return Err("it is inside an iframe or a shadow root".into());
    }
    if matches!(command, "hover" | "focus" | "dblclick" | "submit") {
        return Err(format!("{command} has no counterpart in browser_run"));
    }
    if command == "scroll" {
        return Ok(Step::Scroll);
    }
    let secret = target::password(&d, id);
    if secret && matches!(command, "fill" | "type") {
        return Err("a password is never handed over".into());
    }
    let mut expect = None;
    let mut typed = None;
    let op = match command {
        "click" => Some(json!({ "op": "click" })),
        "check" | "uncheck" => {
            let on = command == "check";
            expect = Some(if on { "checked" } else { "unchecked" });
            (d.checked(id) != on).then(|| json!({ "op": "click" }))
        }
        "fill" => Some(json!({ "op": "fill", "value": literal(&values[0]) })),
        "type" => {
            if values[0].contains('\n') && d.tag(id) != "textarea" {
                return Err("its text presses Enter".into());
            }
            typed = Some(id);
            Some(json!({ "op": "type", "text": literal(&values[0]) }))
        }
        "select" => match values {
            [value] => Some(json!({ "op": "select", "value": literal(value) })),
            _ => return Err("browser_run selects one option at a time".into()),
        },
        "press" => {
            let (key, prints) = key(&values[0]).ok_or("browser_run does not know this key")?;
            if secret && prints {
                return Err("a password is never handed over".into());
            }
            Some(json!({ "op": "key", "key": literal(&key) }))
        }
        "upload" => {
            let files = target::uploaded_files(&d, id);
            let paths: Option<Vec<_>> = files.iter().map(|file| file.path.to_str().map(literal)).collect();
            Some(json!({ "op": "setFiles", "files": paths.ok_or("a file name is not UTF-8")? }))
        }
        _ => return Err("it has no counterpart in browser_run".into()),
    };
    let target = targeted.then(|| target_json(p, id)).transpose()?;
    let op = op.map(|mut op| {
        if let Some(target) = &target {
            op["target"] = target.clone();
        }
        op
    });
    Ok(Step::Act { target, op, expect, typed })
}

/// Names the element so that another load of the page finds it or nothing. A position would find something else.
fn target_json(p: &Page, id: NodeId) -> Result<Json, String> {
    let doc = p.doc();
    let (dom, style, _) = p.shared();
    let d = dom.borrow();
    let unique = |attr: &str| {
        let value = d.attr(id, attr).filter(|value| !value.is_empty())?;
        (d.descendants(doc).filter(|&node| d.attr(node, attr) == Some(value)).take(2).count() == 1).then_some(value)
    };
    // Libraries number generated ids by render order (`:r3:`, `ember42`), which changes between loads.
    let by_id = unique("id").filter(|value| !value.contains([':', '«']) && !value.starts_with("_r_"));
    let numbered = |value: &&str| value.bytes().any(|b| b.is_ascii_digit());
    if let Some(value) = by_id.filter(|value| !numbered(value)) {
        return Ok(selector("id", value));
    }
    if let Some(value) = unique("name") {
        return Ok(selector("name", value));
    }
    let role = target::role(&d, id);
    if same_role_in_chrome(&d, id, role) {
        let mut style = style.borrow_mut();
        let mut names = Names::new(&d);
        let name = names.name(&mut style, id, false);
        if !name.is_empty() && name.chars().count() < NAME_LIMIT {
            let alone = !d.descendants(doc).any(|node| {
                node != id
                    && target::role(&d, node) == role
                    && target::visible(&d, &mut style, node)
                    && names.name(&mut style, node, false) == name
            });
            if alone {
                return Ok(json!({ "role": role, "name": literal(&name) }));
            }
        }
    }
    by_id.map(|value| selector("id", value)).ok_or_else(|| "no id, name or label singles it out".into())
}

fn same_role_in_chrome(d: &crate::dom::Dom, id: NodeId, role: &str) -> bool {
    target::semantic_action(role)
        && d.tag(id) != "summary"
        && !(d.tag(id) == "input"
            && ["file", "color", "date", "time", "datetime-local", "month", "week", "password"]
                .iter()
                .any(|kind| target::input_type(d, id).eq_ignore_ascii_case(kind)))
}

fn selector(attr: &str, value: &str) -> Json {
    use std::fmt::Write as _;
    let plain = value.starts_with(|c: char| c.is_ascii_alphabetic())
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    if plain && attr == "id" {
        return json!({ "selector": format!("#{value}") });
    }
    let mut css = format!("[{attr}=\"");
    for c in value.chars() {
        if c.is_control() {
            let _ = write!(css, "\\{:x} ", u32::from(c));
        } else {
            if matches!(c, '"' | '\\') {
                css.push('\\');
            }
            css.push(c);
        }
    }
    css.push_str("\"]");
    json!({ "selector": literal(&css) })
}

/// browser_run fills in `${name}`; a doubled dollar keeps the text as it is.
fn literal(text: &str) -> String {
    text.replace("${", "$${")
}

/// The key in the spelling of browser_run, and whether it types a character.
fn key(spec: &str) -> Option<(String, bool)> {
    let mut rest = spec;
    let mut shortcut = false;
    while let Some((modifier, tail)) = rest.split_once('+').filter(|(modifier, _)| !modifier.is_empty()) {
        match modifier.to_ascii_lowercase().as_str() {
            "shift" => (),
            "control" | "ctrl" | "alt" | "meta" => shortcut = true,
            _ => return None,
        }
        rest = tail;
    }
    let name = match rest.to_ascii_lowercase().as_str() {
        "return" => "Enter",
        "spacebar" | "space" | " " => "Space",
        "enter" | "tab" | "escape" | "esc" | "backspace" | "delete" | "del" | "left" | "right" | "up" | "down"
        | "arrowleft" | "arrowright" | "arrowup" | "arrowdown" | "home" | "end" | "pageup" | "pagedown" => rest,
        _ if rest.chars().count() == 1 => rest,
        _ => return None,
    };
    let prints = !shortcut && (name == "Space" || name.chars().count() == 1);
    Some((format!("{}{name}", &spec[..spec.len() - rest.len()]), prints))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_keys_the_way_browser_run_reads_them() {
        assert_eq!(key("Return"), Some(("Enter".into(), false)));
        assert_eq!(key("Control+a"), Some(("Control+a".into(), false)));
        assert_eq!(key("Shift+A"), Some(("Shift+A".into(), true)));
        assert_eq!(key("+"), Some(("+".into(), true)));
        assert_eq!(key("Control++"), Some(("Control++".into(), false)));
        assert_eq!(key("F13x"), None);
        assert_eq!(key("Hyper+a"), None);
    }

    #[test]
    fn quotes_selectors_and_dollars() {
        assert_eq!(selector("id", "next-step"), json!({ "selector": "#next-step" }));
        assert_eq!(selector("id", "a\"b\\c\n"), json!({ "selector": "[id=\"a\\\"b\\\\c\\a \"]" }));
        assert_eq!(selector("name", "${x}"), json!({ "selector": "[name=\"$${x}\"]" }));
    }
}
