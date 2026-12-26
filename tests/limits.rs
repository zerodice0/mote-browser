#[allow(dead_code)]
mod server;
mod support;

use server::{Fixture, Server};
use std::time::{Duration, Instant};
use support::Mote;

#[test]
fn foreign_frame_cannot_observe_private_dom_state_through_builtins() {
    let child = Server::with_routes([(
        "/child",
        Fixture::new(
            "text/html",
            r#"
        <!doctype html><main id="root"></main>
        <script>
        (() => {
            'use strict';
            const define = Object.defineProperty, descriptor = Object.getOwnPropertyDescriptor, apply = Reflect.apply;
            const globals = {array: Array.prototype, map: Map.prototype, object: Object.prototype,
                             function: Function.prototype, promise: Promise.prototype};
            const send = parent.postMessage.bind(parent);
            const reported = Object.create(null);
            const hooks = {
                array: ['push','pop','slice','splice','map','filter','find','forEach','sort',Symbol.iterator],
                map: ['get','set','has','delete','values',Symbol.iterator],
                object: ['hasOwnProperty','propertyIsEnumerable','toString','valueOf'],
                function: ['call','apply','bind'],
                promise: ['then','catch','finally'],
            };
            const reports = [];
            const allowed = new WeakSet();
            const known = WeakSet.prototype.has.bind(allowed);
            let armed = false, count = 0, stackFrames = 0, phase = 'control';
            const record = label => {
                if (!reported[label] && reports.length < 40) {
                    reported[label] = true;
                    reports[reports.length] = label;
                }
            };
            const note = (group, name, self, args) => {
                ++count;
                const privateValue = v => v !== null && (typeof v === 'object' || typeof v === 'function') && !known(v);
                if (reports.length < 40 && (privateValue(self) || apply(Array.prototype.some, args, [privateValue]))) {
                    const prepare = Error.prepareStackTrace;
                    armed = false;
                    try {
                        Error.prepareStackTrace = undefined;
                        const site = String(new Error().stack).slice(0, 480);
                        record(phase + ':' + group + '.' + String(name) + '\n' + site);
                    } finally {
                        Error.prepareStackTrace = prepare;
                        armed = true;
                    }
                }
            };
            for (const group in hooks) {
                const target = globals[group], names = hooks[group];
                for (let i = 0; i < names.length; i++) {
                    const name = names[i], d = descriptor(target, name);
                    if (!d || typeof d.value !== 'function') continue;
                    const original = d.value;
                    d.value = function (...args) {
                        if (armed) note(group, name, this, args);
                        return apply(original, this, args);
                    };
                    define(target, name, d);
                }
            }
            const root = document.getElementById('root');
            const button = document.createElement('button');
            const check = () => {
                Error.prepareStackTrace = (_, frames) => {
                    stackFrames += frames.length;
                    for (let i = 0; i < frames.length; i++) {
                        const frame = frames[i], fn = frame.getFunction(), self = frame.getThis();
                        if ((fn !== undefined && !known(fn)) || (self !== undefined && !known(self))) {
                            record(phase + ':CallSite');
                        }
                    }
                    return 'checked';
                };
                void new Error().stack;
            };
            allowed.add(check);
            button.addEventListener('click', check);
            const control = [];
            allowed.add(control);
            armed = true;
            control.push(0);
            const controlWorked = count === 1;
            count = 0;
            let dom = false, blocked = false;
            try {
                phase = 'append';
                root.append(button);
                button.id = 'test-button';
                phase = 'classList';
                button.classList.add('local');
                phase = 'dataset';
                button.dataset.status = 'child';
                phase = 'style';
                button.style.setProperty('display', 'block');
                phase = 'innerHTML';
                button.innerHTML = '<span>local child text</span>';
                phase = 'clone';
                const clone = button.cloneNode(true);
                clone.id = 'cloned';
                root.append(clone);
                phase = 'range';
                const range = document.createRange();
                range.selectNodeContents(button);
                phase = 'parse';
                const parsed = new DOMParser().parseFromString('<main><i>local</i></main>', 'text/html');
                phase = 'shadow';
                const slot = document.createElement('slot');
                document.createElement('div').attachShadow({mode:'open'}).append(slot);
                phase = 'observe';
                const observer = new MutationObserver(() => {});
                observer.observe(root, {subtree:true, childList:true, attributes:true});
                button.toggleAttribute('disabled');
                const observed = observer.takeRecords().length === 1;
                observer.disconnect();
                phase = 'dispatch';
                button.dispatchEvent(new Event('click'));
                phase = 'select';
                dom = root.querySelectorAll('button[data-status]').length === 2 &&
                      button.matches('.local') && button.closest('main') === root &&
                      range.toString() === 'local child text' && parsed.querySelector('i').textContent === 'local' &&
                      observed;
                phase = 'parent';
                try { blocked = parent.document == null; }
                catch (e) { blocked = e.name === 'SecurityError'; }
            } catch (e) {
                reports[reports.length] = e.name + ': ' + e.message;
            } finally {
                armed = false;
                Error.prepareStackTrace = undefined;
            }
            send({kind:'limits-isolation', dom, blocked, controlWorked, stackFrames, reports}, '*');
        })();
        </script>
    "#,
        ),
    )]);
    let parent = Server::with_routes([(
        "/parent",
        Fixture::new(
            "text/html",
            format!(
                r#"
        <!doctype html><p>parent-only fixture text</p><script>
        addEventListener('message', e => {{
            if (e.data?.kind === 'limits-isolation') {{
                globalThis.isolationResult = JSON.stringify(e.data);
                globalThis.isolationOrigin = e.origin;
                document.body.append('isolation-finished');
            }}
        }});
        </script><iframe src="{}"></iframe>
    "#,
                child.url("/child")
            ),
        ),
    )]);
    let mote = Mote::new();
    mote.open(&parent, "/parent");
    mote.ok(&["wait", "isolation-finished", "--timeout", "4"]);
    assert_eq!(mote.eval("globalThis.isolationOrigin"), child.url(""));
    assert_eq!(mote.eval("document.querySelector('p').textContent"), "parent-only fixture text");
    let report: serde_json::Value = serde_json::from_str(&mote.eval("globalThis.isolationResult")).unwrap();
    assert_eq!(report["dom"], true, "DOM probes failed: {report}");
    assert_eq!(report["controlWorked"], true, "the prototype wrappers were not exercised: {report}");
    assert!(report["stackFrames"].as_u64().is_some_and(|n| n > 0), "no CallSites checked: {report}");
    assert_eq!(report["blocked"], true, "foreign parent document was accessible: {report}");
    assert_eq!(
        report["reports"],
        serde_json::json!([]),
        "unrecognized object or function crossed a builtin boundary: {report}"
    );
    assert_eq!(mote.eval("document.querySelector('iframe').contentDocument === null"), "true");
}

#[test]
fn tab_storage_limits_do_not_take_down_the_daemon_or_another_tab() {
    const MIB: u64 = 1024 * 1024;
    // DOM data (128 MiB), blob/download data (128 MiB), and messages (64 MiB) coexist.
    // Add 96 MiB for VM, DOM bookkeeping, serialization scratch, and allocator overhead.
    const TAB_PEAK_ALLOWANCE: u64 = (128 + 128 + 64 + 96) * MIB;
    let started = Instant::now();
    let mote = Mote::new();
    mote.ok(&["open", "data:text/html,<title>control</title><p>untouched</p>"]);
    mote.ok(&["open", "about:blank", "-n"]);
    let before = mote.metrics();
    let baseline = peak_bytes(before.pid);
    let result = mote.ok(&[
        "-t",
        "2",
        "eval",
        r#"
        (() => {
            const size = 4 * 1024 * 1024;
            const root = document.createElement('section');
            root.textContent = 'x'.repeat(size);
            document.body.append(root);
            const fill = operation => {
                for (let count = 0; count < 40; count++) {
                    try { operation(); }
                    catch (e) { return {count, name:e.name, message:e.message}; }
                }
                return {count:40};
            };
            const dom = fill(() => document.body.append(root.cloneNode(true)));
            const data = new Uint8Array(size).fill(17);
            const blob = new Blob([data]);
            const blobs = fill(() => URL.createObjectURL(blob));
            const messages = fill(() => postMessage(data.buffer, '*'));
            return JSON.stringify({dom, blobs, messages});
        })()
    "#,
        "--timeout",
        "8",
    ]);
    let result: serde_json::Value = serde_json::from_str(result.trim()).unwrap();
    assert_eq!(result["dom"]["name"], "RangeError", "DOM did not reject the clone at its storage limit: {result}");
    assert!(result["dom"]["count"].as_u64().is_some_and(|n| (29..=31).contains(&n)), "DOM saturation count: {result}");
    assert_eq!(result["blobs"]["message"], "Blob and download quota exceeded", "blob limit: {result}");
    assert_eq!(result["blobs"]["count"], 32, "blob saturation count: {result}");
    assert_eq!(result["messages"]["message"], "Message queue limit exceeded", "postMessage limit: {result}");
    assert!(
        result["messages"]["count"].as_u64().is_some_and(|n| (15..=16).contains(&n)),
        "message saturation count: {result}"
    );
    assert_eq!(
        mote.ok(&["-t", "1", "eval", "document.title + ':' + document.querySelector('p').textContent"]).trim(),
        "control:untouched"
    );
    assert_eq!(mote.ok(&["-t", "2", "eval", "document.body.firstElementChild.localName"]).trim(), "section");
    mote.ok(&["-t", "2", "open", "about:blank"]);
    let node_limit = mote.ok(&[
        "-t",
        "2",
        "eval",
        r#"
        (() => {
            const fragment = document.createDocumentFragment(), retained = [];
            for (let i = 0; i < 4096; i++) fragment.appendChild(document.createTextNode(''));
            for (let count = 0; count < 550; count++) {
                try { retained.push(fragment.cloneNode(true)); }
                catch (e) { return e.name + ':' + count + ':' + fragment.childNodes.length; }
            }
            return 'unlimited';
        })()
    "#,
        "--timeout",
        "8",
    ]);
    assert_eq!(node_limit.trim(), "RangeError:487:4096", "DOM node cap: {node_limit}");
    assert_eq!(mote.ok(&["-t", "1", "eval", "document.title"]).trim(), "control");
    assert_eq!(mote.metrics().pid, before.pid, "daemon restarted under tab load");
    let peak = peak_bytes(before.pid);
    eprintln!(
        "limit workload: baseline={} KiB peak={} KiB delta={} KiB elapsed={:?}; {result}; nodes={}",
        baseline / 1024,
        peak / 1024,
        peak.saturating_sub(baseline) / 1024,
        started.elapsed(),
        node_limit.trim()
    );
    assert!(
        baseline > 0 && peak > baseline && peak - baseline <= TAB_PEAK_ALLOWANCE,
        "resident peak {peak}, baseline {baseline}"
    );
    assert!(started.elapsed() < Duration::from_secs(20), "tab limit workload took {:?}", started.elapsed());
}

#[cfg(target_os = "linux")]
fn peak_bytes(pid: u64) -> u64 {
    let stats = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kb: u64 = stats
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .unwrap()
        .split_ascii_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    kb * 1024
}

#[cfg(target_os = "macos")]
fn peak_bytes(pid: u64) -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::uninit();
    assert_eq!(
        unsafe { libc::proc_pid_rusage(pid as libc::pid_t, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) },
        0
    );
    unsafe { usage.assume_init().ri_lifetime_max_phys_footprint }
}
