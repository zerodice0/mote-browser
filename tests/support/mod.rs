#![allow(dead_code)]

use crate::server::Server;
use std::env;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::{fs::DirBuilderExt, net::UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_mote");
static NEXT: AtomicU64 = AtomicU64::new(0);

pub struct Mote {
    pub directory: PathBuf,
    started: AtomicBool,
    timeout: Duration,
}

impl Mote {
    pub fn new() -> Self {
        Self::with_timeout(Duration::from_secs(30))
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        let root = env::var_os("MOTE_TEST_ROOT")
            .or_else(|| env::var_os("XDG_RUNTIME_DIR"))
            .or_else(|| env::var_os("TMPDIR"))
            .map(PathBuf::from)
            .unwrap_or_else(|| if cfg!(target_os = "macos") { env::temp_dir() } else { PathBuf::from("/var/tmp") });
        loop {
            let directory =
                root.join(format!("mt-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            match DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => return Self { directory, started: AtomicBool::new(false), timeout },
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create {}: {e}", directory.display()),
            }
        }
    }

    pub fn command(&self, args: &[&str], stdin: Option<&str>, timeout: Duration) -> io::Result<Output> {
        if args != ["stop"] {
            self.started.store(true, Ordering::Relaxed);
        }
        let bin = env::var_os("MOTE_TEST_BIN");
        let mut child = Command::new(bin.as_deref().unwrap_or_else(|| std::ffi::OsStr::new(BIN)))
            .args(args)
            .env("MOTE_HOME", self.directory.join("home"))
            .env("MOTE_SOCKET", self.directory.join("s"))
            .env_remove("MOTE_IDLE_SECS")
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let input = child.stdin.take();
        let (done, finished) = mpsc::channel();
        thread::scope(|scope| {
            let stdout = scope.spawn(move || {
                let output = read_output(stdout);
                let _ = done.send(());
                output
            });
            let stderr = scope.spawn(move || read_output(stderr));
            let writer = stdin.zip(input).map(|(text, mut pipe)| scope.spawn(move || pipe.write_all(text.as_bytes())));
            let timed_out = finished.recv_timeout(timeout).is_err();
            if timed_out {
                let _ = child.kill();
            }
            let status = child.wait();
            let stdout = stdout.join().unwrap()?;
            let stderr = stderr.join().unwrap()?;
            if let Some(writer) = writer {
                let _ = writer.join().unwrap();
            }
            if timed_out {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("mote {args:?} exceeded {timeout:?}: {}", String::from_utf8_lossy(&stderr)),
                ));
            }
            Ok(Output { status: status?, stdout, stderr })
        })
    }

    pub fn output(&self, args: &[&str], stdin: Option<&str>) -> Output {
        self.command(args, stdin, self.timeout).unwrap_or_else(|err| panic!("mote {args:?}: {err}"))
    }

    pub fn ok(&self, args: &[&str]) -> String {
        self.ok_input(args, None)
    }

    pub fn ok_input(&self, args: &[&str], stdin: Option<&str>) -> String {
        let output = self.output(args, stdin);
        assert!(
            output.status.success(),
            "mote {args:?}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    pub fn fails(&self, args: &[&str]) -> Output {
        let output = self.output(args, None);
        assert_eq!(output.status.code(), Some(1), "mote {args:?}: {output:?}");
        assert!(!output.stderr.is_empty(), "no error on stderr: {output:?}");
        output
    }

    pub fn open(&self, server: &Server, path: &str) -> String {
        self.ok(&["open", &server.url(path)])
    }

    pub fn eval(&self, script: &str) -> String {
        self.ok(&["eval", script]).trim_end().to_owned()
    }

    pub fn click(&self, target: &str) -> String {
        self.ok(&["click", target])
    }

    pub fn metrics(&self) -> Metrics {
        let output = self.command(&["status"], None, Duration::from_secs(2)).unwrap();
        assert!(output.status.success(), "mote status: {output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        let value = |field: &str| {
            text.lines()
                .next()
                .unwrap()
                .split_whitespace()
                .find_map(|word| word.strip_prefix(field))
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("missing {field} in status: {text}"))
        };
        Metrics { pid: value("pid="), pss_kb: value("pss_kb="), cpu_ms: value("cpu_ms=") }
    }

    pub fn open_with_deadline(&self, url: &str) -> Output {
        let timeout = Duration::from_secs(1);
        let limit = timeout + Duration::from_secs(1);
        let started = Instant::now();
        let output = self
            .command(&["open", url, "--timeout", "1"], None, limit)
            .unwrap_or_else(|error| panic!("open {url}: {error}"));
        assert!(started.elapsed() <= limit, "open {url} exceeded {limit:?}");
        assert!(matches!(output.status.code(), Some(0 | 1)), "open {url}: {output:?}");
        output
    }

    pub fn stop(&self) {
        let output = self.command(&["stop"], None, Duration::from_secs(5)).unwrap();
        assert!(output.status.success(), "mote stop: {output:?}");
        self.started.store(false, Ordering::Relaxed);
    }
}

impl Drop for Mote {
    fn drop(&mut self) {
        if self.started.load(Ordering::Relaxed)
            && !self.command(&["stop"], None, Duration::from_secs(5)).is_ok_and(|out| out.status.success())
            && let Some(pid) = daemon_peer(&self.directory.join("s"))
        {
            // The peer is bound to this test's private socket, even if its command loop is wedged.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn daemon_peer(path: &Path) -> Option<libc::pid_t> {
    let socket = UnixStream::connect(path).ok()?;
    #[cfg(target_os = "linux")]
    let (level, name, mut peer) = (libc::SOL_SOCKET, libc::SO_PEERCRED, libc::ucred { pid: 0, uid: 0, gid: 0 });
    #[cfg(target_os = "macos")]
    let (level, name, mut peer) = (libc::SOL_LOCAL, libc::LOCAL_PEERPID, 0 as libc::pid_t);
    let mut len = std::mem::size_of_val(&peer) as libc::socklen_t;
    let status = unsafe { libc::getsockopt(socket.as_raw_fd(), level, name, (&raw mut peer).cast(), &mut len) };
    #[cfg(target_os = "linux")]
    let pid = peer.pid;
    #[cfg(target_os = "macos")]
    let pid = peer;
    (status == 0 && pid > 0).then_some(pid)
}

pub struct Metrics {
    pub pid: u64,
    pub pss_kb: u64,
    pub cpu_ms: u64,
}

fn read_output(mut input: impl Read) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    input.read_to_end(&mut output)?;
    Ok(output)
}
