use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    os::fd::AsRawFd,
    os::unix::net::{UnixListener, UnixStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Result};
use serde_json::{json, Value};

use super::{
    decode, journal::Kind, registry::Extraction, reply, watcher::Watcher, Operation, Registry,
    VERSION,
};

const CAPACITY: usize = 8;
const QUEUE_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Pending {
    id: String,
    waiter: Option<UnixStream>,
    queued: Option<Instant>,
}

struct Active {
    pending: Pending,
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<(Extraction, Result<Vec<u8>>)>>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn serve(listener: UnixListener, mut registry: Registry) -> Result<()> {
    let (mut completed, notify) = UnixStream::pair()?;
    let mut pending = VecDeque::<Pending>::new();
    let mut active: Option<Active> = None;
    let mut watcher = Watcher::new(registry.directory(), registry.watch_specs(None)?)?;
    let mut dirty = BTreeMap::<String, (Instant, Instant)>::new();
    loop {
        if pending.len() < CAPACITY {
            if let Some(id) = dirty
                .iter()
                .find(|(_, (_, due))| *due <= Instant::now())
                .map(|(id, _)| id.clone())
            {
                dirty.remove(&id);
                if !pending.iter().any(|job| job.id == id) {
                    registry.event(Kind::ExtractionQueued, &id, None, None);
                    pending.push_back(Pending {
                        id,
                        waiter: None,
                        queued: None,
                    });
                }
            }
        }
        while active.is_none() {
            let Some(job) = pending.pop_front() else {
                break;
            };
            if job
                .queued
                .is_some_and(|queued| queued.elapsed() > QUEUE_DEADLINE)
            {
                complete(
                    job,
                    Err(anyhow::anyhow!("Extraction queue deadline exceeded")),
                );
                continue;
            }
            match registry.begin(&job.id) {
                Ok(Some(extraction)) => {
                    let mut notify = notify.try_clone()?;
                    let cancel = Arc::new(AtomicBool::new(false));
                    let signal = cancel.clone();
                    let worker = thread::Builder::new()
                        .name("projection-extraction".into())
                        .spawn(move || {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    extraction.run(&signal)
                                }))
                                .unwrap_or_else(|_| {
                                    Err(anyhow::anyhow!("Extraction worker panicked"))
                                });
                            let _ = notify.write_all(&[1]);
                            (extraction, result)
                        })?;
                    active = Some(Active {
                        pending: job,
                        cancel,
                        worker: Some(worker),
                    });
                }
                Ok(None) => {
                    let result = registry.info(&job.id);
                    complete(job, result);
                }
                Err(error) => complete(job, Err(error)),
            }
        }

        let mut polls = [
            libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: completed.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: watcher.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let timeout = if pending.len() < CAPACITY {
            dirty
                .values()
                .map(|(_, due)| due.saturating_duration_since(Instant::now()).as_millis() as i32)
                .min()
                .unwrap_or(-1)
        } else {
            -1
        };
        let ready = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as _, timeout) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error.into());
        }
        if polls[2].revents & libc::POLLIN != 0 || polls[1].revents & libc::POLLIN != 0 {
            let changes = watcher.read()?;
            let now = Instant::now();
            for (id, approval) in changes.projections {
                if registry.info(&id).is_err() {
                    continue;
                }
                if !dirty.contains_key(&id) {
                    registry.event(Kind::SourceChanged, &id, None, None);
                }
                let eligible = registry.invalidate(&id, approval, changes.overflow)?;
                if eligible {
                    let (first, due) = dirty.entry(id).or_insert((now, now));
                    *due =
                        (now + Duration::from_millis(100)).min(*first + Duration::from_millis(500));
                } else {
                    dirty.remove(&id);
                }
            }
        }
        if polls[1].revents & libc::POLLIN != 0 {
            completed.read_exact(&mut [0])?;
            let mut job = active.take().expect("Completion belongs to active worker");
            let cancelled = job.cancel.load(Ordering::Acquire);
            let (extraction, result) = job
                .worker
                .take()
                .expect("Active worker")
                .join()
                .map_err(|_| anyhow::anyhow!("Worker join failed"))?;
            let result = if cancelled {
                Err(anyhow::anyhow!("Extraction cancelled"))
            } else {
                registry.finish(&extraction, result)
            };
            complete(std::mem::take(&mut job.pending), result);
        }
        if polls[0].revents & libc::POLLIN == 0 {
            continue;
        }
        let (stream, _) = listener.accept()?;
        let operation = match decode(&stream) {
            Ok(operation) => operation,
            Err(error) => {
                reply(stream, Err(error));
                continue;
            }
        };
        match operation {
            Operation::Stop => {
                if let Some(mut job) = active.take() {
                    job.cancel.store(true, Ordering::Release);
                    let result = job.worker.take().expect("Active worker").join();
                    if let Ok((extraction, _)) = result {
                        let _ =
                            registry.finish(&extraction, Err(anyhow::anyhow!("Runtime stopped")));
                    }
                    complete(
                        std::mem::take(&mut job.pending),
                        Err(anyhow::anyhow!("Runtime stopped")),
                    );
                }
                registry.shutdown();
                drop(listener);
                std::fs::remove_file(registry.directory().join("runtime.sock"))?;
                reply(stream, Ok(json!({"running": false, "version": VERSION})));
                return Ok(());
            }
            Operation::Refresh { ref id } | Operation::RefreshAsync { ref id } => {
                let asynchronous = matches!(&operation, Operation::RefreshAsync { .. });
                let admitted = (|| -> Result<()> {
                    registry.info(id)?;
                    ensure!(
                        pending.len() < CAPACITY,
                        "Projection extraction queue is full"
                    );
                    Ok(())
                })();
                if let Err(error) = admitted {
                    reply(stream, Err(error));
                    continue;
                }
                let waiter = if asynchronous {
                    reply(stream, Ok(json!({"id": id, "queued": true})));
                    None
                } else {
                    Some(stream)
                };
                registry.event(super::journal::Kind::ExtractionQueued, id, None, None);
                pending.push_back(Pending {
                    id: id.clone(),
                    waiter,
                    queued: Some(Instant::now()),
                });
            }
            Operation::Watch { id, enabled } => {
                let result = (|| {
                    registry.info(&id)?;
                    let replacement = Watcher::new(
                        registry.directory(),
                        registry.watch_specs(Some((&id, enabled)))?,
                    )?;
                    let result = registry.set_watch(&id, enabled)?;
                    watcher = replacement;
                    if !enabled {
                        dirty.remove(&id);
                    }
                    Ok(result)
                })();
                reply(stream, result);
            }
            Operation::Remove { ref id } => {
                let removed = registry.apply(Operation::Remove { id: id.clone() });
                if removed.is_ok() {
                    if let Ok(replacement) = registry
                        .watch_specs(None)
                        .and_then(|specs| Watcher::new(registry.directory(), specs))
                    {
                        watcher = replacement;
                    }
                    dirty.remove(id);
                    if let Some(job) = active.as_ref().filter(|job| job.pending.id == *id) {
                        job.cancel.store(true, Ordering::Release);
                    }
                    let mut retained = VecDeque::new();
                    for job in pending.drain(..) {
                        if job.id == *id {
                            complete(job, Err(anyhow::anyhow!("Projection removed")));
                        } else {
                            retained.push_back(job);
                        }
                    }
                    pending = retained;
                }
                reply(stream, removed);
            }
            operation => reply(stream, registry.apply(operation)),
        }
    }
}

fn complete(job: Pending, result: Result<Value>) {
    if let Some(stream) = job.waiter {
        reply(stream, result);
    }
}
