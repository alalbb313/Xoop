//! Only the optional quick-translation archive contains message text. No
//! drafts, clipboard reads or unfinished submissions are serialized. Keep
//! this separate from settings, OCR history and the clipboard database.
use super::*;
use crate::desktop::history::store::dpapi;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::Path,
    sync::Mutex,
};

const LIMIT: usize = 16 * 1024 * 1024;
const MAGIC: &[u8] = b"XoopTranslation\x01";

#[derive(serde::Serialize, serde::Deserialize)]
struct Conversation {
    from: String,
    to: String,
    stamp: history_card::Stamp,
    messages: Vec<(String, String)>,
}

fn encode(entries: &[Entry]) -> Result<Vec<u8>> {
    ensure!(entries.len() <= 30, "sessions");
    let mut conversations = Vec::new();
    for e in entries {
        let mut messages = e.previous.clone();
        messages.push((e.source.clone(), e.translated.clone()));
        conversations.push(Conversation {
            from: LANGUAGES[e.route.0].code.clone(),
            to: LANGUAGES[e.route.1].code.clone(),
            stamp: e.stamp,
            messages,
        });
    }
    let bytes = serde_json::to_vec(&conversations)?;
    ensure!(bytes.len() <= LIMIT, "size");
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<Vec<Entry>> {
    ensure!(bytes.len() <= LIMIT, "size");
    let rows: Vec<Conversation> = serde_json::from_slice(bytes)?;
    ensure!(rows.len() <= 30, "sessions");
    let mut entries = Vec::new();
    let code = |s: &str| {
        LANGUAGES
            .iter()
            .position(|v| v.code == s)
            .context("language")
    };
    for mut row in rows {
        let route = Route(code(&row.from)?, code(&row.to)?);
        ensure!(route.0 != route.1 && row.messages.len() <= 30, "route");
        let (source, translated) = row.messages.pop().context("missing message")?;
        entries.push(Entry {
            route,
            source,
            translated,
            stamp: row.stamp,
            previous: row.messages,
        });
    }
    Ok(entries)
}

fn read(path: &Path) -> Result<Vec<Entry>> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut data = Vec::new();
    let limit = LIMIT + 65536;
    file.take(limit as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= limit, "size");
    let sealed = data.strip_prefix(MAGIC).context("format")?;
    decode(&dpapi::transform(sealed, false)?)
}

fn write(path: &Path, entries: &[Entry]) -> Result<()> {
    if entries.is_empty() {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        };
    }
    let dir = path.parent().context("directory")?;
    let sealed = dpapi::transform(&encode(entries)?, true)?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(MAGIC)?;
    file.write_all(&sealed)?;
    file.flush()?;
    file.as_file().sync_all()?;
    ensure!(read(file.path())?.as_slice() == entries, "verification");
    file.persist(path)?;
    Ok(())
}

enum Event {
    Opened(Result<Vec<Entry>>),
    Written(bool),
    Drained,
}

struct Worker {
    signal: Option<mpsc::SyncSender<()>>,
    next: Arc<Mutex<Option<Vec<Entry>>>>,
    events: Receiver<Event>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Worker {
    fn open(path: PathBuf) -> Result<Self> {
        let (signal, requests) = mpsc::sync_channel(1);
        let (tx, events) = mpsc::channel();
        let next = Arc::new(Mutex::new(None::<Vec<Entry>>));
        let queue = next.clone();
        let handle = thread::Builder::new()
            .name("Xoop translation history".into())
            .spawn(move || {
                let loaded = read(&path);
                let writable = loaded.is_ok();
                if tx.send(Event::Opened(loaded)).is_err() || !writable {
                    return;
                }
                while requests.recv().is_ok() {
                    let latest = queue.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Some(rows) = latest {
                        let _ = tx.send(Event::Written(write(&path, &rows).is_ok()));
                    } else {
                        let _ = tx.send(Event::Drained);
                    }
                }
            })?;
        Ok(Self {
            signal: Some(signal),
            next,
            events,
            handle: Some(handle),
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.signal.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Default)]
pub(super) struct Sessions {
    enabled: bool,
    private: Vec<Entry>,
    io: Option<Worker>,
    pub(super) loading: bool,
    deferred: bool,
    saving: usize,
    pub(super) failed: bool,
}

impl Sessions {
    pub(super) fn changed(&mut self, history: &[Entry]) {
        if self.loading {
            self.deferred = true;
            return;
        }
        let Some(worker) = &self.io else {
            return;
        };
        let Some(signal) = &worker.signal else {
            return;
        };
        *worker.next.lock().unwrap_or_else(|e| e.into_inner()) = Some(history.to_vec());
        match signal.try_send(()) {
            Ok(()) => self.saving += 1,
            Err(mpsc::TrySendError::Full(_)) => (),
            Err(mpsc::TrySendError::Disconnected(_)) => self.failed = true,
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.saving != 0 || self.loading
    }

    pub(super) fn reconnect(&mut self, enabled: bool, history: &mut Vec<Entry>) {
        if enabled {
            self.private = std::mem::take(history);
            self.enabled = true;
            self.loading = true;
            self.io = crate::config::Config::path()
                .and_then(|path| Worker::open(path.with_file_name("translation.xoop")))
                .ok();
            if self.io.is_none() {
                self.failed = true;
                self.loading = false;
            }
        } else {
            *history = std::mem::take(&mut self.private);
            *self = Self::default();
        }
    }

    pub(super) fn poll(&mut self, history: &mut Vec<Entry>) {
        if !self.pending() {
            return;
        }
        while let Some(worker) = self.io.as_ref() {
            match worker.events.try_recv() {
                Ok(Event::Opened(Ok(previous))) => {
                    self.loading = false;
                    history.extend(previous);
                    history.truncate(30);
                    if std::mem::take(&mut self.deferred) {
                        self.changed(history);
                    }
                }
                Ok(Event::Written(ok)) => {
                    self.saving = self.saving.saturating_sub(1);
                    self.failed = !ok;
                }
                Ok(Event::Drained) => self.saving = self.saving.saturating_sub(1),
                Ok(Event::Opened(Err(_))) | Err(mpsc::TryRecvError::Disconnected) => {
                    // A different account, a damaged file or a newer archive
                    // must never be replaced with this session's partial list.
                    self.io = None;
                    self.loading = false;
                    self.saving = 0;
                    self.failed = true;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
    }
}

impl Panel {
    pub(in crate::desktop::studio) fn configure_history(&mut self, enabled: bool) {
        if enabled != self.sessions.enabled {
            // Do not move an in-flight private translation to saved history.
            if enabled && (self.job.is_some() || !self.background.is_empty()) {
                return;
            }
            self.lookup = None;
            self.session = None;
            self.copied = None;
            self.message_hover = None;
            self.sessions.reconnect(enabled, &mut self.history);
        }
        self.sessions.poll(&mut self.history);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_uses_stable_codes_and_keeps_private_drafts_out() {
        let e = Entry {
            previous: vec![("hello".into(), "你好".into())],
            stamp: Default::default(),
            route: Route(0, 1),
            source: "world".into(),
            translated: "世界".into(),
        };
        let raw = encode(std::slice::from_ref(&e)).unwrap();
        let mut rows = decode(&raw).unwrap();
        assert!(rows.pop().unwrap() == e);
        let mut data: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        data[0]["to"] = "non-existent".into();
        assert!(decode(&serde_json::to_vec(&data).unwrap()).is_err());
        let mut disabled = Sessions::default();
        disabled.changed(&[e]);
        assert!(!disabled.pending() && disabled.io.is_none());
    }
}
