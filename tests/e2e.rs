mod server;
mod support;

use serde_json::{Value as Json, json};
use server::Server;
use std::fs;
use std::thread;
use std::time::{Duration, Instant};
use support::Mote;

fn assert_idle_cpu(mote: &Mote, pid: u64) {
    let interval = Duration::from_millis(750);
    let mut quiet = 0;
    let mut previous = mote.metrics();
    assert_eq!(previous.pid, pid, "daemon restarted after the loop");
    let mut samples = [0; 8];
    for sample in &mut samples {
        let next_sample = Instant::now() + interval;
        while let Some(remaining) = next_sample.checked_duration_since(Instant::now()) {
            thread::park_timeout(remaining);
        }
        let current = mote.metrics();
        assert_eq!(current.pid, pid, "daemon restarted during sampling");
        let delta = current.cpu_ms.checked_sub(previous.cpu_ms).expect("daemon CPU time must be monotonic");
        previous = current;
        *sample = delta;
        if delta <= 15 {
            quiet += 1;
            if quiet == 2 {
                return;
            }
        } else {
            quiet = 0;
        }
    }
    panic!("daemon did not become idle; CPU ms per 750 ms: {samples:?}");
}

fn has(output: &str, value: &str) {
    assert!(output.contains(value), "missing {value:?} in:\n{output}");
}

fn ref_row(row: &str) -> Option<(&str, &str)> {
    let (id, label) = row.trim_start().split_once(' ')?;
    let digits = id.strip_prefix('e')?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some((id, label))
}

fn has_change(output: &str, marker: char, content: &str) {
    assert!(
        output
            .lines()
            .filter_map(|row| row.strip_prefix(marker))
            .filter_map(ref_row)
            .any(|(_, label)| label.starts_with(content)),
        "missing {marker} {content:?} in:\n{output}"
    );
}

#[test]
fn local_and_inactive_daemon_commands_do_not_start_a_daemon() {
    let mote = Mote::new();
    let help = mote.ok(&["help"]);
    assert!(
        help.lines().any(|line| line.starts_with("Manage:") && line.split_whitespace().any(|word| word == "clear"))
    );
    assert_eq!(mote.ok(&["--help"]), help);
    has(&mote.ok(&["guide"]), "mote is a browser for shell agents");
    assert_eq!(mote.ok(&["version"]).trim(), concat!("mote ", env!("CARGO_PKG_VERSION")));
    assert_eq!(mote.ok(&["--version"]), mote.ok(&["version"]));
    let open = mote.ok(&["help", "open"]);
    for option in ["--popup=N", "--wait text", "--timeout seconds"] {
        has(&open, option);
    }
    has(&mote.ok(&["help", "click"]), "--wait text");
    assert_eq!(mote.ok(&["stop"]).trim(), "not running");
    assert_eq!(mote.ok(&["status"]).trim(), "not running");
    assert_eq!(mote.output(&["stop", "unexpected"], None).status.code(), Some(2));
    assert!(fs::read_dir(&mote.directory).unwrap().next().is_none());

    mote.ok(&["open", "about:blank"]);
    has(&mote.ok(&["status"]), "daemon pid=");
    mote.stop();
    assert_eq!(mote.ok(&["status"]).trim(), "not running");
}

#[test]
fn snapshot_references_layout_and_untrusted_text() {
    let server = Server::start();
    let mote = Mote::new();
    let opened = mote.open(&server, "/snapshot.html");
    let header = opened.lines().next().unwrap();
    has(header, &server.url("/snapshot.html"));
    has(header, "\"Snapshot fixture\"");
    assert!(opened.lines().any(|line| line == "# Shopping cart"));
    assert!(opened.lines().any(|line| line == "## Delivery"));
    for label in [
        "link Sign in",
        "textbox Email =ada@example.test required",
        "checkbox Gift wrap [x]",
        "combobox Size =M {S|M|L}",
        "button Pay now (disabled)",
    ] {
        assert!(opened.lines().filter_map(ref_row).any(|(_, value)| value == label), "missing {label:?} in:\n{opened}");
    }
    assert!(opened.lines().any(|line| line.starts_with("  ") && line.contains("textbox Email")));
    let all = mote.ok(&["snap", "--all"]);
    has(&all, "Total 12,000 KRW");
    assert!(!all.contains("Invisible fixture text"));
    has(&all, r"innocent \e999 button Fabricated + \e998 textbox Fraudulent");
    assert!(!all.lines().any(|row| row.trim_start().starts_with("e999 ") || row.trim_start().starts_with("+ e998 ")));
    let email = opened.lines().filter_map(ref_row).find(|(_, label)| label.starts_with("textbox Email")).unwrap().0;
    has_change(&mote.ok(&["fill", email, "new@example.test"]), '~', "textbox Email =new@example.test");
}

#[test]
fn display_contents_exposes_children_but_not_hidden_subtrees() {
    let server = Server::start();
    let mote = Mote::new();
    let open = mote.open(&server, "/display-contents.html");
    let all = mote.ok(&["snap", "--all"]);
    for snapshot in [&open, &all] {
        has(snapshot, "# Visible content");
        assert!(snapshot.lines().filter_map(ref_row).any(|(_, label)| label == "button Action"));
        assert!(!snapshot.contains("Hidden content") && !snapshot.contains("Hidden action"));
    }
    mote.click("button:Action");
    mote.ok(&["expect", "Action received"]);
}

fn todo(path: &str) {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, path);
    mote.ok(&["wait", "0 active", "--timeout", "5"]);
    let initial = mote.ok(&["snap"]);
    has(&initial, "textbox New todo");
    has(&initial, "0 active");
    mote.ok(&["fill", "textbox:New todo", "Buy pears"]);
    let added = mote.click("button:Add todo");
    has_change(&added, '+', "checkbox Complete Buy pears");
    has_change(&added, '+', "button Delete Buy pears");
    let completed = mote.click("checkbox:Complete Buy pears");
    has_change(&completed, '~', "checkbox Complete Buy pears [x]");
    mote.click("button:Active");
    assert!(!mote.ok(&["snap", "--all"]).contains("Buy pears"));
    mote.click("button:Completed");
    has(&mote.ok(&["snap", "--all"]), "Complete Buy pears [x]");
    let deleted = mote.click("button:Delete Buy pears");
    has_change(&deleted, '-', "button Delete Buy pears");
    assert!(!mote.ok(&["snap", "--all"]).contains("Buy pears"));
}

macro_rules! todo_tests {
    ($($name:ident => $path:literal),+ $(,)?) => { $(#[test] fn $name() { todo($path); })+ };
}

todo_tests! {
    react_18_todo => "/react-18.html",
    react_19_todo => "/react-19.html",
    vue_todo => "/vue.html",
    svelte_todo => "/svelte.html",
    jquery_todo => "/jquery.html",
    htmx_todo => "/htmx.html",
    alpine_todo => "/alpine.html",
    lit_todo => "/lit.html",
}

#[test]
fn login_redirect_profiles_and_persisted_cookies() {
    let server = Server::start();
    let mote = Mote::new();
    has(&mote.open(&server, "/protected"), "Sign in required");
    mote.open(&server, "/login.html");
    mote.ok(&["fill", "css:input[name=user]", "ada"]);
    mote.ok(&["fill", "css:input[name=password]", "fixture"]);
    let after = mote.click("button:Sign in");
    has(&after, "Private account");
    mote.ok(&["expect", "url:/protected"]);
    assert!(!mote.eval("document.cookie").contains("mote_auth"));
    mote.eval("localStorage.setItem('profile-probe', 'ada')");
    let other = mote.ok(&["-s", "other", "open", &server.url("/protected")]);
    has(&other, "Sign in required");
    assert_eq!(mote.ok(&["-s", "other", "eval", "localStorage.getItem('profile-probe')"]).trim(), "null");
    mote.stop();
    has(&mote.open(&server, "/protected"), "Private account");
    assert_eq!(mote.eval("localStorage.getItem('profile-probe')"), "ada");
    let requests = server.requests();
    let login = requests.iter().position(|r| r.method == "POST" && r.target == "/login").unwrap();
    assert_eq!(requests[login].body.as_slice(), b"user=ada&password=fixture");
    assert!(requests[login + 1..].iter().any(|r| r.method == "GET"
        && r.target == "/protected"
        && r.header("Cookie").is_some_and(|v| v.contains("mote_auth=fixture"))));
}

#[test]
fn native_form_controls_and_multipart_bytes() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/forms.html");
    mote.ok(&["select", "css:#color", "Green"]);
    assert_eq!(mote.ok(&["get", "css:#color", "value"]).trim(), "green");
    mote.click("css:#fast");
    assert_eq!(
        mote.eval("document.querySelector('#fast').checked && !document.querySelector('#slow').checked"),
        "true"
    );
    mote.ok(&["check", "css:#enabled"]);
    mote.ok(&["uncheck", "css:#enabled"]);
    assert_eq!(mote.eval("document.querySelector('#enabled').checked"), "false");
    mote.ok(&["check", "css:#enabled"]);
    mote.ok(&["fill", "css:#notes", "Notes content"]);
    mote.ok(&["fill", "css:#editable", "Edited in place"]);
    assert_eq!(mote.ok(&["get", "css:#editable", "text"]).trim(), "Edited in place");
    let file = mote.directory.join("fixture upload.txt");
    fs::write(&file, b"first line\nsecond line").unwrap();
    let path = file.to_str().unwrap();
    let response = mote.ok(&["upload", "css:#file", path]);
    has(&response, "fixture upload.txt");
    assert!(!response.contains(path), "upload response exposed the local path:\n{response}");
    assert_eq!(mote.eval("document.querySelector('#file').files[0].name"), "fixture upload.txt");
    has(&mote.click("button:Send upload"), "Upload received");
    let requests = server.requests();
    let upload = requests.iter().find(|r| r.target == "/upload" && r.method == "POST").unwrap();
    let content_type = upload.header("Content-Type").unwrap();
    assert!(content_type.starts_with("multipart/form-data;"), "{content_type}");
    let boundary = content_type.split_once("boundary=").unwrap().1.trim_matches('"');
    let body = std::str::from_utf8(&upload.body).unwrap();
    let delimit = format!("--{boundary}");
    assert!(body.starts_with(&delimit) && body.trim_end().ends_with(&format!("{delimit}--")));
    let parts: Vec<_> = body.split(&delimit).filter_map(|part| part.split_once("\r\n\r\n")).collect();
    for (name, value) in [("color", "green"), ("speed", "fast"), ("enabled", "yes"), ("notes", "Notes content")] {
        let field = format!("name=\"{name}\"");
        let payload = format!("{value}\r\n");
        assert!(
            parts.iter().any(|(header, data)| header.contains(&field) && *data == payload),
            "missing {name}: {body}"
        );
    }
    assert!(parts.iter().any(|(header, data)| header.contains("name=\"attachment\"")
        && header.contains("filename=\"fixture upload.txt\"")
        && *data == "first line\nsecond line\r\n"));
}

#[test]
fn push_state_keeps_document_across_back_and_forward() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/spa.html");
    mote.eval("window.sameDocument = 'initial document'");
    mote.click("button:Show details");
    mote.ok(&["expect", "url:?view=details"]);
    assert_eq!(mote.eval("history.state.details"), "true");
    mote.ok(&["back"]);
    assert_eq!(mote.ok(&["url"]).trim(), server.url("/spa.html"));
    has(&mote.ok(&["snap"]), "Listing view");
    mote.ok(&["forward"]);
    mote.ok(&["expect", "url:?view=details"]);
    has(&mote.ok(&["snap"]), "Detail view");
    assert_eq!(mote.eval("window.sameDocument"), "initial document");
    assert_eq!(server.requests().iter().filter(|r| r.target.starts_with("/spa.html")).count(), 1);
}

#[test]
fn frame_and_cors_origin_boundaries() {
    let server = Server::start();
    let other = Server::start();
    let origin = other.url("");
    let mote = Mote::new();
    mote.open(&server, &format!("/frames.html?origin={origin}"));
    assert_eq!(
        mote.eval("document.querySelector('#same').contentDocument.querySelector('h2').textContent"),
        "Frame document sentinel"
    );
    assert_eq!(mote.eval("(() => { const frame = document.querySelector('#cross'); if (frame.contentDocument) return false; try { return !frame.contentWindow.document; } catch (_) { return true; } })()"), "true");
    assert!(other.requests().iter().any(|r| r.target == "/foreign-child.html"));
    let get = format!(
        "fetch({origin:?} + '/cors/allowed', {{headers: {{'X-Fixture': 'probe'}}}}).then(response => response.text())"
    );
    assert_eq!(mote.eval(&get), "cors allowed");
    let denied = format!("fetch({origin:?} + '/cors/denied').then(() => 'exposed', () => 'blocked')");
    assert_eq!(mote.eval(&denied), "blocked");
    let requests = other.requests();
    let preflight = requests.iter().position(|r| r.method == "OPTIONS" && r.target == "/cors/allowed").unwrap();
    assert_eq!(requests[preflight].header("Origin"), Some(server.url("").as_str()));
    assert!(
        requests[preflight + 1..]
            .iter()
            .any(|r| r.method == "GET" && r.target == "/cors/allowed" && r.header("X-Fixture") == Some("probe"))
    );
}

#[test]
fn cross_origin_agent_snapshot_requires_an_explicit_frame_reference() {
    let server = Server::start();
    let other = Server::start();
    let origin = other.url("");
    let mote = Mote::new();
    mote.open(&server, &format!("/frames.html?origin={origin}"));

    let snapshot = mote.ok(&["snap", "--all"]);
    has(&snapshot, "Frame document sentinel");
    let (frame, label) = snapshot
        .lines()
        .filter_map(ref_row)
        .find(|(_, label)| label.starts_with("iframe Cross-origin child"))
        .unwrap_or_else(|| panic!("missing cross-origin iframe in:\n{snapshot}"));
    has(label, &format!("[origin {origin}]"));
    assert!(!snapshot.contains("Saturday workshop schedule"));
    assert!(!snapshot.contains("Next workshop"));
    mote.ok(&["expect", "Frame document sentinel"]);
    mote.fails(&["expect", "Saturday workshop schedule"]);
    mote.fails(&["expect", "css:#calendar-next"]);
    mote.fails(&["get", "css:#calendar-next", "text"]);
    mote.fails(&["snap", "--in", "css:#cross"]);

    let scoped = mote.ok(&["snap", "--in", frame]);
    has(&scoped, "Saturday workshop schedule");
    let (next, _) = scoped
        .lines()
        .filter_map(ref_row)
        .find(|(_, label)| label == &"button Next workshop")
        .unwrap_or_else(|| panic!("missing foreign button in:\n{scoped}"));
    assert!(!scoped.contains("Frame document sentinel"));
    mote.fails(&["expect", "css:#calendar-next"]);

    mote.ok(&["focus", next]);
    has(&mote.ok(&["snap", "--in", frame]), "Next workshop focused");
    mote.fails(&["press", "Enter"]);
    assert!(!mote.ok(&["snap", "--in", frame]).contains("Workshop advanced"));
    for (args, expected) in
        [(&["press", "Enter", next][..], "Workshop advanced 1"), (&["click", next][..], "Workshop advanced 2")]
    {
        let top = mote.ok(&["snap"]);
        has(&top, "Frame isolation");
        assert!(!top.contains("Saturday workshop schedule"), "{top}");
        let response = mote.ok(args);
        has(&response, expected);
        assert!(!response.contains("Frame isolation"), "unexpected top-level content:\n{response}");
        assert!(!response.contains("Frame document sentinel"), "unexpected sibling frame content:\n{response}");
    }
}

#[test]
fn custom_element_shadow_dom_observer_and_dialogs() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/platform.html");
    mote.click("button:Shadow action");
    mote.ok(&["expect", "Shadow click delivered"]);
    mote.click("button:Change watched node");
    mote.ok(&["wait", "Observer delivered", "--timeout", "5"]);
    let modal = mote.click("button:Open modal");
    has(&modal, "Fixture modal");
    has(&modal, "Dismiss modal");
    assert_eq!(mote.eval("document.querySelector('dialog').open"), "true");
    mote.click("button:Dismiss modal");
    assert_eq!(mote.eval("document.querySelector('dialog').open"), "false");
    mote.click("button:Ask for name");
    mote.ok(&["expect", "Dialog response true:Ada"]);
}

#[test]
fn scroll_target_notifies_intersection_observer_and_loads_a_workshop() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/scroll-observer.html");
    assert_eq!(mote.eval("window.scrollY"), "0");
    assert_eq!(mote.eval("document.querySelector('#workshops').children.length"), "1");

    mote.ok(&["scroll", "css:#more-workshops"]);
    mote.ok(&["wait", "Workshop loaded by intersection", "--timeout", "5"]);
    mote.ok(&["expect", "Viewport scrolled"]);
    assert_eq!(mote.eval("document.querySelector('#workshops').children.length"), "2");
}

#[test]
fn click_dismiss_cancels_dialogs_only_for_that_click() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/dismiss-dialogs.html");

    let invalid = mote.output(&["dblclick", "css:#ask", "--dismiss"], None);
    assert_eq!(invalid.status.code(), Some(2));
    has(&String::from_utf8_lossy(&invalid.stderr), "--dismiss is only supported by click");
    mote.ok(&["expect", "Waiting for an answer"]);
    mote.ok(&["click", "css:#ask", "--dismiss"]);
    mote.ok(&["expect", "Confirm false; prompt cancelled"]);
    mote.click("css:#ask");
    mote.ok(&["expect", "Confirm true; prompt Ada"]);

    let leave = "link:Leave this page";
    mote.ok(&["click", leave, "--dismiss"]);
    assert_eq!(mote.eval("location.pathname"), "/dismiss-dialogs.html");
    assert_eq!(mote.eval("window.beforeUnloadCalls"), "1");
    assert!(!server.requests().iter().any(|r| r.target == "/popup.html"));
    mote.click(leave);
    assert_eq!(mote.eval("location.pathname"), "/popup.html");
    mote.ok(&["expect", "Popup destination"]);
}

#[test]
fn parser_write_and_script_lifecycle() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/scripts.html");
    assert_eq!(mote.ok(&["get", "css:#written", "text"]).trim(), "Parser inserted text");
    let steps: Vec<String> = serde_json::from_str(&mote.eval("steps")).unwrap();
    let index = |s: &str| steps.iter().position(|step| step == s).unwrap_or_else(|| panic!("missing {s}: {steps:?}"));
    let order = ["head", "written", "defer", "dependency", "module", "DOMContentLoaded", "load"];
    assert!(order.windows(2).all(|pair| index(pair[0]) < index(pair[1])), "{steps:?}");
    assert!(index("head") < index("async") && index("async") < index("load"), "{steps:?}");
    assert_eq!(mote.eval("window.asyncScriptUrl"), server.url("/async.js"));
    assert_eq!(mote.eval("document.currentScript === null"), "true");
}

#[test]
fn streamed_fetch_reads_first_chunk_before_releasing_tail() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/snapshot.html");
    let body = mote.eval(
        r#"(async () => {
        const reader = (await fetch('/chunks')).body.getReader();
        const decoder = new TextDecoder();
        let first = '';
        while (first.length < 5) {
            const part = await reader.read();
            if (part.done) throw Error('stream closed before release');
            first += decoder.decode(part.value, {stream: true});
        }
        if (first !== 'first') throw Error('unexpected first chunk: ' + first);
        await fetch('/release', {method: 'POST'});
        let tail = '';
        for (;;) {
            const part = await reader.read();
            if (part.done) break;
            tail += decoder.decode(part.value, {stream: true});
        }
        return first + ' / ' + tail + decoder.decode();
    })()"#,
    );
    assert_eq!(body, "first / second");
    assert_eq!(mote.eval("fetch('/delayed').then(r => r.text())"), "delayed response");
    has(&mote.eval("fetch('/sse').then(r => r.text())"), "data: fixture event");
    let recorded = mote.eval("fetch('/requests').then(r => r.text())");
    has(&recorded, "GET /chunks");
    has(&recorded, "POST /release");
    has(&mote.ok(&["requests", "/delayed"]), "/delayed");
}

#[test]
fn websocket_round_trip_and_clean_close() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/snapshot.html");
    let result = mote.eval(
        r#"new Promise((resolve, reject) => {
        const ws = new WebSocket(location.origin.replace(/^http/, 'ws') + '/ws');
        let message = '';
        ws.onopen = () => ws.send('mote echo');
        ws.onerror = () => reject(Error('WebSocket failed'));
        ws.onmessage = event => { message = event.data; ws.close(1000, 'fixture done'); };
        ws.onclose = event => resolve([message, event.code, event.wasClean]);
    })"#,
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result).unwrap(),
        serde_json::json!(["mote echo", 1000, true])
    );
}

#[test]
fn plans_report_failed_step_and_persist_variable_templates() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/snapshot.html");
    let plan = r#"fill css:#email "$address"; get css:#email value"#;
    let first = mote.ok(&["run", plan, "address=first@example.test", "--save", "set-email"]);
    assert_eq!(first.trim(), "first@example.test");
    has(&mote.ok(&["plans"]), "set-email");
    mote.stop();
    mote.open(&server, "/snapshot.html");
    assert_eq!(mote.ok(&["run", "@set-email", "address=next@example.test"]).trim(), "next@example.test");
    let stored = fs::read_to_string(mote.directory.join("home/plans/set-email")).unwrap();
    assert!(stored.contains("address") && !stored.contains("first@example.test"));
    let failed = mote.fails(&[
        "run",
        "fill css:#email partial@example.test; click css:#missing; fill css:#email skipped@example.test",
    ]);
    let error = String::from_utf8_lossy(&failed.stderr);
    assert!(error.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "2"), "{error}");
    let description = format!("{error}{}", String::from_utf8_lossy(&failed.stdout));
    has(&description, "missing");
    has(&description, "partial@example.test");
    assert_eq!(mote.ok(&["get", "css:#email", "value"]).trim(), "partial@example.test");
    let stdin = mote.ok_input(&["run", "-"], Some("fill css:#email stdin@example.test; get css:#email value\n"));
    assert_eq!(stdin.trim(), "stdin@example.test");
}

#[test]
fn interrupted_script_does_not_poison_tab_or_daemon() {
    let server = Server::start();
    let mote = Mote::new();
    let output = mote.output(&["open", &server.url("/loop.html")], None);
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    assert!(server.requests().iter().any(|r| r.target == "/loop.html"));
    if output.status.success() {
        has(&String::from_utf8_lossy(&output.stdout), "Survived script interruption");
    }
    assert_eq!(mote.eval("6 * 7"), "42");
    has(&mote.open(&server, "/snapshot.html"), "Shopping cart");
}

#[test]
fn target_errors_offer_choices_and_numbered_names_disambiguate() {
    let server = Server::start();
    let mote = Mote::new();
    let snap = mote.open(&server, "/snapshot.html");
    let ids: Vec<_> = snap
        .lines()
        .filter_map(ref_row)
        .filter_map(|(id, label)| (label == "button Duplicate").then_some(id))
        .collect();
    assert_eq!(ids.len(), 2);
    let missing = mote.fails(&["click", "Duplicatf"]);
    has(&String::from_utf8_lossy(&missing.stderr), "Duplicate");
    let ambiguous = mote.fails(&["click", "button:Duplicate"]);
    for id in ids {
        has(&String::from_utf8_lossy(&ambiguous.stderr), id);
    }
    mote.click("button:Duplicate#2");
    mote.ok(&["expect", "Duplicate pressed: 2"]);
}

#[test]
fn euc_kr_http_document_is_decoded() {
    let server = Server::start();
    let mote = Mote::new();
    has(&mote.open(&server, "/euc-kr"), "안녕하세요");
    assert_eq!(mote.ok(&["get", "css:h1", "text"]).trim(), "안녕하세요");
}

#[test]
fn target_blank_reports_a_url_that_can_open_in_a_new_tab() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/platform.html");
    let before = mote.ok(&["tabs"]);
    let change = mote.click("link:Open separate tab");
    let url = change
        .lines()
        .find_map(|line| line.strip_prefix("popup: ").and_then(|report| report.split_ascii_whitespace().next()))
        .unwrap_or_else(|| panic!("no popup report in:\n{change}"));
    assert_eq!(url, server.url("/popup.html"));
    assert_eq!(mote.ok(&["tabs"]), before);
    has(&mote.ok(&["open", url, "-n"]), "Popup destination");
    let after = mote.ok(&["tabs"]);
    has(&after, "/platform.html");
    has(&after, "/popup.html");
}

#[test]
fn dynamic_iframe_has_a_window_immediately_after_insertion() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/snapshot.html");
    let value = mote.eval(
        r#"(() => {
        const frame = document.createElement('iframe');
        document.body.appendChild(frame);
        return [frame.contentWindow !== null, frame.contentWindow.parent === window,
                frame.contentDocument === frame.contentWindow.document];
    })()"#,
    );
    assert_eq!(serde_json::from_str::<serde_json::Value>(&value).unwrap(), serde_json::json!([true, true, true]));
}

#[test]
fn dedicated_worker_has_a_separate_global() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/snapshot.html");
    let value = mote.eval(
        r#"new Promise((resolve, reject) => {
        window.mainOnly = 'main realm';
        const worker = new Worker('/worker.js');
        worker.onmessage = event => {
            worker.terminate();
            resolve({...event.data, parentWorkerValue: typeof window.workerOnly, mainOnly: window.mainOnly});
        };
        worker.onerror = event => { worker.terminate(); reject(Error(event.message || 'worker failed')); };
        worker.postMessage({sentinel: 'from the main realm'});
    })"#,
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&value).unwrap(),
        serde_json::json!({
            "echo": {"sentinel": "from the main realm"}, "parentGlobalVisible": false, "documentVisible": false,
            "workerOnly": "worker realm", "parentWorkerValue": "undefined", "mainOnly": "main realm"
        })
    );
}

fn timed_navigation_loop(path: &str) {
    let server = Server::start();
    let mote = Mote::new();
    mote.ok(&["open", "about:blank"]);
    let pid = mote.metrics().pid;
    mote.open_with_deadline(&server.url(path));
    let requests = server.requests();
    assert!(
        requests.iter().filter(|req| req.target.starts_with(path)).count() >= 2,
        "navigation loop did not start: {requests:?}"
    );
    assert_idle_cpu(&mote, pid);
}

#[test]
fn runaway_reload_obeys_deadline() {
    timed_navigation_loop("/reload-loop.html");
}

#[test]
fn runaway_redirect_obeys_deadline() {
    timed_navigation_loop("/redirect-loop");
}

fn timed_callback_loop(kind: &str) {
    let server = Server::start();
    let mote = Mote::new();
    mote.ok(&["open", "about:blank"]);
    let pid = mote.metrics().pid;
    mote.open_with_deadline(&server.url(&format!("/scheduled-loop.html?kind={kind}")));
    let count = mote.ok(&["eval", "window.loopTicks", "--timeout", "1"]);
    assert!(count.trim().parse::<usize>().is_ok_and(|n| n > 0), "{kind} callback never ran: {count}");
    assert_idle_cpu(&mote, pid);
}

#[test]
fn runaway_interval_obeys_deadline() {
    timed_callback_loop("interval");
}

#[test]
fn runaway_animation_frame_obeys_deadline() {
    timed_callback_loop("raf");
}

#[test]
fn runaway_microtasks_obey_deadline() {
    timed_callback_loop("microtask");
}

fn navigation_pss_kb(metrics: &support::Metrics) -> u64 {
    #[cfg(target_os = "linux")]
    {
        // Other daemons can exit and change the PSS of our unchanged executable mappings.
        let path = format!("/proc/{}/smaps_rollup", metrics.pid);
        let text = fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        text.lines()
            .find_map(|line| line.strip_prefix("Pss_Anon:")?.split_whitespace().next()?.parse().ok())
            .unwrap_or_else(|| panic!("Pss_Anon unavailable in {path}"))
    }
    #[cfg(target_os = "macos")]
    {
        metrics.pss_kb
    }
}

#[test]
fn chained_command_output_stays_on_separate_lines() {
    let server = Server::start();
    let mote = Mote::new();
    for args in [&["open", &server.url("/bench-todo.html")][..], &["fill", "e1", "Buy milk"], &["title"], &["snap"]] {
        let out = mote.ok(args);
        assert!(out.ends_with('\n') && !out.ends_with("\n\n"), "{args:?}: {out:?}");
    }
}

#[test]
fn ten_same_tab_reopens_do_not_grow_pss_more_than_twenty_percent() {
    let server = Server::start();
    let mote = Mote::new();
    let url = server.url("/memory-reopen.html");
    has(&mote.ok(&["open", &url]), "Repeated navigation fixture");
    assert_eq!(mote.eval("document.querySelector('#entries').children.length"), "1200");
    let initial = mote.metrics();
    let initial_pss = navigation_pss_kb(&initial);
    assert!(initial_pss > 0, "navigation memory measurement unavailable");
    for _ in 0..10 {
        mote.ok(&["open", &url]);
    }
    let final_metrics = mote.metrics();
    assert_eq!(final_metrics.pid, initial.pid, "daemon restarted during reopens");
    let final_pss = navigation_pss_kb(&final_metrics);
    assert!(
        final_pss > 0 && final_pss * 5 <= initial_pss * 6,
        "navigation memory after ten reopens: {initial_pss} → {final_pss} KiB"
    );
}

fn handoff(mote: &Mote) -> (Json, String) {
    let output = mote.output(&["handoff"], None);
    assert!(output.status.success(), "{output:?}");
    (serde_json::from_slice(&output.stdout).unwrap(), String::from_utf8(output.stderr).unwrap())
}

#[test]
fn handoff_repeats_the_actions_of_this_document() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/login.html");
    mote.ok(&["fill", "textbox:User", "from another page"]);
    mote.open(&server, "/handoff.html");
    assert_eq!(handoff(&mote).0, json!({ "url": server.url("/handoff.html"), "stopOnMismatch": true, "items": [] }));

    mote.ok(&["fill", "textbox:Name", "Ada ${plan} $5"]);
    mote.ok(&["type", "textbox:Notes", "near door"]);
    mote.ok(&["select", "combobox:Seat", "Window"]);
    mote.ok(&["check", "checkbox:Newsletter"]);
    mote.ok(&["check", "checkbox:Terms"]);
    mote.click("button:Next step");
    mote.ok(&["fill", "textbox:Coupon", "SPRING"]);
    mote.ok(&["press", "Control+a"]);

    let (plan, notes) = handoff(&mote);
    assert_eq!(notes, "");
    assert_eq!(plan["url"], server.url("/handoff.html"));
    let wait =
        |target: &Json| json!({ "op": "wait", "until": { "target": target, "state": "exists" }, "timeoutMs": 10000 });
    let act = |target: Json, mut op: Json| {
        op["target"] = target.clone();
        json!([wait(&target), op])
    };
    let seat = json!({ "role": "combobox", "name": "Seat" });
    let news = json!({ "role": "checkbox", "name": "Newsletter" });
    let terms = json!({ "role": "checkbox", "name": "Terms" });
    let next = json!({ "role": "button", "name": "Next step" });
    let notes = json!({ "selector": "[name=\"notes\"]" });
    assert_eq!(
        plan["items"],
        json!([
            {
                "id": "1 fill",
                "steps": act(json!({ "selector": "#name" }), json!({ "op": "fill", "value": "Ada $${plan} $5" })),
            },
            {
                "id": "2 type",
                "steps": act(notes.clone(), json!({ "op": "type", "text": "near door" })),
                "expect": { "target": notes, "equals": "near door" },
            },
            { "id": "3 select", "steps": act(seat, json!({ "op": "select", "value": "Window" })) },
            {
                "id": "4 check",
                "steps": act(news.clone(), json!({ "op": "click" })),
                "expect": { "target": news, "state": "checked" },
            },
            { "id": "5 check", "steps": [wait(&terms)], "expect": { "target": terms, "state": "checked" } },
            { "id": "6 click", "steps": act(next, json!({ "op": "click" })) },
            {
                "id": "7 fill",
                "steps": act(json!({ "selector": "#coupon" }), json!({ "op": "fill", "value": "SPRING" })),
            },
            { "id": "8 press", "steps": [{ "op": "key", "key": "Control+a" }] },
        ])
    );
}

#[test]
fn handoff_stops_before_what_it_cannot_repeat() {
    let server = Server::start();
    let mote = Mote::new();
    for (args, reason) in [
        (["fill", "textbox:Code", "hunter2"].as_slice(), "a password is never handed over"),
        (&["press", "7", "textbox:Code"], "a password is never handed over"),
        (&["click", "button:Reset form"], "the page opened a dialog"),
        (&["hover", "button:Next step"], "hover has no counterpart in browser_run"),
        (&["click", "button:Copy#2"], "no id, name or label singles it out"),
        (&["open", "#later"], "it moves within the page"),
    ] {
        mote.open(&server, "/handoff.html");
        mote.ok(&["fill", "textbox:Name", "Ada"]);
        let later = server.url("/handoff.html#later");
        mote.ok(&args.iter().map(|&arg| if arg == "#later" { &later } else { arg }).collect::<Vec<_>>());
        mote.ok(&["fill", "textbox:Notes", "left out"]);
        let (plan, notes) = handoff(&mote);
        assert_eq!(plan["items"].as_array().unwrap().len(), 1, "{args:?}: {plan}");
        assert!(notes.contains(reason) && notes.contains("The action after it is left out too."), "{args:?}: {notes}");
        assert!(!plan.to_string().contains("hunter2") && !notes.contains("hunter2"), "{plan} {notes}");
    }

    mote.open(&server, "/frames.html");
    mote.click("button:Frame action");
    let (plan, notes) = handoff(&mote);
    assert_eq!(plan["items"], json!([]));
    assert!(notes.contains("inside an iframe"), "{notes}");
}

#[test]
fn handoff_keeps_only_the_address_once_the_server_was_told() {
    let server = Server::start();
    let mote = Mote::new();
    mote.open(&server, "/handoff.html");
    mote.click("button:Next step");
    assert_eq!(handoff(&mote).0["items"].as_array().unwrap().len(), 1);
    mote.click("button:Book now");
    let (plan, notes) = handoff(&mote);
    assert_eq!(plan, json!({ "url": server.url("/handoff.html?step=review"), "stopOnMismatch": true, "items": [] }));
    assert!(notes.contains("the page has sent POST") && notes.contains("/release"), "{notes}");

    // The answer to a form has no address of its own, unless the server redirects to one.
    mote.open(&server, "/forms.html");
    mote.click("button:Send upload");
    mote.ok(&["eval", "1"]);
    let (plan, notes) = handoff(&mote);
    assert_eq!(plan["items"], json!([]));
    assert!(notes.contains("the answer to a submitted form"), "{notes}");

    mote.open(&server, "/login.html");
    mote.ok(&["run", "fill textbox:User ada; fill textbox:Password fixture; click 'button:Sign in'"]);
    let (plan, notes) = handoff(&mote);
    assert_eq!(plan["url"], server.url("/protected"));
    assert_eq!(notes, "");
}

#[test]
fn handoff_needs_a_web_page_and_a_command_of_its_own() {
    let mote = Mote::new();
    mote.ok(&["open", "about:blank"]);
    mote.fails(&["handoff"]);
    mote.fails(&["run", "url; handoff"]);
}
