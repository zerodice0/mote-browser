use std::{
    collections::BTreeMap,
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufWriter, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::agent::Step;

pub const VERSION: u32 = 2;
pub(crate) const MAX_REQUEST: usize = 32 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct Req {
    pub session: String,
    pub tab: Option<u32>,
    pub step: Step,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    pub stdin: Option<String>,
    pub cwd: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Resp {
    pub ok: bool,
    pub out: String,
}

impl From<Result<String, String>> for Resp {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(out) => Self { ok: true, out },
            Err(out) => Self { ok: false, out },
        }
    }
}

#[derive(Deserialize)]
struct Version {
    version: Option<u32>,
}

#[derive(Deserialize, Serialize)]
struct WireReq {
    version: Option<u32>,
    session: String,
    tab: Option<u32>,
    step: Step,
    #[serde(default)]
    quiet: bool,
    #[serde(default)]
    vars: BTreeMap<String, String>,
    stdin: Option<String>,
    cwd: PathBuf,
}

impl WireReq {
    fn encode(req: Req) -> Self {
        let Req { session, tab, step, quiet, vars, stdin, cwd } = req;
        Self { version: Some(VERSION), session, tab, step, quiet, vars, stdin, cwd }
    }

    fn decode(self) -> Req {
        let Self { session, tab, step, quiet, vars, stdin, cwd, .. } = self;
        Req { session, tab, step, quiet, vars, stdin, cwd }
    }
}

#[derive(Serialize)]
struct OutgoingResp<'a> {
    version: u32,
    ok: bool,
    out: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    restarted: bool,
}

#[derive(Deserialize)]
struct IncomingResp {
    #[serde(default)]
    version: u32,
    ok: bool,
    out: String,
    #[serde(default)]
    restarted: bool,
}

pub(crate) enum RequestFrame {
    Current(Req),
    Incompatible,
}

pub(crate) fn encode_request(req: Req) -> io::Result<Vec<u8>> {
    struct Limited(Vec<u8>);
    impl Write for Limited {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if data.len() > MAX_REQUEST - self.0.len() {
                return Err(io::Error::other("request exceeds the 32 MiB limit"));
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut out = Limited(Vec::with_capacity(256));
    serde_json::to_writer(&mut out, &WireReq::encode(req))?;
    out.0.push(b'\n');
    Ok(out.0)
}

fn read_frame(reader: impl BufRead, max: Option<usize>) -> io::Result<Vec<u8>> {
    let mut frame = Vec::new();
    if let Some(max) = max {
        reader.take((max + 1) as u64).read_until(b'\n', &mut frame)?;
        if frame.len() > max && frame.last() != Some(&b'\n') {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request exceeds the 32 MiB limit"));
        }
    } else {
        let mut reader = reader;
        reader.read_until(b'\n', &mut frame)?;
    }
    if frame.pop() != Some(b'\n') {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "missing JSON line"));
    }
    Ok(frame)
}

pub(crate) fn read_request(reader: impl BufRead) -> io::Result<RequestFrame> {
    let frame = read_frame(reader, Some(MAX_REQUEST))?;
    match serde_json::from_slice::<WireReq>(&frame) {
        Ok(request) if request.version.is_none_or(|version| version == VERSION) => {
            Ok(RequestFrame::Current(request.decode()))
        }
        Ok(_) => Ok(RequestFrame::Incompatible),
        Err(err) => {
            if serde_json::from_slice::<Version>(&frame)
                .is_ok_and(|header| header.version.is_some_and(|version| version != VERSION))
            {
                Ok(RequestFrame::Incompatible)
            } else {
                Err(err.into())
            }
        }
    }
}

pub(crate) fn read_response(reader: impl BufRead) -> io::Result<Option<(Resp, bool)>> {
    let frame = read_frame(reader, None)?;
    match serde_json::from_slice::<IncomingResp>(&frame) {
        Ok(response) if response.version == VERSION => {
            Ok(Some((Resp { ok: response.ok, out: response.out }, response.restarted)))
        }
        Ok(_) => Ok(None),
        Err(err) => {
            if serde_json::from_slice::<Version>(&frame)
                .is_ok_and(|header| header.version.is_some_and(|version| version != VERSION))
            {
                Ok(None)
            } else {
                Err(err.into())
            }
        }
    }
}

pub(crate) fn write_response(writer: impl Write, response: &Resp, restarted: bool) -> io::Result<()> {
    let mut writer = BufWriter::new(writer);
    serde_json::to_writer(
        &mut writer,
        &OutgoingResp { version: VERSION, ok: response.ok, out: &response.out, restarted },
    )?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub(crate) fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

pub(crate) fn uid() -> libc::uid_t {
    unsafe { libc::geteuid() }
}

fn socket_path_limit(path: &Path, capacity: usize) -> io::Result<()> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= capacity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "socket path is {} bytes; sun_path holds {capacity} bytes (at most {} for the path). Set MOTE_SOCKET to a shorter path",
                bytes.len(),
                capacity - 1,
            ),
        ));
    }
    if bytes.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket path contains NUL"));
    }
    Ok(())
}

pub(crate) fn socket_path() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    const CAPACITY: usize = 104;
    #[cfg(target_os = "linux")]
    const CAPACITY: usize = 108;
    let path = if let Some(path) = env::var_os("MOTE_SOCKET").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_absolute() { path } else { env::current_dir()?.join(path) }
    } else if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|value| !value.is_empty()) {
        PathBuf::from(runtime).join("mote/sock")
    } else {
        env::temp_dir().join(format!("mote-{}", uid())).join("sock")
    };
    socket_path_limit(&path, CAPACITY)?;
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an absolute socket path with a file name is required",
        ));
    }
    Ok(path)
}

pub(crate) fn home() -> io::Result<PathBuf> {
    if let Some(home) = env::var_os("MOTE_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    #[cfg(target_os = "linux")]
    if let Some(data) = env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(data).join("mote"));
    }
    let home = PathBuf::from(
        env::var_os("HOME")
            .filter(|value| !value.is_empty())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "set HOME or MOTE_HOME"))?,
    );
    #[cfg(target_os = "linux")]
    let path = home.join(".local/share/mote");
    #[cfg(target_os = "macos")]
    let path = home.join("Library/Application Support/mote");
    Ok(path)
}

fn permissions(path: &Path, metadata: &fs::Metadata, mode: u32, kind: &str, type_ok: bool) -> io::Result<()> {
    if type_ok && metadata.uid() == uid() && metadata.mode() & 0o7777 == mode {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} must be a non-symlink {kind} owned by uid {} with mode {mode:04o}", path.display(), uid(),),
    ))
}

pub(crate) fn private_dir(path: &Path, create: bool, recursive: bool) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if create && err.kind() == io::ErrorKind::NotFound => {
            match DirBuilder::new().mode(0o700).recursive(recursive).create(path) {
                Ok(()) => (),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => (),
                Err(err) => return Err(err),
            }
            fs::symlink_metadata(path)?
        }
        Err(err) => return Err(err),
    };
    permissions(path, &metadata, 0o700, "directory", metadata.is_dir())
}

pub(crate) fn socket_dir(path: &Path, create: bool) -> io::Result<&Path> {
    let dir =
        path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket has no parent directory"))?;
    private_dir(dir, create, false)?;
    Ok(dir)
}

pub(crate) fn check_socket(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    permissions(path, &metadata, 0o600, "socket", metadata.file_type().is_socket())
}

pub(crate) fn private_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    permissions(path, &metadata, 0o600, "file", metadata.is_file())
}

pub(crate) fn optional_file(path: &Path) -> io::Result<bool> {
    match private_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

pub(crate) fn lock_file(path: &Path, nonblocking: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    permissions(path, &metadata, 0o600, "lock file", metadata.is_file())?;
    let operation = libc::LOCK_EX | if nonblocking { libc::LOCK_NB } else { 0 };
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
            return Ok(file);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

pub(crate) fn authenticate(stream: &UnixStream) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let peer = unsafe {
        let mut credentials: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &mut len,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        if len as usize != std::mem::size_of::<libc::ucred>() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid socket peer credentials"));
        }
        credentials.uid
    };
    #[cfg(target_os = "macos")]
    let peer = unsafe {
        let (mut uid, mut gid) = (0, 0);
        if libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) != 0 {
            return Err(io::Error::last_os_error());
        }
        uid
    };
    if peer != uid() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "socket peer has a different uid"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn validates_names_used_as_path_components() {
        for name in ["", ".", "..", ".hidden", "a/b", "a\\b", "세션", "has space", &"a".repeat(65)] {
            assert!(!valid_name(name), "{name:?}");
        }
        for name in ["default", "A-b_9.0", &"a".repeat(64)] {
            assert!(valid_name(name), "{name:?}");
        }
    }

    #[test]
    fn json_lines_round_trip_with_embedded_newlines() {
        let req = Req {
            session: "work".into(),
            tab: Some(2),
            quiet: true,
            step: Step { cmd: "eval".into(), args: vec!["-".into()], flags: BTreeMap::new() },
            vars: BTreeMap::from([("name".into(), "x\ny".into())]),
            stdin: Some("1\n+ 2".into()),
            cwd: PathBuf::from("/work"),
        };
        let wire = encode_request(req).unwrap();
        assert_eq!(wire.iter().filter(|&&byte| byte == b'\n').count(), 1);
        let RequestFrame::Current(decoded) = read_request(Cursor::new(wire)).unwrap() else {
            panic!("unexpected version");
        };
        assert_eq!(decoded.session, "work");
        assert_eq!(decoded.tab, Some(2));
        assert!(decoded.quiet);
        assert_eq!(decoded.step.args, ["-"]);
        assert_eq!(decoded.vars["name"], "x\ny");
        assert_eq!(decoded.stdin.as_deref(), Some("1\n+ 2"));
        assert_eq!(decoded.cwd, Path::new("/work"));
        let mut wire = Vec::new();
        write_response(&mut wire, &Resp { ok: false, out: "first\nsecond".into() }, true).unwrap();
        assert_eq!(wire.iter().filter(|&&byte| byte == b'\n').count(), 1);
        let (response, restarted) = read_response(Cursor::new(wire)).unwrap().unwrap();
        assert!(restarted);
        assert!(!response.ok);
        assert_eq!(response.out, "first\nsecond");
    }

    #[test]
    fn rejects_unsupported_versions_even_with_a_different_payload() {
        let request = Cursor::new(b"{\"version\":999,\"something\":42}\n");
        assert!(matches!(read_request(request).unwrap(), RequestFrame::Incompatible));
    }

    #[test]
    fn long_mac_socket_path_names_the_limit_and_override() {
        let path = PathBuf::from(format!("/{}", "a".repeat(104)));
        let err = socket_path_limit(&path, 104).unwrap_err().to_string();
        assert!(err.contains("105 bytes"));
        assert!(err.contains("104 bytes"));
        assert!(err.contains("MOTE_SOCKET"));
    }

    #[test]
    fn frame_limit_counts_payload_not_delimiter() {
        let reader = Cursor::new(b"abc\nnext\n");
        assert_eq!(read_frame(reader, Some(3)).unwrap().as_slice(), b"abc");
        assert!(read_frame(Cursor::new(b"abcd\n"), Some(3)).is_err());
        assert!(read_frame(Cursor::new(b"abc"), Some(3)).is_err());
    }
}
