use super::{Query, Response, native};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

// Even if a third-party accessibility provider ignores COM timeouts, an
// unresponsive window must not spawn unbounded threads across F1 sessions.
static WORKERS: AtomicUsize = AtomicUsize::new(0);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Mailbox {
    seq: AtomicU64,
    request: Mutex<Option<Query>>,
}

pub(super) struct Worker {
    inbox: Arc<Mailbox>,
    signal: mpsc::SyncSender<()>,
    results: mpsc::Receiver<Response>,
}

impl Worker {
    pub fn start(wake: cpui::Waker) -> Option<Self> {
        let running = WORKERS.fetch_add(1, Ordering::Relaxed);
        let permit = Permit;
        if running >= 2 {
            return None;
        }
        let inbox = Arc::new(Mailbox::default());
        let local = inbox.clone();
        let (signal, ready) = mpsc::sync_channel(1);
        let (output, results) = mpsc::channel();
        std::thread::Builder::new()
            .name("Xoop selection bounds".into())
            .spawn(move || {
                let _permit = permit;
                let mut session = native::Inspector::new();
                while ready.recv().is_ok() {
                    // Drop the mailbox lock before doing any native work.
                    let request = local
                        .request
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    let Some(query) = request else { continue };
                    let current = || local.seq.load(Ordering::Relaxed) == query.seq;
                    if !current() {
                        continue;
                    }
                    // Report the first usable bounds without waiting for the
                    // rest of a slow accessibility hierarchy.
                    let mut last: Option<Instant> = None;
                    let response = session.inspect(query, current, |path| {
                        if current()
                            && path.len() > 1
                            && last.is_none_or(|t| t.elapsed() >= Duration::from_millis(32))
                        {
                            last = Some(Instant::now());
                            let _ = output.send(Response {
                                query,
                                path: path.to_vec(),
                                retry: false,
                            });
                            wake.wake();
                        }
                    });
                    if current() {
                        if output.send(response).is_err() {
                            break;
                        }
                        wake.wake();
                    }
                }
            })
            .ok()?;
        Some(Self {
            inbox,
            signal,
            results,
        })
    }

    pub fn send(&self, query: Query) {
        self.inbox.seq.store(query.seq, Ordering::Relaxed);
        *self.inbox.request.lock().unwrap_or_else(|e| e.into_inner()) = Some(query);
        // Capacity one is sufficient. The slot always holds the newest point.
        let _ = self.signal.try_send(());
    }

    pub fn read(&self) -> Option<Response> {
        self.results.try_recv().ok()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.inbox.seq.store(0, Ordering::Relaxed);
        // Closing the signal channel retires the worker and its COM references.
        // Never join it on the painting thread.
    }
}
