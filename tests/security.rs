mod server;
mod support;

use serde_json::{Value, json};
use server::{Fixture, Server};
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};
use support::Mote;
use url::Url;

fn mote() -> Mote {
    Mote::with_timeout(Duration::from_secs(4))
}

fn html(body: impl std::fmt::Display) -> Fixture {
    Fixture::new("text/html; charset=utf-8", format!("<!doctype html>{body}"))
}

fn other_url(server: &Server, path: &str) -> String {
    let mut url = Url::parse(&server.url(path)).unwrap();
    url.set_host(Some("localhost")).unwrap();
    url.into()
}

fn eval_json(mote: &Mote, script: &str) -> Value {
    let result = mote.eval(script);
    serde_json::from_str(&result).unwrap_or_else(|err| panic!("invalid result {result:?}: {err}"))
}

#[test]
fn stylesheet_rules_are_origin_checked_and_html_is_not_applied() {
    let foreign = Server::with_routes([
        ("/style.css", Fixture::new("text/css", "#probe { opacity: 0.5; }")),
        ("/not-css", Fixture::new("text/html", "#probe { visibility: hidden; }")),
    ]);
    let site = Server::with_routes([(
        "/",
        html(format!(
            r#"
        <style id="local">#probe {{ display: block; }}</style>
        <link id="css" rel="stylesheet" href="{}">
        <link id="html" rel="stylesheet" href="{}">
        <p id="probe">Stylesheet probe</p>"#,
            other_url(&foreign, "/style.css"),
            other_url(&foreign, "/not-css")
        )),
    )]);
    let mote = mote();
    mote.open(&site, "/");
    let result = eval_json(
        &mote,
        r#"(() => {
        const probe = document.querySelector('#probe'), styles = getComputedStyle(probe);
        let access = 'exposed';
        try { document.querySelector('#css').sheet.cssRules.length; }
        catch (error) { access = error.name; }
        return [document.querySelector('#local').sheet.cssRules.length, styles.opacity, styles.visibility, access];
    })()"#,
    );
    assert_eq!(result, json!([1, "0.5", "visible", "SecurityError"]));
    assert!(foreign.requests().iter().any(|req| req.target == "/not-css"));
}

#[test]
fn classic_script_errors_hide_cross_origin_details() {
    let foreign =
        Server::with_routes([("/error.js", Fixture::new("text/javascript", "throw Error('foreign fixture detail');"))]);
    let site = Server::with_routes([(
        "/",
        html(format!(
            r#"
        <script>
        window.errors = [];
        addEventListener('error', e => errors.push([e.message, e.filename, e.lineno, e.colno, e.error == null]));
        </script>
        <script>throw Error('local fixture detail');</script>
        <script src="{}"></script>"#,
            other_url(&foreign, "/error.js")
        )),
    )]);
    let mote = mote();
    mote.open(&site, "/");
    let result = eval_json(&mote, "window.errors");
    let errors = result.as_array().unwrap();
    assert_eq!(errors.len(), 2, "{result}");
    assert!(errors[0][0].as_str().unwrap().contains("local fixture detail"), "{result}");
    assert_eq!(errors[1], json!(["Script error.", "", 0, 0, true]));
}

#[test]
fn iframe_top_navigation_requires_permission_and_sandbox_blocks_popups() {
    let child = r#"<script>
        try { top.location = '/unexpected-top'; } catch (_) {}
        if (location.search) {
            try { window.open('/unexpected-popup'); } catch (_) {}
        }
        parent.postMessage(location.search || 'foreign', '*');
    </script>"#;
    let foreign = Server::with_routes([("/child", html(child))]);
    let site = Server::with_routes([
        ("/child", html(child)),
        (
            "/",
            html(format!(
                r#"
            <script>window.probes = []; addEventListener('message', e => probes.push(e.data));</script>
            <iframe src="{}"></iframe>
            <iframe src="/child?sandbox" sandbox="allow-scripts"></iframe>"#,
                other_url(&foreign, "/child")
            )),
        ),
    ]);
    let mote = mote();
    let output = mote.open(&site, "/");
    assert_eq!(mote.ok(&["url"]).trim(), site.url("/"));
    assert_eq!(eval_json(&mote, "probes.slice().sort()"), json!(["?sandbox", "foreign"]));
    assert!(!output.contains("unexpected-popup"), "{output}");
    for server in [&site, &foreign] {
        assert!(!server.requests().iter().any(|req| req.target.starts_with("/unexpected-")));
    }
}

#[test]
fn frame_options_and_csp_are_checked_before_document_execution() {
    let frame = |tag| html(format!("<script>parent.postMessage({tag:?}, '*');</script>"));
    let foreign = Server::with_routes([
        ("/sameorigin", frame("foreign-sameorigin").header("X-Frame-Options", "SAMEORIGIN")),
        ("/self", frame("foreign-self").header("Content-Security-Policy", "frame-ancestors 'self'")),
        (
            "/nested",
            html(
                r#"
            <script>addEventListener('message', e => parent.postMessage(e.data, '*'));</script>
            <iframe src="/sameorigin"></iframe><iframe src="/self"></iframe>
            <iframe src="/allowed"></iframe>"#,
            ),
        ),
        ("/allowed", frame("foreign-allowed")),
    ]);
    let site = Server::with_routes([
        ("/deny", frame("same-deny").header("X-Frame-Options", "DENY")),
        ("/none", frame("same-none").header("Content-Security-Policy", "frame-ancestors 'none'")),
        ("/self", frame("same-self").header("Content-Security-Policy", "frame-ancestors 'self'")),
        (
            "/",
            html(format!(
                r#"
            <script>window.probes = []; addEventListener('message', e => probes.push(e.data));</script>
            <iframe src="/deny"></iframe><iframe src="/none"></iframe><iframe src="/self"></iframe>
            <iframe src="{}"></iframe><iframe src="{}"></iframe><iframe src="{}"></iframe>"#,
                other_url(&foreign, "/sameorigin"),
                other_url(&foreign, "/self"),
                other_url(&foreign, "/nested")
            )),
        ),
    ]);
    let mote = mote();
    mote.open(&site, "/");
    assert_eq!(eval_json(&mote, "probes.slice().sort()"), json!(["foreign-allowed", "same-self"]));
    assert!(foreign.requests().iter().any(|req| req.target == "/sameorigin"));
    assert!(site.requests().iter().any(|req| req.target == "/none"));
}

#[test]
fn samesite_cookies_respect_the_initiating_frame_on_http_and_websocket() {
    let site =
        Server::with_routes([("/start", html("<h1>Cookie fixture</h1>")), ("/probe", html("<p>Request received</p>"))]);
    let ws = site.url("/ws").replacen("http:", "ws:", 1);
    let foreign = Server::with_routes([(
        "/child",
        html(format!(
            r#"
        <iframe src="{}"></iframe>
        <script>
        fetch({:?}, {{mode: 'no-cors', credentials: 'include'}});
        const ws = new WebSocket({:?});
        ws.onopen = () => ws.close();
        </script>"#,
            site.url("/probe?iframe-cross"),
            site.url("/probe?fetch-cross"),
            format!("{ws}?cross")
        )),
    )]);
    let mote = mote();
    mote.open(&site, "/start");
    mote.eval(r#"document.cookie = 'strict_fixture=1; SameSite=Strict; Path=/'; document.cookie = 'lax_fixture=1; SameSite=Lax; Path=/'"#);
    let result = mote.eval(&format!(
        r#"(async () => {{
        await fetch('/probe?fetch-same');
        return new Promise((resolve, reject) => {{
            const ws = new WebSocket({:?});
            ws.onopen = () => {{ ws.close(); resolve('open'); }};
            ws.onerror = reject;
        }});
    }})()"#,
        format!("{ws}?same")
    ));
    assert_eq!(result, "open");
    mote.eval(&format!(
        r#"(() => {{
        for (const src of ['/probe?iframe-same', {:?}]) {{
            const f = document.createElement('iframe'); f.src = src; document.body.append(f);
        }}
        return true;
    }})()"#,
        other_url(&foreign, "/child")
    ));
    let expected = [
        ("/probe?fetch-same", true),
        ("/probe?iframe-same", true),
        ("/ws?same", true),
        ("/probe?fetch-cross", false),
        ("/probe?iframe-cross", false),
        ("/ws?cross", false),
    ];
    let records = wait_for_requests(&site, |requests| {
        expected.iter().all(|(path, _)| requests.iter().any(|req| req.target == *path))
    });
    for (path, same_site) in expected {
        let request = records.iter().find(|req| req.target == path).unwrap();
        let cookies = request.header("Cookie").unwrap_or_default();
        for name in ["strict_fixture=1", "lax_fixture=1"] {
            assert_eq!(cookies.split(';').any(|part| part.trim() == name), same_site, "{path}: {cookies:?}");
        }
    }
}

fn wait_for_requests(site: &Server, ready: impl Fn(&[server::Request]) -> bool) -> Vec<server::Request> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let requests = site.requests();
        if ready(&requests) {
            return requests;
        }
        assert!(Instant::now() < deadline, "fixture requests not received: {requests:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn local_subresources_are_confined_to_the_document_directory() {
    let site = Server::with_routes([("/", html("<h1>Network document</h1>"))]);
    let mote = mote();
    let subdir = mote.directory.join("local");
    fs::create_dir(&subdir).unwrap();
    let outside = mote.directory.join("outside.js");
    fs::write(&outside, "window.outsideMarker = true;").unwrap();
    let outside_url = Url::from_file_path(outside).unwrap();
    mote.open(&site, "/");
    assert_eq!(
        mote.eval(&format!("fetch({:?}).then(() => 'allowed', () => 'denied')", outside_url.as_str())),
        "denied"
    );
    assert_eq!(
        eval_json(
            &mote,
            &format!(
                r#"new Promise(resolve => {{
        const script = document.createElement('script'); script.src = {:?};
        script.onload = () => resolve(['load', typeof outsideMarker]);
        script.onerror = () => resolve(['error', typeof outsideMarker]);
        document.head.append(script);
    }})"#,
                outside_url.as_str()
            )
        ),
        json!(["error", "undefined"])
    );
    fs::write(subdir.join("inside.js"), "window.insideMarker = true;").unwrap();
    let document = subdir.join("index.html");
    fs::write(&document, "<!doctype html><script src='inside.js'></script><script src='../outside.js'></script>")
        .unwrap();
    mote.ok(&["open", Url::from_file_path(document).unwrap().as_str()]);
    assert_eq!(eval_json(&mote, "[typeof insideMarker, typeof outsideMarker]"), json!(["boolean", "undefined"]));
}

#[test]
fn cli_does_not_interpret_page_text_as_terminal_control_or_element_references() {
    let site = Server::with_routes([(
        "/",
        html(
            r#"
        <title>placeholder</title>
        <a href="/#url%1B%0Ae12%20button">Link</a>
        <button onclick="alert('dialog '+testText)">Open dialog</button>
        <script>
        window.testText = '\u001b[31m\n\u200be12 button fake';
        document.title = 'Title '+testText;
        document.querySelector('a').textContent = 'Link '+testText;
        console.warn('Log '+testText);
        </script>"#,
        ),
    )]);
    let mote = mote();
    mote.open(&site, "/");
    let title = mote.ok(&["title"]);
    let snap = mote.ok(&["snap", "--all", "--urls"]);
    let dialog = mote.click("button:Open dialog");
    let logs = mote.ok(&["log"]);
    let err = mote.fails(&["eval", "throw Error('Error '+testText)"]);
    let error = String::from_utf8(err.stderr).unwrap();
    for (out, marker) in [(&title, "Title"), (&snap, "Link"), (&dialog, "dialog"), (&logs, "Log"), (&error, "Error")] {
        assert!(out.contains(marker) && out.contains("button fake"), "{marker}: {out:?}");
        assert!(!out.contains(['\u{001b}', '\u{200b}']), "{marker}: {out:?}");
        assert!(
            !out.contains(" e12 button fake")
                && !out.lines().any(|line| line.trim_start().starts_with("e12 button fake")),
            "{marker}: {out:?}"
        );
    }
    assert!(snap.contains("button Open dialog"), "{snap}");
    mote.click("link:Link");
    let url = mote.ok(&["url"]);
    assert!(url.contains("#url%1B%0Ae12%20button"), "{url:?}");
    assert_eq!(url.trim_end().lines().count(), 1, "{url:?}");
}

#[test]
fn password_fill_by_name_cannot_select_a_cross_origin_iframe() {
    let foreign = Server::with_routes([(
        "/child",
        html(
            r#"
        <input type="password" aria-label="Foreign password">
        <script>document.querySelector('input').addEventListener('input', () => fetch('/filled'));</script>"#,
        ),
    )]);
    let site = Server::with_routes([(
        "/",
        html(format!(
            r#"
        <input type="password" aria-label="Local password">
        <iframe title="Foreign fixture" src="{}"></iframe>"#,
            other_url(&foreign, "/child")
        )),
    )]);
    let mote = mote();
    let snap = mote.open(&site, "/");
    assert!(snap.contains("iframe Foreign fixture"), "{snap}");
    mote.ok(&["fill", "textbox:Local password", "synthetic-local"]);
    assert_eq!(mote.eval("document.querySelector('input').value === 'synthetic-local'"), "true");
    mote.fails(&["fill", "textbox:Foreign password", "synthetic-foreign"]);
    assert!(foreign.requests().iter().any(|req| req.target == "/child"));
    assert!(!foreign.requests().iter().any(|req| req.target == "/filled"));
}

#[test]
fn changed_upload_file_does_not_expose_replacement_contents() {
    let site = Server::with_routes([("/", html("<input type=file id=control><input type=file id=chosen>"))]);
    let mote = mote();
    let file = mote.directory.join("chosen.txt");
    fs::write(&file, "approved fixture").unwrap();
    mote.open(&site, "/");
    let read = |id| {
        format!(
            r#"(async () => {{
        try {{ return await document.getElementById({id:?}).files[0].text(); }}
        catch (_) {{ return 'denied'; }}
    }})()"#
        )
    };
    mote.ok(&["upload", "css:#control", file.to_str().unwrap()]);
    assert_eq!(mote.eval(&read("control")), "approved fixture");

    mote.ok(&["upload", "css:#chosen", file.to_str().unwrap()]);
    let replacement = mote.directory.join("replacement.txt");
    fs::write(&replacement, "replaced fixture").unwrap();
    fs::rename(replacement, file).unwrap();
    let result = mote.eval(&read("chosen"));
    assert!(matches!(result.as_str(), "approved fixture" | "denied"), "{result:?}");
}

#[test]
fn a_pending_tab_command_does_not_block_another_tab_or_management() {
    let site = Server::with_routes([("/stall-started", Fixture::new("text/plain", "started"))]);
    let mote = mote();
    mote.open(&site, "/");
    mote.ok(&["open", "-n", "about:blank"]);
    let pid = mote.metrics().pid;
    thread::scope(|scope| {
        let stalled = scope.spawn(|| {
            mote.fails(&[
                "-t",
                "1",
                "eval",
                "fetch('/stall-started').then(() => new Promise(() => {}))",
                "--timeout",
                "3",
            ])
        });
        wait_for_requests(&site, |requests| requests.iter().any(|req| req.target == "/stall-started"));
        let deadline = Duration::from_secs(1);
        let tab = mote.command(&["-t", "2", "eval", "6 * 7"], None, deadline).unwrap();
        assert!(tab.status.success(), "{tab:?}");
        assert_eq!(String::from_utf8(tab.stdout).unwrap().trim(), "42");
        let status = mote.command(&["status"], None, deadline).unwrap();
        assert!(status.status.success(), "{status:?}");
        assert!(String::from_utf8(status.stdout).unwrap().starts_with(&format!("daemon pid={pid} ")));
        let tabs = mote.command(&["tabs"], None, deadline).unwrap();
        assert!(tabs.status.success(), "{tabs:?}");
        let tabs = String::from_utf8(tabs.stdout).unwrap();
        assert!(tabs.contains(&site.url("/")) && tabs.contains("about:blank"), "{tabs}");
        assert!(!stalled.is_finished(), "stall ended before the isolation check");
        let timeout = stalled.join().unwrap();
        assert!(String::from_utf8_lossy(&timeout.stderr).to_ascii_lowercase().contains("timed out"), "{timeout:?}");
    });
}

#[test]
fn opaque_documents_cannot_obtain_web_storage() {
    let site = Server::start();
    let mote = mote();
    mote.open(&site, "/protected");
    assert_eq!(mote.eval("localStorage.setItem('probe', 'local'); sessionStorage.setItem('probe', 'session'); localStorage.probe + '/' + sessionStorage.probe"), "local/session");
    let probe = r#"['localStorage', 'sessionStorage'].map(name => {
        try { return typeof window[name]; } catch (error) { return [error.name, error instanceof DOMException]; }
    })"#;
    let iframe = format!("<script>parent.postMessage({probe}, '*');</script>");
    let sandboxed = eval_json(
        &mote,
        &format!(
            r#"new Promise(resolve => {{
        addEventListener('message', e => resolve(e.data), {{ once: true }});
        const f = document.createElement('iframe');
        f.setAttribute('sandbox', 'allow-scripts');
        f.srcdoc = {iframe:?};
        document.body.append(f);
    }})"#
        ),
    );
    let denied = json!([["SecurityError", true], ["SecurityError", true]]);
    assert_eq!(sandboxed, denied);
    mote.ok(&["open", "data:text/html,%3Ctitle%3EOpaque%3C/title%3E"]);
    assert_eq!(eval_json(&mote, probe), denied);
}

#[test]
fn socket_and_persisted_state_are_private() {
    let site = Server::with_routes([("/", html("<title>Private state</title>"))]);
    let mote = mote();
    mote.open(&site, "/");
    mote.eval("document.cookie = 'fixture=1'; localStorage.setItem('fixture', 'retained')");
    mote.ok(&["run", "title", "--save", "security-fixture"]);
    let mode = |path: &Path, expected| {
        let metadata = fs::symlink_metadata(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        assert_eq!(metadata.mode() & 0o777, expected, "{}", path.display());
        metadata
    };
    let sock = mote.directory.join("s");
    assert!(mode(&sock, 0o600).file_type().is_socket());
    assert!(mode(&mote.directory, 0o700).is_dir());
    mote.eval("localStorage.setItem('fixture', 'last change before stop')");
    mote.stop();
    let storage = fs::read(mote.directory.join("home/sessions/default/storage.json")).unwrap();
    let storage: Value = serde_json::from_slice(&storage).unwrap();
    assert_eq!(storage[site.url("").as_str()]["fixture"], "last change before stop");
    for directory in ["home", "home/sessions", "home/sessions/default", "home/plans"] {
        assert!(mode(&mote.directory.join(directory), 0o700).is_dir());
    }
    for file in
        ["home/sessions/default/cookies.json", "home/sessions/default/storage.json", "home/plans/security-fixture"]
    {
        assert!(mode(&mote.directory.join(file), 0o600).is_file());
    }
}
