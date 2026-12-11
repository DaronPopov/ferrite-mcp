use anyhow::{ensure, Context, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CString, OsStr},
    fs, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    path::{Path, PathBuf},
};

const MAX_DIRECTORIES: usize = 4096;
const MAX_ENTRIES: usize = 100_000;
const MASK: u32 = libc::IN_CLOSE_WRITE
    | libc::IN_ATTRIB
    | libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF
    | libc::IN_ONLYDIR
    | libc::IN_DONT_FOLLOW;

pub(super) struct Spec {
    pub id: String,
    root: PathBuf,
    dependencies: GlobSet,
    approval: BTreeSet<PathBuf>,
}

impl Spec {
    pub fn new(id: &str, root: &Path, manifest: &Path, definition: &Value) -> Result<Self> {
        let mut builder = GlobSetBuilder::new();
        for glob in definition["relevance"].as_array().into_iter().flatten() {
            let glob = glob.as_str().context("Expected a relevance pattern")?;
            ensure!(
                !glob.starts_with("../"),
                "Automatic watching currently requires project-local relevance patterns"
            );
            builder.add(GlobBuilder::new(glob).literal_separator(true).build()?);
        }
        let mut approval = BTreeSet::from([manifest.to_owned()]);
        for source in definition["extractor"]["sources"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let source = source
                .as_str()
                .context("Expected a declared extractor source")?;
            let path = root.join(source);
            ensure!(
                path.starts_with(root),
                "Extractor source escapes watch root"
            );
            approval.insert(path);
        }
        Ok(Self {
            id: id.to_owned(),
            root: root.to_owned(),
            dependencies: builder.build()?,
            approval,
        })
    }
}

pub(super) struct Watcher {
    fd: OwnedFd,
    specs: Vec<Spec>,
    directories: BTreeMap<i32, PathBuf>,
    state: PathBuf,
    lost: bool,
}

pub(super) struct Changes {
    pub projections: BTreeMap<String, bool>,
    pub overflow: bool,
}

impl Watcher {
    pub fn new(state: &Path, specs: Vec<Spec>) -> Result<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut watcher = Self {
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
            specs,
            directories: BTreeMap::new(),
            state: state.to_owned(),
            lost: false,
        };
        let roots: BTreeSet<_> = watcher.specs.iter().map(|spec| spec.root.clone()).collect();
        for root in roots {
            watcher.add_tree(root, None)?;
        }
        Ok(watcher)
    }

    pub fn fd(&self) -> i32 {
        if self.lost {
            -1
        } else {
            self.fd.as_raw_fd()
        }
    }

    fn add_tree(&mut self, root: PathBuf, mut changes: Option<&mut Changes>) -> Result<()> {
        let mut pending = vec![root];
        let mut entries = 0;
        while let Some(directory) = pending.pop() {
            if directory.starts_with(&self.state)
                || directory.file_name() == Some(OsStr::new(".git"))
            {
                continue;
            }
            ensure!(
                self.directories.len() < MAX_DIRECTORIES,
                "Projection watch directory limit exceeded"
            );
            let name = CString::new(directory.as_os_str().as_bytes())?;
            let descriptor = unsafe { libc::inotify_add_watch(self.fd(), name.as_ptr(), MASK) };
            if descriptor < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                return Err(error.into());
            }
            self.directories.insert(descriptor, directory.clone());
            let children = match fs::read_dir(directory) {
                Ok(children) => children,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            for child in children {
                entries += 1;
                ensure!(
                    entries <= MAX_ENTRIES,
                    "Projection watch discovery entry limit exceeded"
                );
                let child = child?;
                if child.file_type()?.is_dir() {
                    pending.push(child.path());
                } else if let Some(changes) = changes.as_deref_mut() {
                    self.record(&child.path(), changes);
                }
            }
        }
        Ok(())
    }

    fn record(&self, path: &Path, changes: &mut Changes) {
        for spec in &self.specs {
            if let Ok(relative) = path.strip_prefix(&spec.root) {
                let approval = spec.approval.contains(path);
                if approval || spec.dependencies.is_match(relative) {
                    changes
                        .projections
                        .entry(spec.id.clone())
                        .and_modify(|value| *value |= approval)
                        .or_insert(approval);
                }
            }
        }
    }

    pub fn read(&mut self) -> Result<Changes> {
        let mut changes = Changes {
            projections: BTreeMap::new(),
            overflow: false,
        };
        let mut buffer = [0u8; 32 * 1024];
        if self.lost {
            return Ok(changes);
        }
        // Bound per-turn work and let a still-readable fd wake the next turn.
        for _ in 0..4 {
            let n = unsafe { libc::read(self.fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
            if n < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::WouldBlock {
                    break;
                }
                return Err(error.into());
            }
            let mut offset = 0;
            while offset + size_of::<libc::inotify_event>() <= n as usize {
                let event = unsafe {
                    buffer
                        .as_ptr()
                        .add(offset)
                        .cast::<libc::inotify_event>()
                        .read_unaligned()
                };
                offset += size_of::<libc::inotify_event>();
                let end = offset + event.len as usize;
                ensure!(end <= n as usize, "Truncated inotify record");
                let name = buffer[offset..end]
                    .split(|byte| *byte == 0)
                    .next()
                    .unwrap_or_default();
                offset = end;
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    changes.overflow = true;
                    continue;
                }
                if event.mask & libc::IN_IGNORED != 0 {
                    self.directories.remove(&event.wd);
                    continue;
                }
                let Some(directory) = self.directories.get(&event.wd).cloned() else {
                    continue;
                };
                let path = directory.join(OsStr::from_bytes(name));
                if path.starts_with(&self.state) || path.file_name() == Some(OsStr::new(".git")) {
                    continue;
                }
                if event.mask & (libc::IN_MOVE_SELF | libc::IN_DELETE_SELF) != 0
                    || event.mask & libc::IN_ISDIR != 0 && event.mask & libc::IN_MOVED_FROM != 0
                {
                    changes.overflow = true;
                }
                let new_directory = event.mask & libc::IN_ISDIR != 0
                    && event.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0;
                if new_directory && self.add_tree(path.clone(), Some(&mut changes)).is_err() {
                    changes.overflow = true;
                }
                self.record(&path, &mut changes);
            }
        }
        if changes.overflow {
            self.lost = true;
            for spec in &self.specs {
                changes.projections.entry(spec.id.clone()).or_insert(false);
            }
        }
        Ok(changes)
    }
}
