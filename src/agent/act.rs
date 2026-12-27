use std::{
    fs::{Metadata, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};

use serde_json::json;

use crate::{
    dom::{NodeId, UploadedFile, serialize},
    page::{ActError, Nav, Page, Settle, Settled},
};

use super::{Opts, ReadOpts, Step, View, changes, find_target, flag, handoff, plan, read, snapshot, target};

const NAV_TIMEOUT: Duration = Duration::from_secs(15);
const ACT_TIMEOUT: Duration = Duration::from_secs(5);
const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

pub fn exec(p: &mut Page, v: &mut View, step: &Step) -> Result<String, String> {
    if flag(step, "dismiss") && step.cmd != "click" {
        return Err("--dismiss is only supported by click".into());
    }
    let args = &step.args;
    match step.cmd.as_str() {
        "open" => {
            let url = one(step, "open <url>")?;
            let popup = popup_id(step)?;
            let timeout = timeout(step, NAV_TIMEOUT)?;
            let waiter = action_wait(step)?;
            p.with_command_timeout(budget(step, timeout, waiter.is_some()), |p| {
                let transition = Transition::new(p);
                let nav = Nav {
                    url: url.into(),
                    method: "GET".into(),
                    body: None,
                    content_type: None,
                    replace: false,
                    initiator: None,
                };
                let navigated = match popup {
                    Some(id) => p.navigate_popup_id(nav, id),
                    None if flag(step, "n") => p.navigate_popup(nav),
                    None => p.navigate(nav),
                };
                navigated.map_err(|err| target::clean(&err, 300))?;
                let settled = p.settle(Settle { timeout });
                transition.stop_trail(p, v, "open");
                transition.finish(p, v, step, settled, waiter, true)
            })
        }
        "snap" => {
            none(step, "snap [--all --urls --max N --from N --in target]")?;
            let opts = Opts {
                max: count(step, "max", 6_000)?,
                all: flag(step, "all"),
                urls: flag(step, "urls"),
                from: count(step, "from", 0)?,
                within: within(p, v, step)?,
            };
            Ok(snapshot(p, v, &opts))
        }
        "read" => {
            none(step, "read [--max N --from N --find text --in target --links]")?;
            let opts = ReadOpts {
                max: count(step, "max", 8_000)?,
                from: count(step, "from", 0)?,
                find: step.flags.get("find").cloned(),
                within: within(p, v, step)?,
                links: flag(step, "links"),
            };
            Ok(read(p, v, &opts))
        }
        "find" => Ok(target::find(p, v, one(step, "find <text>")?)),
        "click" | "dblclick" | "hover" | "focus" | "check" | "uncheck" | "submit" | "fill" | "type" | "select"
        | "upload" | "press" | "scroll" => {
            let timeout = timeout(step, ACT_TIMEOUT)?;
            let waiter = action_wait(step)?;
            p.with_command_timeout(budget(step, timeout, waiter.is_some()), |p| {
                if flag(step, "dismiss") {
                    p.with_dismissed_dialogs(|p| action(p, v, step, timeout, waiter))
                } else {
                    action(p, v, step, timeout, waiter)
                }
            })
        }
        "wait" | "expect" => {
            let mut condition = Condition::parse(one(
                step,
                if step.cmd == "wait" { "wait <condition>" } else { "expect <condition>" },
            )?)?;
            if step.cmd == "expect" {
                if matches!(condition.kind, ConditionKind::Idle | ConditionKind::Delay(_)) {
                    return Err("expect needs text, url:, css:, or gone:; use wait for time or idle".into());
                }
                if condition.matches(p, v)? { Ok("ok".into()) } else { Err(condition.failure(p, "Expected")) }
            } else {
                let timeout = timeout(step, WAIT_TIMEOUT)?;
                p.with_command_timeout(timeout, |p| condition.wait(p, v, timeout))?;
                Ok("ok".into())
            }
        }
        "get" => {
            let usage = "get <target> [text|value|html|attribute]";
            if !(1..=2).contains(&args.len()) {
                return Err(usage_error(usage));
            }
            let id = find_target(p, v, &args[0])?;
            let d = p.dom();
            let value = match args.get(1).map(String::as_str).unwrap_or("text") {
                "text" => d.text_content(id),
                "value" if target::password(&d, id) => {
                    if target::password_value_present(&d, id) {
                        "•••".into()
                    } else {
                        String::new()
                    }
                }
                "value" => d.value(id),
                "html" => serialize::redacted_inner_html(&d, id),
                name => d.attr(id, name).unwrap_or_default().into(),
            };
            Ok(target::literal_output(value, false))
        }
        "url" => {
            none(step, "url")?;
            Ok(target::format_url(&p.url_view()).into_owned())
        }
        "title" => {
            none(step, "title")?;
            Ok(target::clean(&p.title(), 1_000))
        }
        "eval" => {
            let src = one(step, "eval <js>")?;
            let timeout = timeout(step, ACT_TIMEOUT)?;
            v.trail.eval(p);
            p.with_command_timeout(timeout, |p| p.eval(src, timeout))
                .map(|text| target::literal_output(text, true))
                .map_err(|err| target::clean(&err, 300))
        }
        "back" | "forward" | "reload" => {
            let usage = match step.cmd.as_str() {
                "back" => "back",
                "forward" => "forward",
                _ => "reload",
            };
            none(step, usage)?;
            let timeout = timeout(step, NAV_TIMEOUT)?;
            let waiter = action_wait(step)?;
            p.with_command_timeout(budget(step, timeout, waiter.is_some()), |p| {
                let transition = Transition::new(p);
                match step.cmd.as_str() {
                    "back" => p.history(-1),
                    "forward" => p.history(1),
                    _ => p.reload(),
                }
                .map_err(|err| target::clean(&err, 300))?;
                let settled = p.settle(Settle { timeout });
                transition.stop_trail(p, v, &step.cmd);
                transition.finish(p, v, step, settled, waiter, false)
            })
        }
        "handoff" => {
            none(step, "handoff")?;
            handoff::handoff(p, v)
        }
        "log" => {
            none(step, "log")?;
            let mut out = String::new();
            for (level, text) in p.take_log() {
                push_line(&mut out, &format!("{}: {}", target::clean(&level, 30), target::clean(&text, 800)));
            }
            if out.is_empty() {
                out.push_str("No logs");
            }
            Ok(out)
        }
        "requests" => {
            if args.len() > 1 {
                return Err(usage_error("requests [text]"));
            }
            let filter = args.first().map(|s| s.to_lowercase());
            let mut out = String::new();
            for req in p.requests() {
                if let Some(pattern) = &filter
                    && !req.url.to_lowercase().contains(pattern)
                    && !req.method.to_lowercase().contains(pattern)
                    && !req.status.to_string().contains(pattern)
                {
                    continue;
                }
                push_line(
                    &mut out,
                    &format!(
                        "{} {} {} {}ms {}B",
                        target::clean(&req.method, 20),
                        req.status,
                        target::short_url(&req.url, 400),
                        req.ms,
                        req.bytes
                    ),
                );
            }
            if out.is_empty() {
                out.push_str("No matching requests");
            }
            Ok(out)
        }
        "run" => {
            let encoded = one(step, "run <prepared steps>")?;
            let mut steps: Vec<Step> = serde_json::from_str(encoded)
                .map_err(|_| "Invalid prepared run; pass a plan to mote run".to_owned())?;
            if let Some(cwd) = step.flags.get("cwd") {
                for step in steps.iter_mut().filter(|step| step.cmd == "upload") {
                    step.flags.insert("cwd".into(), cwd.clone());
                }
            }
            plan::run(p, v, &steps)
        }
        _ => Err(format!("Unknown tab command: {}; see mote help", target::clean(&step.cmd, 80))),
    }
}

fn action(
    p: &mut Page,
    v: &mut View,
    step: &Step,
    timeout: Duration,
    waiter: Option<Condition<'_>>,
) -> Result<String, String> {
    let command = step.cmd.as_str();
    let args = &step.args;
    let usage = match command {
        "fill" => "fill <target> <text> | fill <target> --stdin | fill <target> --from-file <path>".into(),
        "type" => "type <target> <text>".into(),
        "select" => "select <target> <value...>".into(),
        "upload" => "upload <target> <file...>".into(),
        "press" => "press <key> [target]".into(),
        "scroll" => "scroll [target]".into(),
        _ => format!("{command} <target>"),
    };
    let valid = match command {
        "fill" | "type" => args.len() == 2,
        "select" | "upload" => args.len() >= 2,
        "press" => (1..=2).contains(&args.len()),
        "scroll" => args.len() <= 1,
        _ => args.len() == 1,
    };
    if !valid {
        return Err(usage_error(&usage));
    }
    let name = match command {
        "press" => args.get(1),
        _ => args.first(),
    };
    let specified = name.map(|name| find_target(p, v, name)).transpose()?;
    let modals = p.modal_dialogs();
    let id = if let Some(id) = specified {
        id
    } else {
        let doc = p.doc();
        let (dom, style, _) = p.shared();
        let d = dom.borrow();
        let root = target::root(&d, doc, &modals);
        if command == "press" {
            press_origin(d.focus.and_then(|id| d.document_of(id)), doc, |doc| p.frame_origin(doc))?;
            d.focus.filter(|&id| target::available(p, &d, &mut style.borrow_mut(), &modals, id)).unwrap_or(root)
        } else {
            root
        }
    };
    let secret = {
        let (dom, style, _) = p.shared();
        let d = dom.borrow();
        if specified.is_some() && !target::available(p, &d, &mut style.borrow_mut(), &modals, id) {
            return Err("Target is hidden, inert, or behind a dialog; run mote snap".into());
        }
        if command != "scroll" && target::disabled(&d, id) {
            return Err("Target is disabled; wait for it to become enabled or choose another target".into());
        }
        if command == "upload" && !(d.tag(id) == "input" && target::input_type(&d, id).eq_ignore_ascii_case("file")) {
            return Err("Upload needs an input of type file; use mote snap to find it".into());
        }
        if matches!(command, "fill" | "type") && target::password(&d, id) { Some(args[1].as_str()) } else { None }
    };
    let within = super::snap::action_scope(p, v, id);
    if within.is_some() && !flag(step, "q") && !super::snap::has_baseline(p, v, within) {
        snapshot(p, v, &Opts { within, ..Opts::default() });
    }
    let (kind, arg) = match command {
        "click" => ("click", json!({"count": 1, "button": 0})),
        "dblclick" => ("click", json!({"count": 2, "button": 0})),
        "check" => ("check", json!({"on": true})),
        "uncheck" => ("check", json!({"on": false})),
        "fill" | "type" => (command, json!({"text": args[1]})),
        "select" => ("select", json!({"values": &args[1..]})),
        "press" => ("press", json!({"key": args[0]})),
        "scroll" => ("scroll", json!({"targeted": specified.is_some()})),
        "upload" => {
            let cwd = step.flags.get("cwd").map(Path::new);
            let paths = upload_paths(cwd, &args[1..])?;
            p.dom_mut().form_mut(id).files = paths;
            ("files", json!({}))
        }
        _ => (command, json!({})),
    };
    let values = if command == "press" { &args[..1] } else { args.get(1..).unwrap_or_default() };
    let draft = v.trail.draft(p, command, id, name.map(String::as_str), values);
    let mut transition = Transition::new(p);
    transition.within = within;
    p.act(kind, id, arg).map_err(|ActError { why, acted }| {
        if acted {
            v.trail.failed(p, &draft);
        }
        if secret.is_some() {
            format!("Could not {command} password =•••; check the field in mote snap")
        } else {
            format!("Could not {command}: {}", target::clean(&why, 220))
        }
    })?;
    let settled = p.settle(Settle { timeout });
    let result = transition.finish(p, v, step, settled, waiter, false);
    v.trail.done(p, command, draft);
    if let Some(secret) = secret.filter(|s| !s.is_empty()) {
        result
            .map(|out| if out == "ok" || out == "no change" { out } else { redact(out, secret) })
            .map_err(|err| redact(err, secret))
    } else {
        result
    }
}

fn press_origin(
    focus_doc: Option<NodeId>,
    top: NodeId,
    origin: impl FnOnce(NodeId) -> Option<(bool, String)>,
) -> Result<(), String> {
    let Some(doc) = focus_doc.filter(|&doc| doc != top) else { return Ok(()) };
    match origin(doc) {
        Some((true, _)) => Ok(()),
        Some((false, origin)) => Err(format!(
            "Focus is in a cross-origin iframe ({}); use mote press <key> <target>",
            target::format_url(&origin)
        )),
        None => Err("Cannot check the focused iframe's origin; use mote press <key> <target>".into()),
    }
}

fn redact(out: String, secret: &str) -> String {
    const MASK: &str = "•••";
    if secret.is_empty() {
        return out;
    }
    let bytes = out.as_bytes();
    let mut out = if bytes.contains(&b'%') || secret.contains(' ') && bytes.contains(&b'+') {
        let mut decoded = Vec::with_capacity(bytes.len());
        let mut offsets = Vec::with_capacity(bytes.len() + 1);
        let mut at = 0;
        while at < bytes.len() {
            offsets.push(at);
            let (byte, width) = match bytes.get(at..) {
                Some([b'%', a, b, ..]) => match ((*a as char).to_digit(16), (*b as char).to_digit(16)) {
                    (Some(a), Some(b)) => ((a * 16 + b) as u8, 3),
                    _ => (b'%', 1),
                },
                Some([b'+', ..]) => (b' ', 1),
                _ => (bytes[at], 1),
            };
            decoded.push(byte);
            at += width;
        }
        offsets.push(bytes.len());
        let mut result = String::new();
        let mut from = 0;
        let mut next = 0;
        for (start, window) in decoded.windows(secret.len()).enumerate() {
            if start >= next && window == secret.as_bytes() {
                next = start + secret.len();
                result.push_str(&out[from..offsets[start]]);
                result.push_str(MASK);
                from = offsets[next];
            }
        }
        if from == 0 {
            out
        } else {
            result.push_str(&out[from..]);
            result
        }
    } else {
        out
    };
    if out.contains(secret) {
        out = out.replace(secret, MASK);
    }
    let plain = target::clean(secret, usize::MAX);
    if !plain.is_empty() && plain != secret && out.contains(&plain) {
        out = out.replace(&plain, MASK);
    }
    out
}

struct Transition {
    previous_url: String,
    previous_nav: u64,
    within: Option<NodeId>,
}

impl Transition {
    fn new(p: &Page) -> Self {
        Self { previous_url: p.url(), previous_nav: p.nav_count(), within: None }
    }

    /// A move that keeps the document leaves a state that opening its address does not restore.
    fn stop_trail(&self, p: &Page, v: &mut View, command: &str) {
        if p.nav_count() == self.previous_nav {
            v.trail.stop(p, command, "it moves within the page");
        }
    }

    fn finish(
        self,
        p: &mut Page,
        v: &mut View,
        step: &Step,
        settled: Settled,
        waiter: Option<Condition<'_>>,
        open: bool,
    ) -> Result<String, String> {
        let waiter_result =
            if let Some(mut condition) = waiter { condition.wait(p, v, timeout(step, WAIT_TIMEOUT)?) } else { Ok(()) };
        let url = p.url();
        let navigated = open || settled.navigated || p.nav_count() != self.previous_nav;
        let moved = navigated || url != self.previous_url;
        let mut report = String::new();
        let dialogs = p.take_dialogs();
        let popups = p.take_popups();
        let (dropped_dialogs, dropped_popups) = p.take_notice_overflow();
        v.trail.asked = !dialogs.is_empty() || dropped_dialogs != 0;
        report_notices(&mut report, "dialog", dialogs, dropped_dialogs, |dialog| target::clean(&dialog, 300));
        report_notices(&mut report, "popup", popups, dropped_popups, |popup| popup_line(popup.id, &popup.url));
        if navigated && p.status() == 0 && !settled.timed_out {
            let d = p.dom();
            let reason = d.body(p.doc()).map(|id| target::clean(&d.text_content(id), 240)).unwrap_or_default();
            let location = target::short_url(&url, 220);
            let err = if reason.is_empty() {
                format!("Could not open {location}; check the URL or run mote log")
            } else {
                format!("Could not open {location}: {reason}")
            };
            if report.is_empty() {
                return Err(err);
            }
            push_line(&mut report, &err);
            return Err(report);
        }
        if let Err(err) = waiter_result {
            if report.is_empty() {
                return Err(err);
            }
            push_line(&mut report, &err);
            return Err(report);
        }
        if flag(step, "q") {
            return Ok("ok".into());
        }
        if moved && !navigated {
            push_line(&mut report, &format!("url: {}", target::short_url(&url, 240)));
        }
        if settled.timed_out {
            push_line(&mut report, &format!("Page did not settle ({} pending); use mote wait idle", settled.pending));
        }
        let opts = Opts { within: self.within.filter(|_| !navigated), ..Opts::default() };
        let output = if open { snapshot(p, v, &opts) } else { changes(p, v, &opts) };
        if report.is_empty() {
            return Ok(output);
        }
        if output != "no change" {
            push_line(&mut report, &output);
        }
        Ok(report)
    }
}

fn report_notices<T>(
    out: &mut String,
    label: &str,
    entries: Vec<T>,
    dropped: usize,
    mut line: impl FnMut(T) -> String,
) {
    let omitted = entries.len().saturating_sub(5).saturating_add(dropped);
    for entry in entries.into_iter().take(5) {
        push_line(out, &format!("{label}: {}", line(entry)));
    }
    if omitted != 0 {
        push_line(out, &format!("… {omitted} more {label} event{}", if omitted == 1 { "" } else { "s" }));
    }
}

fn popup_id(step: &Step) -> Result<Option<u64>, String> {
    let Some(id) = step.flags.get("popup") else { return Ok(None) };
    if !flag(step, "n") {
        return Err("--popup requires open -n".into());
    }
    id.parse().map(Some).map_err(|_| "--popup needs a numeric popup ID".into())
}

fn popup_line(id: u64, url: &str) -> String {
    let shown = target::short_url(url, 400);
    if shown == url {
        let quoted = shell_quote(url);
        format!("{shown} (mote open -n --popup={id} {quoted})")
    } else {
        shown
    }
}

fn shell_quote(text: &str) -> String {
    if text.is_empty() {
        return "''".into();
    }
    let mut word = String::with_capacity(text.len());
    for ch in text.chars() {
        if !ch.is_ascii_alphanumeric() && !":/@%_+.,=-".contains(ch) {
            word.push('\\');
        }
        word.push(ch);
    }
    word
}

fn push_line(out: &mut String, text: &str) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(text);
}

fn usage_error(usage: &str) -> String {
    format!("Usage: mote {usage}")
}

fn one<'a>(step: &'a Step, usage: &str) -> Result<&'a str, String> {
    match step.args.as_slice() {
        [arg] => Ok(arg),
        _ => Err(usage_error(usage)),
    }
}

fn none(step: &Step, usage: &str) -> Result<(), String> {
    if step.args.is_empty() { Ok(()) } else { Err(usage_error(usage)) }
}

fn count(step: &Step, name: &str, default: usize) -> Result<usize, String> {
    step.flags
        .get(name)
        .map_or(Ok(default), |s| s.parse().map_err(|_| format!("--{name} needs a non-negative integer")))
}

fn timeout(step: &Step, default: Duration) -> Result<Duration, String> {
    let Some(value) = step.flags.get("timeout") else { return Ok(default) };
    value
        .parse::<f64>()
        .ok()
        .and_then(|s| Duration::try_from_secs_f64(s).ok())
        .filter(|d| Instant::now().checked_add(*d).is_some())
        .ok_or_else(|| "--timeout needs a non-negative number of seconds".into())
}

pub fn command_budget(step: &Step) -> Result<Duration, String> {
    let settles = matches!(
        step.cmd.as_str(),
        "open"
            | "back"
            | "forward"
            | "reload"
            | "click"
            | "dblclick"
            | "hover"
            | "focus"
            | "check"
            | "uncheck"
            | "submit"
            | "fill"
            | "type"
            | "select"
            | "upload"
            | "press"
            | "scroll"
    );
    let default = match step.cmd.as_str() {
        "open" | "back" | "forward" | "reload" => NAV_TIMEOUT,
        "wait" => WAIT_TIMEOUT,
        _ => ACT_TIMEOUT,
    };
    Ok(budget(step, timeout(step, default)?, settles && flag(step, "wait")))
}

fn budget(step: &Step, settle: Duration, waits_for_text: bool) -> Duration {
    if waits_for_text && !flag(step, "timeout") { settle + WAIT_TIMEOUT } else { settle }
}

fn within(p: &mut Page, v: &mut View, step: &Step) -> Result<Option<NodeId>, String> {
    let Some(scope) = step.flags.get("in") else { return Ok(None) };
    let id = find_target(p, v, scope)?;
    if !target::is_ref(scope.trim())
        && p.frame_doc(id).and_then(|doc| p.frame_origin(doc)).is_some_and(|(same, _)| !same)
    {
        let number = v.refs.number(id);
        return Err(format!("Cross-origin iframe scope needs a reference; use --in e{number}"));
    }
    Ok(Some(id))
}

fn action_wait(step: &Step) -> Result<Option<Condition<'_>>, String> {
    step.flags
        .get("wait")
        .map(|text| {
            let text = text.trim();
            if text.is_empty() {
                return Err("--wait needs visible text to wait for".into());
            }
            Ok(Condition { description: text, kind: ConditionKind::Text(text) })
        })
        .transpose()
}

fn upload_paths(cwd: Option<&Path>, args: &[String]) -> Result<Vec<UploadedFile>, String> {
    let mut paths = Vec::with_capacity(args.len());
    for arg in args {
        let path = Path::new(arg);
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            let cwd =
                cwd.filter(|p| p.is_absolute()).ok_or("Relative upload path needs the request working directory")?;
            cwd.join(path)
        };
        let metadata = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .and_then(|file| file.metadata())
            .ok()
            .filter(Metadata::is_file)
            .ok_or_else(|| format!("Not a readable file: {}; check the upload path", target::clean(arg, 200)))?;
        paths.push(UploadedFile {
            path,
            dev: metadata.dev(),
            ino: metadata.ino(),
            len: metadata.len(),
            mtime: metadata.mtime(),
            mtime_nsec: metadata.mtime_nsec(),
        });
    }
    Ok(paths)
}

impl UploadedFile {
    pub(crate) fn unchanged(&self, metadata: &Metadata) -> bool {
        metadata.is_file()
            && self.dev == metadata.dev()
            && self.ino == metadata.ino()
            && self.len == metadata.len()
            && self.mtime == metadata.mtime()
            && self.mtime_nsec == metadata.mtime_nsec()
    }
}

struct Condition<'a> {
    description: &'a str,
    kind: ConditionKind<'a>,
}

enum ConditionKind<'a> {
    Text(&'a str),
    Url(&'a str),
    Exists(&'a str),
    Gone(&'a str),
    Idle,
    Delay(Duration),
}

impl<'a> Condition<'a> {
    fn parse(text: &'a str) -> Result<Self, String> {
        let text = text.trim();
        let err = || "Specify text, url:part, css:selector, gone:target, idle, or a delay such as 1500ms".to_owned();
        let kind = if let Some(url) = text.strip_prefix("url:") {
            if url.is_empty() {
                return Err(err());
            }
            ConditionKind::Url(url)
        } else if let Some(target) = text.strip_prefix("gone:") {
            if target.trim().is_empty() {
                return Err(err());
            }
            ConditionKind::Gone(target.trim())
        } else if let Some(selector) = text.strip_prefix("css:") {
            if selector.trim().is_empty() {
                return Err(err());
            }
            ConditionKind::Exists(text)
        } else if text == "idle" {
            ConditionKind::Idle
        } else if let Some(ms) = text.strip_suffix("ms").and_then(|s| s.parse::<u64>().ok()) {
            ConditionKind::Delay(Duration::from_millis(ms))
        } else {
            if text.is_empty() {
                return Err(err());
            }
            ConditionKind::Text(text)
        };
        Ok(Self { description: text, kind })
    }

    fn matches(&self, p: &Page, v: &View) -> Result<bool, String> {
        match self.kind {
            ConditionKind::Text(text) => Ok(target::contains_text(p, text)),
            ConditionKind::Url(part) => Ok(p.url().contains(part)),
            ConditionKind::Exists(target) => target::exists(p, v, target),
            ConditionKind::Gone(target) => target::exists(p, v, target).map(|present| !present),
            ConditionKind::Idle | ConditionKind::Delay(_) => Ok(false),
        }
    }

    fn failure(&self, p: &Page, prefix: &str) -> String {
        format!(
            "{prefix} {}\nAt {} \"{}\"",
            target::clean(self.description, 160),
            target::short_url(&p.url_view(), 240),
            target::clean(&p.title(), 100)
        )
    }

    fn wait(&mut self, p: &mut Page, v: &View, timeout: Duration) -> Result<(), String> {
        let matched = match self.kind {
            ConditionKind::Idle => !p.settle(Settle { timeout }).timed_out,
            ConditionKind::Delay(delay) => {
                let start = Instant::now();
                p.wait_until(timeout.min(delay), &mut |_| start.elapsed() >= delay);
                start.elapsed() >= delay
            }
            _ => {
                let mut invalid = None;
                let matched = p.wait_until(timeout, &mut |p| match self.matches(p, v) {
                    Ok(value) => value,
                    Err(err) => {
                        invalid = Some(err);
                        true
                    }
                });
                if let Some(err) = invalid {
                    return Err(err);
                }
                matched
            }
        };
        if matched { Ok(()) } else { Err(self.failure(p, "Timed out waiting for")) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_delay_from_text_with_units() {
        assert!(
            matches!(Condition::parse("1500ms").unwrap().kind, ConditionKind::Delay(ms) if ms == Duration::from_millis(1500))
        );
        assert!(matches!(Condition::parse("Took 1500ms").unwrap().kind, ConditionKind::Text(_)));
        assert!(matches!(Condition::parse("gone:css:#busy").unwrap().kind, ConditionKind::Gone("css:#busy")));
        assert!(Condition::parse("url:").is_err());
    }

    #[test]
    fn reports_only_five_entries_per_notice_kind() {
        let mut out = String::new();
        report_notices(&mut out, "dialog", (0..8).collect(), 9, |n| target::clean(&format!("message e{n}"), 80));
        report_notices(&mut out, "popup", (0..6).collect(), 0, |n| format!("window {n}"));
        assert_eq!(out.lines().filter(|s| s.starts_with("dialog:")).count(), 5);
        assert_eq!(out.lines().filter(|s| s.starts_with("popup:")).count(), 5);
        assert!(out.contains(r"dialog: message \e4") && !out.contains(r"\e5"));
        assert!(out.contains("… 12 more dialog events") && out.contains("… 1 more popup event"));
    }

    #[test]
    fn popup_command_binds_the_notice_id_to_a_new_tab() {
        let url = "https://example.test/e12?k=1&x=2";
        let line = popup_line(27, url);
        assert_eq!(
            line,
            r"https://example.test/e12?k=1&x=2 (mote open -n --popup=27 https://example.test/e12\?k=1\&x=2)"
        );
        let (_, command) = line.split_once(" (mote ").unwrap();
        let mut steps = plan::parse(command.strip_suffix(')').unwrap(), &Default::default()).unwrap();
        let mut step = steps.pop().unwrap();
        assert_eq!(step.args, [url]);
        assert_eq!(popup_id(&step).unwrap(), Some(27));
        step.flags.remove("n");
        assert_eq!(popup_id(&step).unwrap_err(), "--popup requires open -n");
        step.flags.insert("n".into(), "true".into());
        step.flags.insert("popup".into(), "stale".into());
        assert_eq!(popup_id(&step).unwrap_err(), "--popup needs a numeric popup ID");
        assert!(!popup_line(27, &format!("{url}{}", "a".repeat(400))).contains("mote open"));
    }

    #[test]
    fn refuses_implicit_keypress_when_focus_is_in_another_origin() {
        let mut d = crate::dom::Dom::new();
        let top = d.new_document("https://example.test/");
        let child = d.new_document("https://widgets.test/");
        assert!(press_origin(None, top, |_| unreachable!()).is_ok());
        assert!(press_origin(Some(top), top, |_| unreachable!()).is_ok());
        assert!(press_origin(Some(child), top, |_| Some((true, "https://example.test".into()))).is_ok());
        assert!(
            press_origin(Some(child), top, |_| Some((false, "https://widgets.test".into())))
                .unwrap_err()
                .contains("cross-origin iframe (https://widgets.test)")
        );
        assert!(press_origin(Some(child), top, |_| None).is_err());
    }

    #[test]
    fn redacts_raw_and_percent_encoded_passwords_in_the_same_output() {
        let secret = "A b+한";
        let out = "https://example.test/e12?pw=A+b%2b%ED%95%9C&encoded=%41%20b%2B%ed%95%9c\nA b+한";
        assert_eq!(redact(out.into(), secret), "https://example.test/e12?pw=•••&encoded=•••\n•••");
        assert_eq!(redact("wrong=%a&pw=%25; plain=%".into(), "%"), "wrong=•••a&pw=•••; plain=•••");
        assert_eq!(redact("pw=%32&done=true".into(), "2"), "pw=•••&done=true");
    }

    #[test]
    fn upload_identity_rejects_changed_metadata_even_at_the_same_path() {
        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let upload = upload_paths(Some(cwd), &["Cargo.toml".into()]).ok().unwrap().pop().unwrap();
        let meta = std::fs::metadata(&upload.path).unwrap();
        assert!(upload.unchanged(&meta));
        for changed in [
            UploadedFile { dev: upload.dev ^ 1, ..upload.clone() },
            UploadedFile { ino: upload.ino ^ 1, ..upload.clone() },
            UploadedFile { len: upload.len ^ 1, ..upload.clone() },
            UploadedFile { mtime: upload.mtime ^ 1, ..upload.clone() },
            UploadedFile { mtime_nsec: upload.mtime_nsec ^ 1, ..upload.clone() },
        ] {
            assert!(!changed.unchanged(&meta));
        }
    }

    #[test]
    fn fails_relative_uploads_without_a_request_working_directory() {
        assert!(upload_paths(None, &["photo.png".into()]).err().unwrap().contains("working directory"));
    }
}
