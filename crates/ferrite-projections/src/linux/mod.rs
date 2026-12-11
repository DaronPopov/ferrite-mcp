use std::{
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{Activity, Operation};
mod canvas;
mod children;
mod graph;
mod journal;
mod registry;
mod scheduler;
mod watcher;
pub use children::worker;
use registry::Registry;

const VERSION: u32 = 1;
const MAX_REQUEST: u64 = 8192;
const MAX_GRAPH: u64 = 4 * 1024 * 1024;
const MAX_RESPONSE: u64 = MAX_GRAPH + 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(50);

#[derive(Serialize, Deserialize)]
struct Request {
    version: u32,
    #[serde(flatten)]
    operation: Operation,
}

#[derive(Serialize, Deserialize)]
struct Response {
    version: u32,
    result: Result<Value, String>,
}

fn state_path() -> Result<PathBuf> {
    let state = env::var_os("FERRITE_PROJECTION_STATE")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state"))
                })
                .map(|base| base.join("ferrite/projections"))
        })
        .context("A projection state directory or HOME is required")?;
    ensure!(
        state.is_absolute(),
        "Projection state path must be absolute"
    );
    Ok(state)
}

pub fn observe(mut activity: Activity) {
    static DROPPED: AtomicU64 = AtomicU64::new(0);
    let carried = DROPPED.swap(0, Ordering::Relaxed);
    activity.dropped = carried;
    let sent = (|| -> Result<()> {
        let mut stream = connect(&state_path()?.join("runtime.sock"))?;
        stream.set_nonblocking(true)?;
        let mut bytes = serde_json::to_vec(&Request {
            version: VERSION,
            operation: Operation::Activity { activity },
        })?;
        bytes.push(b'\n');
        ensure!(
            bytes.len() <= 1024 && stream.write(&bytes)? == bytes.len(),
            "Activity admission failed"
        );
        Ok(())
    })();
    if sent.is_err() {
        DROPPED.fetch_add(carried.saturating_add(1), Ordering::Relaxed);
    }
}

fn state_directory() -> Result<PathBuf> {
    let state = state_path()?;
    fs::create_dir_all(state.parent().context("Missing state parent")?)?;
    match DirBuilder::new().mode(0o700).create(&state) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(&state)?;
    ensure!(
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o077 == 0,
        "Projection state directory must be private and owned by the current user"
    );
    Ok(state.canonicalize()?)
}

fn exchange(mut stream: UnixStream, operation: Operation) -> Result<Value> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    serde_json::to_writer(
        &mut stream,
        &Request {
            version: VERSION,
            operation,
        },
    )?;
    stream.write_all(b"\n")?;
    let mut line = Vec::new();
    BufReader::new(stream)
        .take(MAX_RESPONSE)
        .read_until(b'\n', &mut line)?;
    ensure!(
        line.ends_with(b"\n"),
        "Missing or oversized runtime response"
    );
    let response: Response = serde_json::from_slice(&line)?;
    ensure!(
        response.version == VERSION,
        "Incompatible Ferrite projection protocol"
    );
    response.result.map_err(anyhow::Error::msg)
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= address.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Projection socket path is too long",
        ));
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as libc::c_char;
    }
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let status = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

pub fn request(operation: Operation, start: bool) -> Result<Value> {
    let state = state_directory()?;
    let socket = state.join("runtime.sock");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut child = None;
    loop {
        match connect(&socket) {
            Ok(stream) => return exchange(stream, operation),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                if !start {
                    return Ok(json!({"running": false, "version": VERSION}));
                }
                if child.is_none() {
                    let mut command = Command::new(env::current_exe()?);
                    command
                        .arg("__projection_runtime")
                        .current_dir(&state)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    unsafe {
                        command.pre_exec(|| {
                            if libc::setsid() < 0 {
                                return Err(io::Error::last_os_error());
                            }
                            Ok(())
                        });
                    }
                    child = Some(command.spawn()?);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error.into()),
        }
        if let Some(process) = &mut child {
            if process.try_wait()?.is_some() {
                child = None;
                thread::sleep(Duration::from_millis(60));
            }
        }
        ensure!(
            Instant::now() < deadline,
            "Ferrite projection runtime connection timed out"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn serve() -> Result<()> {
    let state = state_directory()?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(state.join("runtime.lock"))?;
    if let Err(error) = FileExt::try_lock_exclusive(&lock) {
        if error.kind() == io::ErrorKind::WouldBlock {
            return Ok(());
        }
        return Err(error.into());
    }
    let registry = {
        let _worker = children::worker_lock(&state)?;
        for item in fs::read_dir(&state)? {
            let item = item?;
            let name = item.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("extract-") && item.file_type()?.is_dir() {
                fs::remove_dir_all(item.path())?;
            } else if name.starts_with("publish-") && item.file_type()?.is_file() {
                fs::remove_file(item.path())?;
            }
        }
        Registry::open(&state)?
    };
    let path = state.join("runtime.sock");
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let listener = UnixListener::bind(&path)?;
    let endpoint = Endpoint(path);
    fs::set_permissions(&endpoint.0, fs::Permissions::from_mode(0o600))?;
    // Keep the kernel admission queue bounded while a refresh owns the registry.
    if unsafe { libc::listen(listener.as_raw_fd(), 8) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    scheduler::serve(listener, registry)
}

fn decode(mut stream: &UnixStream) -> Result<Operation> {
    stream.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut line = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => anyhow::bail!("Runtime client disconnected before dispatch"),
            Ok(n) => {
                line.extend_from_slice(&chunk[..n]);
                ensure!(
                    line.len() as u64 <= MAX_REQUEST,
                    "Oversized runtime request"
                );
                if line.ends_with(b"\n") {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_socket(stream, libc::POLLIN, deadline)?;
            }
            Err(error) => return Err(error.into()),
        }
        ensure!(
            Instant::now() < deadline,
            "Runtime request deadline exceeded"
        );
    }
    let request: Request = serde_json::from_slice(&line)?;
    ensure!(
        request.version == VERSION,
        "Incompatible Ferrite projection protocol"
    );
    Ok(request.operation)
}

fn wait_socket(stream: &UnixStream, events: i16, deadline: Instant) -> Result<()> {
    let timeout = deadline
        .saturating_duration_since(Instant::now())
        .as_millis() as i32;
    ensure!(timeout > 0, "Runtime connection deadline exceeded");
    let mut poll = libc::pollfd {
        fd: stream.as_raw_fd(),
        events,
        revents: 0,
    };
    ensure!(
        unsafe { libc::poll(&mut poll, 1, timeout) } > 0,
        "Runtime connection deadline exceeded"
    );
    Ok(())
}

fn reply(mut stream: UnixStream, result: Result<Value>) {
    let response = Response {
        version: VERSION,
        result: result.map_err(|error| format!("{error:#}")),
    };
    let Ok(mut bytes) = serde_json::to_vec(&response) else {
        return;
    };
    bytes.push(b'\n');
    let deadline = Instant::now() + Duration::from_millis(100);
    let mut offset = 0;
    while offset < bytes.len() && Instant::now() < deadline {
        match stream.write(&bytes[offset..]) {
            Ok(0) => break,
            Ok(n) => offset += n,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if wait_socket(&stream, libc::POLLOUT, deadline).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

struct Endpoint(PathBuf);
impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn read_file(path: &Path, max: u64) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("Read {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "Not a regular file: {}",
        path.display()
    );
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= max,
        "File exceeds {max} bytes: {}",
        path.display()
    );
    Ok(bytes)
}

fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing publication directory")?;
    let mut file = tempfile::Builder::new()
        .prefix("publish-")
        .tempfile_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}
