use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{self, BufReader, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use crate::{
    agent::{Step, plan},
    daemon,
    proto::{self, Req, Resp},
};

const STARTUP: Duration = Duration::from_secs(5);

pub fn main() -> ExitCode {
    let code = match env::args_os()
        .skip(1)
        .map(|arg| arg.into_string().map_err(|_| (2, "arguments must be UTF-8".into())))
        .collect::<Result<Vec<_>, (u8, String)>>()
        .and_then(|args| {
            if args.first().is_some_and(|arg| arg == "__daemon") {
                daemon_entry(&args[1..]).map_err(|err| (3, err.to_string()))
            } else {
                command(args)
            }
        }) {
        Ok(code) => code,
        Err((code, reason)) => {
            let _ = writeln!(io::stderr().lock(), "mote: {reason}");
            code
        }
    };
    ExitCode::from(code)
}

fn daemon_entry(args: &[String]) -> io::Result<u8> {
    let ready = match args {
        [] => None,
        [text] => {
            let fd = text
                .parse::<libc::c_int>()
                .ok()
                .filter(|fd| *fd >= 3)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid readiness descriptor"))?;
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
                return Err(io::Error::last_os_error());
            }
            Some(unsafe { File::from_raw_fd(fd) })
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "unexpected daemon arguments")),
    };
    daemon::run(ready).map(|()| 0)
}

fn command(args: Vec<String>) -> Result<u8, (u8, String)> {
    let (options, mut args) = global_options(args).map_err(|err| (2, err))?;
    if let [arg] = args.as_mut_slice()
        && matches!(arg.as_str(), "--help" | "--version")
    {
        arg.drain(..2);
    }
    let mut step = plan::step_from_args(&args).map_err(|err| (2, err))?;
    if !known_command(&step.cmd) {
        return Err((2, unknown(&step.cmd)));
    }
    if let Some(result) = local_command(&step) {
        return Ok(print_response(result.into()));
    }
    let start_daemon = !matches!(step.cmd.as_str(), "stop" | "status");
    if !start_daemon && !step.args.is_empty() {
        return Ok(print_response(Resp::from(Err(format!("Usage: mote {}", step.cmd)))));
    }
    let mut vars = BTreeMap::new();
    if step.cmd == "run" {
        run_variables(&mut step, &mut vars).map_err(|err| (2, err))?;
    }
    let stdin = command_input(&mut step, &mut vars, options.input, read_stdin).map_err(|err| (2, err))?;
    let handoff = step.cmd == "handoff";
    let request = Req {
        session: options.session,
        tab: options.tab,
        quiet: options.quiet,
        step,
        vars,
        stdin,
        cwd: env::current_dir().map_err(|err| (2, format!("cannot read working directory: {err}")))?,
    };
    let wire = proto::encode_request(request).map_err(|err| (2, err.to_string()))?;
    let socket = proto::socket_path().map_err(|err| (3, err.to_string()))?;
    let response =
        exchange(&socket, &wire, start_daemon).map_err(|err| (3, format!("daemon at {}: {err}", socket.display())))?;
    let Some((response, restarted)) = response else {
        let _ = writeln!(io::stdout().lock(), "not running");
        return Ok(0);
    };
    if restarted {
        let _ = writeln!(io::stderr().lock(), "mote: daemon restarted after too many unresponsive tabs");
    }
    if handoff
        && response.ok
        && let Some((plan, notes)) = response.out.split_once('\n')
    {
        // stdout stays JSON that can be piped on.
        write_lines(io::stdout().lock(), plan);
        write_lines(io::stderr().lock(), notes);
        return Ok(0);
    }
    Ok(print_response(response))
}

fn write_lines(mut to: impl Write, out: &str) {
    let _ = to.write_all(out.as_bytes());
    if !out.is_empty() && !out.ends_with('\n') {
        let _ = to.write_all(b"\n");
    }
}

fn print_response(response: Resp) -> u8 {
    if response.ok {
        write_lines(io::stdout().lock(), &response.out);
        return 0;
    }
    write_lines(io::stderr().lock(), &response.out);
    if response.out.starts_with("Usage:") || response.out.starts_with("--") { 2 } else { 1 }
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    session: String,
    tab: Option<u32>,
    quiet: bool,
    input: Inputs,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Inputs {
    fill: Option<Source>,
    variables: BTreeMap<String, Source>,
}

#[derive(Debug, PartialEq, Eq)]
enum Source {
    Stdin,
    File(PathBuf),
}

impl Source {
    fn read(self, read_stdin: &mut impl FnMut() -> io::Result<String>) -> Result<String, String> {
        match self {
            Self::Stdin => read_stdin().map_err(|err| format!("read stdin: {err}")),
            Self::File(path) => File::open(path).and_then(read_input).map_err(|err| format!("read input file: {err}")),
        }
    }
}

fn global_options(args: Vec<String>) -> Result<(Options, Vec<String>), String> {
    let mut options = Options { session: "default".into(), tab: None, quiet: false, input: Inputs::default() };
    let mut command_args = Vec::<String>::with_capacity(args.len());
    let mut command = None::<usize>;
    let mut positional = 0;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--" {
            command_args.push(arg);
            command_args.extend(args);
            break;
        }
        let (name, inline) = arg.split_once('=').map_or((arg.as_str(), None), |(name, value)| (name, Some(value)));
        match (name, inline) {
            ("-q", None) => {
                options.quiet = true;
                continue;
            }
            ("-s" | "-t", _) => {
                let value = match inline {
                    Some(value) => value.to_owned(),
                    None => args.next().ok_or_else(|| format!("{name} needs a value"))?,
                };
                if name == "-s" {
                    if !proto::valid_name(&value) {
                        return Err("invalid session name; use 1–64 letters, digits, dots, underscores or hyphens, without a leading dot".into());
                    }
                    options.session = value;
                } else {
                    options.tab = Some(tab_number(&value).ok_or("-t needs a positive tab number")?);
                }
                continue;
            }
            _ => (),
        }
        match (command.map(|index| command_args[index].as_str()), arg.as_str()) {
            (Some("fill"), "--stdin" | "--from-file") => {
                if options.input.fill.is_some() {
                    return Err("fill accepts only one input source".into());
                }
                options.input.fill = Some(if arg == "--stdin" {
                    Source::Stdin
                } else {
                    Source::File(
                        args.next().filter(|path| !path.is_empty()).ok_or("--from-file requires a path")?.into(),
                    )
                });
                continue;
            }
            (Some("run"), "--var-stdin" | "--var-file") => {
                let spec = args.next().ok_or(if arg == "--var-stdin" {
                    "--var-stdin requires a variable name"
                } else {
                    "--var-file requires NAME=PATH"
                })?;
                let (name, source) = if arg == "--var-stdin" {
                    (spec.as_str(), Source::Stdin)
                } else {
                    let (name, path) = spec
                        .split_once('=')
                        .filter(|(_, path)| !path.is_empty())
                        .ok_or("--var-file requires NAME=PATH")?;
                    (name, Source::File(path.into()))
                };
                if !variable_name(name) {
                    return Err("invalid run variable name".into());
                }
                if options.input.variables.insert(name.into(), source).is_some() {
                    return Err("a run variable cannot use more than one input source".into());
                }
                continue;
            }
            _ => (),
        }
        let raw = command.is_some_and(|index| match command_args[index].as_str() {
            "eval" => positional == 0,
            "fill" | "type" => positional == 1,
            _ => false,
        });
        let flag = (!raw)
            .then(|| {
                name.strip_prefix("--").or_else(|| match name {
                    "-n" | "-o" => Some(&name[1..]),
                    _ => None,
                })
            })
            .flatten();
        if let Some(flag) = flag {
            let needs_value =
                inline.is_none() && matches!(flag, "max" | "from" | "in" | "find" | "timeout" | "wait" | "o" | "save");
            command_args.push(arg);
            if needs_value && let Some(value) = args.next() {
                command_args.push(value);
            }
        } else {
            if command.is_none() {
                command = Some(command_args.len());
            } else {
                positional += 1;
            }
            command_args.push(arg);
        }
    }
    Ok((options, command_args))
}

pub(crate) fn tab_number(text: &str) -> Option<u32> {
    text.parse::<u32>().ok().filter(|&tab| tab != 0)
}

pub(crate) fn run_variables(step: &mut Step, vars: &mut BTreeMap<String, String>) -> Result<(), String> {
    if step.args.is_empty() {
        return Err("Usage: mote run <plan|@name|-> [name=value ...] [--save name]".into());
    }
    for arg in step.args.drain(1..) {
        let (name, value) = arg.split_once('=').ok_or("Usage: mote run <plan|@name|-> [name=value ...]")?;
        if !variable_name(name) {
            return Err("Usage: mote run <plan|@name|-> [name=value ...]\nInvalid variable name".into());
        }
        vars.insert(name.into(), value.into());
    }
    Ok(())
}

fn variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|byte| byte == b'_' || byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

fn command_input(
    step: &mut Step,
    vars: &mut BTreeMap<String, String>,
    inputs: Inputs,
    mut read_stdin: impl FnMut() -> io::Result<String>,
) -> Result<Option<String>, String> {
    let source_stdin = matches!(step.cmd.as_str(), "run" | "eval") && step.args.as_slice() == ["-"];
    let readers = usize::from(source_stdin)
        + usize::from(inputs.fill == Some(Source::Stdin))
        + inputs.variables.values().filter(|source| **source == Source::Stdin).count();
    if readers > 1 {
        return Err("stdin may be used for only one script, plan, or value per command".into());
    }
    if inputs.variables.keys().any(|name| vars.contains_key(name)) {
        return Err("a run variable cannot have both a literal and an input source".into());
    }
    if let Some(source) = inputs.fill {
        if step.args.len() != 1 {
            return Err("fill needs one target and one text or input source".into());
        }
        step.args.push(source.read(&mut read_stdin)?);
    }
    for (name, source) in inputs.variables {
        vars.insert(name, source.read(&mut read_stdin)?);
    }
    if source_stdin { Source::Stdin.read(&mut read_stdin).map(Some) } else { Ok(None) }
}

fn read_stdin() -> io::Result<String> {
    read_input(io::stdin().lock())
}

fn read_input(input: impl Read) -> io::Result<String> {
    let mut bytes = Vec::new();
    input.take((proto::MAX_REQUEST + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > proto::MAX_REQUEST {
        return Err(io::Error::other("input exceeds the 32 MiB request limit"));
    }
    String::from_utf8(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "input must be UTF-8"))
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    proto::socket_dir(path, false)?;
    proto::check_socket(path)?;
    let stream = UnixStream::connect(path)?;
    proto::authenticate(&stream)?;
    Ok(stream)
}

fn retryable(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
}

fn exchange(path: &Path, wire: &[u8], start_daemon: bool) -> io::Result<Option<(Resp, bool)>> {
    for _ in 0..2 {
        let mut stream = match connect(path) {
            Ok(stream) => stream,
            Err(err) if retryable(&err) && start_daemon => ensure_daemon(path)?,
            Err(err) if retryable(&err) => return Ok(None),
            Err(err) => return Err(err),
        };
        stream.write_all(wire)?;
        if let Some(response) = proto::read_response(BufReader::new(stream))? {
            return Ok(Some(response));
        }
    }
    Err(io::Error::other("daemon protocol version did not change after restart"))
}

fn ensure_daemon(path: &Path) -> io::Result<UnixStream> {
    let deadline = Instant::now() + STARTUP;
    let dir = proto::socket_dir(path, true)?;
    let mut name = path.file_name().expect("validated socket path").to_os_string();
    name.push(".start.lock");
    let _start = start_lock(dir.join(name), deadline)?;
    match connect(path) {
        Ok(stream) => return Ok(stream),
        Err(err) if retryable(&err) => (),
        Err(err) => return Err(err),
    }
    match launch(path, deadline) {
        Ok(()) => connect(path),
        Err(launch_error) => connect(path).map_err(|_| launch_error),
    }
}

fn start_lock(path: PathBuf, deadline: Instant) -> io::Result<File> {
    match proto::lock_file(&path, true) {
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
            let (tx, rx) = mpsc::channel();
            thread::Builder::new().stack_size(256 * 1024).spawn(move || {
                let _ = tx.send(proto::lock_file(&path, false));
            })?;
            rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_| startup_timeout())?
        }
        other => other,
    }
}

fn launch(path: &Path, deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(startup_timeout());
    }
    let (mut ready, ready_write) = io::pipe()?;
    let fd = ready_write.as_raw_fd();
    let mut command = Command::new(env::current_exe()?);
    command
        .args(["__daemon", &fd.to_string()])
        .env("MOTE_SOCKET", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    drop(ready_write);
    let result = wait_ready(&mut ready, deadline);
    if result.as_ref().is_err_and(|err| err.kind() == io::ErrorKind::TimedOut) {
        let _ = child.kill();
    }
    result
}

fn wait_ready(pipe: &mut (impl Read + AsRawFd), deadline: Instant) -> io::Result<()> {
    let mut descriptor = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(startup_timeout());
        }
        let ms = remaining.as_millis().saturating_add(1).min(libc::c_int::MAX as u128) as libc::c_int;
        match unsafe { libc::poll(&mut descriptor, 1, ms) } {
            0 => return Err(startup_timeout()),
            -1 => {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err);
                }
            }
            _ => break,
        }
    }
    let mut first = [0];
    match pipe.read_exact(&mut first) {
        Ok(()) if first[0] == b'R' => Ok(()),
        Ok(()) if first[0] == b'E' => {
            let mut reason = String::new();
            pipe.take(8192).read_to_string(&mut reason)?;
            Err(io::Error::other(reason))
        }
        Ok(()) | Err(_) => Err(io::Error::other("daemon exited before it was ready")),
    }
}

fn startup_timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "daemon did not become ready within 5 seconds")
}

const HELP: &str = "mote [-s session] [-t tab] [-q] <command> [arguments]\n\
\n\
Navigate: open [-n]  back  forward  reload\n\
Inspect:  snap  read  find  get  url  title\n\
Act:      click  dblclick  hover  focus  fill  type  select  upload\n\
          check  uncheck  submit  press  scroll\n\
Wait:     wait  expect\n\
Script:   eval  run  plans  handoff\n\
Manage:   tabs  sessions  close  stop  status  cookies  clear\n\
Diagnose: log  requests  save\n\
\n\
Use mote help <command> for syntax, or mote guide for the agent workflow.\n";

const GUIDE: &str = "mote is a browser for shell agents. It runs DOM and JavaScript but draws no pixels.\n\
Start with `mote open URL`, or `mote open URL -n` for a new tab.\n\
Use `-s NAME` for a separate cookie/storage session and `-t N` for a tab.\n\
\n\
Snapshot: the first line is URL and title. `#` marks headings.\n\
`e7 button Save` gives you a reference, role and accessible name.\n\
Indented rows are inside the preceding group. `=...`, `[x]`, and `(disabled)` show state.\n\
Start targets with a reference (`e7`), role/name (`button:Save`),\n\
text (`text:Welcome`) or a selector (`css:form input`). Quote shell arguments.\n\
An unprefixed target matches its name, label, placeholder or visible text.\n\
For duplicate names, use a reference or an ordinal such as `button:Save#2`.\n\
After an action, `+`, `~`, and `-` mark added, changed and removed rows.\n\
A navigation or large change sends a new snapshot. `-q` hides action details.\n\
References are tab-local and stop resolving when their nodes disappear.\n\
\n\
1. Prefer one `run` once you know the steps:\n\
   mote run 'fill textbox:Email $email; click button:Next; wait url:/verify' email=a@example.test\n\
   Only the last step's output is returned. On failure, use its step number and snapshot.\n\
   Separate steps with semicolons or newlines; `mote run -` reads stdin.\n\
   Add `--save login` to keep the source, not the variable values.\n\
   Reuse with `mote run @login email=b@example.test`; list with `mote plans`.\n\
   Keep secrets out of argv: `--var-file password=PATH`, `--var-stdin password`, or `mote fill e7 --stdin`.\n\
2. Use a single command to inspect or recover: `snap`, `find TEXT`, `get e7 value`.\n\
3. For more prose, use `mote read --find TEXT` before asking for the full document.\n\
   Use `--max N` and follow `--from N` hints to page long output.\n\
\n\
No screenshots, rendered geometry, images, fonts or media.\n\
If you need a screen, or the user's own Chrome login, start in a Chrome tool instead.\n\
If you find that out midway, `mote handoff` prints a plan that repeats your steps in Chrome.\n\
Use `mote help COMMAND` for flags and syntax.\n";

macro_rules! timed_command {
    ($name:literal, $usage:literal, $description:literal $(,)?) => {
        (
            $name,
            concat!($usage, " [--wait text] [--timeout seconds]"),
            concat!($description, "\n--wait waits for visible text after the command; --timeout sets the time limit."),
        )
    };
}

const COMMANDS: &[(&str, &str, &str)] = &[
    timed_command!(
        "open",
        "open <url> [-n [--popup=N]]",
        "Navigate and show the snapshot. -n opens a new tab. Use --popup=N with -n to open a reported popup."
    ),
    ("snap", "snap [--all --urls --max N --from N --in target]", "Show accessible controls, headings and state."),
    ("read", "read [--max N --from N --find text --in target --links]", "Read document prose as Markdown."),
    ("find", "find <text>", "List matching nodes and their references."),
    timed_command!(
        "click",
        "click <target> [--dismiss]",
        "Click a visible, enabled control. --dismiss cancels confirm, prompt and beforeunload dialogs during the action.",
    ),
    timed_command!("dblclick", "dblclick <target>", "Double-click a visible control."),
    timed_command!("hover", "hover <target>", "Move the simulated pointer to a target."),
    timed_command!("focus", "focus <target>", "Give a target keyboard focus."),
    timed_command!("check", "check <target>", "Turn on a checkbox or radio control."),
    timed_command!("uncheck", "uncheck <target>", "Turn off a checkbox."),
    timed_command!("submit", "submit <target>", "Submit a form through its target."),
    (
        "fill",
        "fill [--wait text] [--timeout seconds] <target> <text|--stdin|--from-file path>",
        "Replace text. Only explicit options read a file or stdin. Use -- before a literal option.\n\
         --wait waits for visible text after the command; --timeout sets the time limit.",
    ),
    timed_command!("type", "type <target> <text>", "Send text as a sequence of keystrokes."),
    timed_command!("select", "select <target> <value...>", "Select options by value or visible text."),
    timed_command!(
        "upload",
        "upload <target> <file...>",
        "Set files on an input; read relative paths from the caller's directory."
    ),
    timed_command!("press", "press <key> [target]", "Send a key such as Enter or Control+a."),
    timed_command!(
        "scroll",
        "scroll [target]",
        "Scroll a target into view or advance one simulated viewport, triggering scroll and intersection observers.",
    ),
    (
        "wait",
        "wait <condition> [--timeout seconds]",
        "Wait for text, url:PART, css:SELECTOR, gone:TARGET, idle, or a duration such as 1500ms.",
    ),
    ("expect", "expect <condition>", "Check text, url:PART, css:SELECTOR or gone:TARGET without waiting."),
    ("get", "get <target> [text|value|html|attribute]", "Read a single value from a node."),
    ("url", "url", "Print the current URL."),
    ("title", "title", "Print the document title."),
    ("eval", "eval <js|-> [--timeout seconds]", "Evaluate JavaScript and print the result; - reads stdin."),
    timed_command!("back", "back", "Go back in history."),
    timed_command!("forward", "forward", "Go forward in history."),
    timed_command!("reload", "reload", "Reload the current page."),
    (
        "run",
        "run <plan|@name|-> [name=value ...] [--save name]",
        "Run steps, returning only the last output.\nRead a variable with --var-stdin NAME or --var-file NAME=PATH.",
    ),
    (
        "handoff",
        "handoff",
        "Print the actions made since the page loaded as JSON for browser_run of a11y-autopilot,\n\
         which repeats them in a new Chrome tab: mote handoff | mcp-a11y_autopilot browser run -\n\
         stderr says what is left out: passwords, cookies, storage, and any step that cannot be repeated.\n\
         If the page already sent something to its server, only the URL is printed.",
    ),
    ("plans", "plans [rm name]", "List or remove saved plans."),
    ("tabs", "tabs [use N|close N]", "List tabs in the selected session, switch its current tab, or close a tab."),
    ("sessions", "sessions", "List known sessions."),
    ("close", "close", "Close the selected or current tab."),
    ("stop", "stop", "Flush session state and stop the daemon. Report if it is not running."),
    (
        "status",
        "status",
        "Show daemon uptime, memory, CPU time, detached tab threads and tab node counts without starting it.",
    ),
    (
        "cookies",
        "cookies [list [domain]|import file|clear [domain]]",
        "List names without values, import cookies or clear cookies.",
    ),
    (
        "clear",
        "clear [site|--all]",
        "Clear cookies and storage for one site in the selected session; default: the current tab's site.",
    ),
    ("log", "log", "Read and clear recent console messages."),
    ("requests", "requests [text]", "Show recent requests, optionally filtered by text."),
    (
        "save",
        "save <url|N> -o <file>",
        "Download with session cookies or save the Nth recorded download (N starts at 1).",
    ),
    ("help", "help [command]", "Print a command summary or one command's syntax."),
    ("guide", "guide", "Print the compact shell agent workflow."),
    ("version", "version", "Print the mote version."),
];

fn help_for(command: &str) -> Option<(&'static str, &'static str)> {
    COMMANDS.iter().find(|&&(name, _, _)| name == command).map(|&(_, usage, explanation)| (usage, explanation))
}

pub(crate) fn known_command(command: &str) -> bool {
    help_for(command).is_some()
}

pub(crate) fn local_command(step: &Step) -> Option<Result<String, String>> {
    let result = match step.cmd.as_str() {
        "help" => help(&step.args),
        "guide" if step.args.is_empty() => Ok(GUIDE.into()),
        "guide" => Err("Usage: mote guide".into()),
        "version" if step.args.is_empty() => Ok(concat!("mote ", env!("CARGO_PKG_VERSION"), "\n").into()),
        "version" => Err("Usage: mote version".into()),
        _ => return None,
    };
    Some(result)
}

fn help(args: &[String]) -> Result<String, String> {
    match args {
        [] => Ok(HELP.into()),
        [command] => help_for(command)
            .map(|(usage, explanation)| format!("mote {usage}\n{explanation}\n"))
            .ok_or_else(|| format!("Usage: mote help [command]\n{}", unknown(command))),
        _ => Err("Usage: mote help [command]".into()),
    }
}

pub(crate) fn unknown(command: &str) -> String {
    let name: String = command.chars().take(64).map(|ch| if ch.is_control() { ' ' } else { ch }).collect();
    let closest =
        COMMANDS.iter().min_by_key(|(candidate, _, _)| distance(&name, candidate)).map_or("help", |&(name, _, _)| name);
    format!("unknown command {name:?}; did you mean `{closest}`?")
}

fn distance(left: &str, right: &str) -> usize {
    let mut row = (0..=right.len()).collect::<Vec<_>>();
    for (index, a) in left.bytes().enumerate() {
        let mut diagonal = row[0];
        row[0] = index + 1;
        for (column, b) in right.bytes().enumerate() {
            let previous = row[column + 1];
            row[column + 1] = (diagonal + usize::from(a != b)).min(previous.min(row[column]) + 1);
            diagonal = previous;
        }
    }
    row[right.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(input: &[&str]) -> (Options, Step) {
        let (options, args) = global_options(input.iter().map(|s| (*s).into()).collect()).unwrap();
        (options, plan::step_from_args(&args).unwrap())
    }

    #[test]
    fn accepts_global_options_on_either_side_of_command() {
        let (first, command) = split(&["-s", "work", "-t", "3", "-q", "open", "example.test", "-n"]);
        let (last, other) = split(&["open", "example.test", "-n", "-t", "3", "-q", "-s", "work"]);
        assert_eq!(first, last);
        assert_eq!(first, Options { session: "work".into(), tab: Some(3), quiet: true, input: Inputs::default() });
        assert_eq!(command.cmd, other.cmd);
        assert_eq!(command.args, ["example.test"]);
        assert_eq!(command.flags, other.flags);
        assert_eq!(command.flags["n"], "true");
    }

    #[test]
    fn preserves_flag_values_and_literal_arguments() {
        let (options, step) = split(&["read", "--find", "-q", "-t", "2"]);
        assert!(!options.quiet);
        assert_eq!(options.tab, Some(2));
        assert_eq!(step.flags["find"], "-q");
        let (options, step) = split(&["fill", "e2", "-q", "--", "-s"]);
        assert!(options.quiet);
        assert_eq!(step.args, ["e2", "-s"]);
        let (options, step) = split(&["eval", "--", "-q"]);
        assert!(!options.quiet);
        assert_eq!(step.args, ["-q"]);
    }

    #[test]
    fn fill_reads_one_stdin_value_without_eating_whitespace() {
        let (options, mut step) = split(&["fill", "textbox:Password", "--stdin"]);
        let mut vars = BTreeMap::new();
        assert_eq!(command_input(&mut step, &mut vars, options.input, || read_input(&b" sample\n"[..])).unwrap(), None);
        assert_eq!(step.args, ["textbox:Password", " sample\n"]);
    }

    #[test]
    fn run_rejects_shared_stdin_before_reading_it() {
        let (options, mut step) = split(&["run", "-", "--var-stdin", "password"]);
        let mut vars = BTreeMap::new();
        run_variables(&mut step, &mut vars).unwrap();
        assert!(
            command_input(&mut step, &mut vars, options.input, || panic!("stdin must not be read"))
                .unwrap_err()
                .contains("only one")
        );
    }

    #[test]
    fn literal_values_do_not_open_files_or_consume_stdin() {
        for value in ["@-", "@@account", "@/no-such-file", "--from-file=/dev/null"] {
            let (options, mut step) = split(&["fill", "e1", value]);
            let mut vars = BTreeMap::new();
            assert_eq!(
                command_input(&mut step, &mut vars, options.input, || panic!("literal value read stdin")).unwrap(),
                None
            );
            assert_eq!(&step.args[1], value);
        }
        let (options, mut step) = split(&["run", "@login", "user=@account", "--var-file", "empty=/dev/null"]);
        let mut vars = BTreeMap::new();
        run_variables(&mut step, &mut vars).unwrap();
        command_input(&mut step, &mut vars, options.input, || panic!("file option read stdin")).unwrap();
        assert_eq!(vars["user"], "@account");
        assert_eq!(vars["empty"], "");
    }

    #[test]
    fn ambiguous_sources_are_rejected_without_reading_either_value() {
        let (options, mut step) = split(&["fill", "e1", "--from-file", "/does-not-exist", "text"]);
        let mut vars = BTreeMap::new();
        let err =
            command_input(&mut step, &mut vars, options.input, || panic!("fill must not read stdin")).unwrap_err();
        assert!(err.contains("one text or input source"));
        let (options, mut step) = split(&["run", "@login", "pass=@-", "--var-stdin", "pass"]);
        run_variables(&mut step, &mut vars).unwrap();
        let err = command_input(&mut step, &mut vars, options.input, || panic!("run must not read stdin")).unwrap_err();
        assert!(err.contains("both a literal and an input source"));
        let (options, mut step) = split(&["fill", "e1", "--", "--from-file"]);
        command_input(&mut step, &mut vars, options.input, || panic!("literal must not read stdin")).unwrap();
        assert_eq!(step.args, ["e1", "--from-file"]);
    }

    #[test]
    fn unknown_command_suggests_the_closest_command() {
        assert!(unknown("staus").contains("`status`"));
    }
}
