use std::{
    env, fs,
    io::{self, Read, Write},
    os::unix::{fs::OpenOptionsExt, io::AsRawFd, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context, Result};
use fs2::FileExt;
use serde_json::Value;

use super::{read_file, MAX_GRAPH};

pub(super) fn bundled() -> Result<PathBuf> {
    let executable = env::current_exe()?.with_file_name("ferrite-projections");
    let sum = read_file(&executable.with_extension("blake3"), 128)?;
    let mut binary = fs::File::open(&executable)?;
    let mut hash = blake3::Hasher::new();
    io::copy(&mut binary, &mut hash)?;
    ensure!(
        std::str::from_utf8(&sum)?.trim() == hash.finalize().to_hex().as_str(),
        "Bundled Projections integrity check failed"
    );
    Ok(executable)
}

fn command(executable: &Path, home: &Path) -> Command {
    let mut command = Command::new(executable);
    command
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("TMPDIR", home);
    command
}

pub(super) struct Viewer {
    child: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
    pub url: String,
}

impl Viewer {
    pub fn start(executable: &Path, directory: &Path) -> Result<Self> {
        let mut child = command(executable, directory)
            .current_dir(directory)
            .arg("managed-viewer")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().context("Missing viewer input")?;
        let output = child.stdout.take().context("Missing viewer output")?;
        let mut viewer = Self {
            child,
            input: Some(input),
            output,
            url: String::new(),
        };
        let ready = viewer.read()?;
        ensure!(ready["version"] == 1, "Incompatible bundled viewer");
        let url = ready["url"].as_str().context("Missing viewer URL")?;
        ensure!(
            url.starts_with("http://127.0.0.1:") && url.ends_with('/'),
            "Invalid viewer address"
        );
        viewer.url = url.to_owned();
        Ok(viewer)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn running(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_none())
    }

    pub fn send(&mut self, message: Value) -> Result<Value> {
        let input = self.input.as_mut().context("Viewer has stopped")?;
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        ensure!(bytes.len() <= 16384, "Viewer request is too large");
        let deadline = Instant::now() + Duration::from_secs(4);
        let fd = input.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut offset = 0;
        while offset < bytes.len() {
            ready(fd, libc::POLLOUT, deadline)?;
            match input.write(&bytes[offset..]) {
                Ok(0) => bail!("Viewer control pipe closed"),
                Ok(n) => offset += n,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        let response = self.read()?;
        ensure!(
            response["ok"] == true,
            "{}",
            response["error"]
                .as_str()
                .unwrap_or("Viewer refused document")
        );
        Ok(response)
    }

    fn read(&mut self) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut message = Vec::new();
        let mut byte = [0];
        while message.len() < 8192 {
            ready(self.output.as_raw_fd(), libc::POLLIN, deadline)?;
            self.output.read_exact(&mut byte)?;
            if byte[0] == b'\n' {
                return Ok(serde_json::from_slice(&message)?);
            }
            message.push(byte[0]);
        }
        bail!("Oversized managed viewer response")
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.input.take();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn ready(fd: i32, events: i16, deadline: Instant) -> Result<()> {
    let mut poll = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "Managed viewer deadline exceeded");
        match unsafe { libc::poll(&mut poll, 1, remaining.as_millis().max(1) as i32) } {
            1 => return Ok(()),
            0 => bail!("Managed viewer deadline exceeded"),
            _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            _ => return Err(io::Error::last_os_error().into()),
        }
    }
}

pub(super) fn extract(
    executable: &Path,
    directory: &Path,
    root: &Path,
    definition: &Value,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    let scratch = tempfile::Builder::new()
        .prefix("extract-")
        .tempdir_in(directory)?;
    let graph = scratch.path().join("extraction.json");
    let expected = scratch.path().join("definition.json");
    fs::write(&expected, serde_json::to_vec(definition)?)?;
    let diagnostics = scratch.path().join("stderr");
    let mut guard = Command::new(env::current_exe()?)
        .arg("__projection_worker")
        .arg(executable)
        .arg(root)
        .arg(&expected)
        .arg(&graph)
        .arg(&diagnostics)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let mut authority = guard
        .stdin
        .take()
        .context("Missing extraction authority pipe")
        .map(Some)?;
    let status = loop {
        if let Some(status) = guard.try_wait()? {
            break status;
        }
        if cancel.load(Ordering::Acquire) {
            authority.take();
        }
        thread::sleep(Duration::from_millis(5));
    };
    drop(authority);
    if !status.success() {
        let bytes = read_file(&diagnostics, MAX_GRAPH).unwrap_or_default();
        let tail = &bytes[bytes.len().saturating_sub(2048)..];
        bail!(
            "Extraction failed ({status}): {}",
            String::from_utf8_lossy(tail).trim()
        );
    }
    read_file(&graph, MAX_GRAPH)
}

/// The guardian remains alive across runtime termination. EOF on its inherited
/// pipe cancels extraction. As a subreaper it owns reparented descendants, even
/// when upstream creates separate process groups.
pub fn worker(args: &[String]) -> Result<()> {
    let [executable, root, expected, graph, diagnostics] = args else {
        bail!("Invalid worker arguments")
    };
    let graph = Path::new(graph);
    let scratch = graph.parent().context("Missing worker directory")?;
    let _worker = worker_lock(scratch.parent().context("Missing worker state directory")?)?;
    ensure!(
        !authority_closed(0),
        "Extraction authority no longer exists"
    );
    let subreaper = unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };
    ensure!(
        subreaper == 0,
        "Could not establish extraction child ownership"
    );
    let home = env::var_os("HOME").context("Missing HOME")?;
    let setup = || -> Result<Command> {
        let mut child = command(Path::new(executable), Path::new(&home));
        child
            .env("XDG_CACHE_HOME", scratch)
            .env("XDG_CONFIG_HOME", scratch)
            .env("TMPDIR", scratch)
            .args(["--root", root])
            .current_dir(root)
            .stdin(Stdio::null())
            .stderr(
                fs::OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(diagnostics)?,
            );
        unsafe {
            child.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: MAX_GRAPH,
                    rlim_max: MAX_GRAPH,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(child)
    };
    let result = (|| -> Result<()> {
        let definition: Value = serde_json::from_slice(&read_file(Path::new(expected), 8192)?)?;
        let id = definition["id"]
            .as_str()
            .context("Missing approved projection ID")?;
        let deadline = Instant::now() + Duration::from_secs(35);
        let listing = scratch.join("available.json");
        run(
            setup()?
                .args(["list", "--json"])
                .stdout(fs::File::create(&listing)?),
            deadline,
        )?;
        let available: Value = serde_json::from_slice(&read_file(&listing, MAX_GRAPH)?)?;
        let resolved = available["projections"]
            .as_array()
            .context("Invalid upstream projection listing")?
            .iter()
            .find(|record| record["id"] == id)
            .context("Approved manifest absent from upstream listing")?;
        ensure!(
            available["defaults"] == false && resolved["definition"] == definition,
            "Upstream resolved a different definition than the approved manifest"
        );
        run(
            setup()?
                .args([
                    "show",
                    "-p",
                    id,
                    "--trust",
                    "--no-cache",
                    "--json",
                    "--output",
                ])
                .arg(graph)
                .stdout(Stdio::null()),
            deadline,
        )
    })();
    if let Err(error) = &result {
        use std::io::Write as _;
        if let Ok(mut log) = fs::OpenOptions::new().append(true).open(diagnostics) {
            let _ = writeln!(log, "{error:#}");
        }
    }
    result
}

fn run(command: &mut Command, deadline: Instant) -> Result<()> {
    ensure!(
        !authority_closed(0),
        "Extraction authority no longer exists"
    );
    let mut child = command.spawn()?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Err(error) => break Err(error.into()),
            Ok(None) => {}
        }
        if Instant::now() >= deadline || authority_closed(20) {
            let _ = child.kill();
            let _ = child.wait();
            break Err(anyhow::anyhow!("Extraction cancelled or timed out"));
        }
    };
    drain()?;
    ensure!(status?.success(), "Upstream command failed");
    Ok(())
}

fn authority_closed(wait_ms: i32) -> bool {
    // Only the runtime holds the pipe's writer. Treat any input as cancellation.
    let mut pipe = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    unsafe { libc::poll(&mut pipe, 1, wait_ms) != 0 }
}

pub(super) fn worker_lock(directory: &Path) -> Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(directory.join("worker.lock"))?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match FileExt::try_lock_exclusive(&lock) {
            Ok(()) => return Ok(lock),
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                return Err(error)
                    .context("Projection extraction guardian did not release ownership")
            }
        }
    }
}

fn drain() -> Result<()> {
    let children = format!("/proc/self/task/{}/children", std::process::id());
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let list = fs::read_to_string(&children)?;
        for child in list.split_whitespace() {
            let pid: i32 = child.parse()?;
            // An unreaped direct child retains its PID, including after exit.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
        loop {
            let result = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
            if result == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) {
                return Ok(());
            }
            if result <= 0 {
                break;
            }
        }
        ensure!(
            Instant::now() < deadline,
            "Extraction descendants did not exit"
        );
        thread::sleep(Duration::from_millis(15));
    }
}
