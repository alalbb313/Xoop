//! The file worker exists only after a user opts in or explicitly clears
//! history. It never opens the clipboard and never forwards restored rows.
mod archive;
pub(in crate::desktop) mod dpapi;
#[cfg(test)]
mod tests;

use super::super::ClipboardConfig;
use super::panel::categories::catalog::Catalog;
use super::{
    CF_DIBV5, CF_HDROP, CF_UNICODETEXT, Content, Item, MAX_HISTORY, MAX_ITEMS, Raw, Source,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread::{self, JoinHandle},
    time::{SystemTime, UNIX_EPOCH},
};

const READ: &str = "无法读取剪切板历史，已保留原文件";
const WRITE: &str = "无法保存剪切板历史";
const CLEAR: &str = "无法清空剪切板历史";

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub(super) fn cutoff(time: u64, days: i32) -> u64 {
    if (1..=3333).contains(&days) {
        time.saturating_sub(days as u64 * 86_400_000)
    } else {
        0
    }
}

// Copies made while a read was in flight stay first. Reconcile metadata on
// duplicates instead of replacing their new timestamps and sequence numbers.
pub(super) fn merge(current: &mut VecDeque<Item>, archived: VecDeque<Item>) {
    for mut old in archived {
        if let Some(live) = current.iter_mut().find(|r| super::rich::same(r, &old)) {
            live.favorite |= old.favorite;
            live.pinned |= old.pinned;
            if live.tag.is_empty() {
                live.tag = old.tag;
            }
            if live.source == Source::Clipboard {
                live.source = old.source;
            }
        } else {
            while current.iter().any(|r| r.id == old.id) {
                old.id = old.id.wrapping_sub(1);
            }
            current.push_back(old);
        }
    }
}

// Snapshots share the immutable system-format payload. No image, search
// string or preview is copied on the UI thread.
#[derive(Clone)]
struct Row {
    source: Source,
    created_ms: u64,
    format: u16,
    data: Arc<[u8]>,
    favorite: bool,
    pinned: bool,
    tag: String,
    rich: Option<Arc<super::rich::Document>>,
}

impl Row {
    fn snapshot(items: &VecDeque<Item>) -> Vec<Self> {
        items
            .iter()
            .map(|item| Self {
                source: item.source,
                created_ms: item.created_ms,
                format: item.format,
                data: item.data.clone(),
                favorite: item.favorite,
                pinned: item.pinned,
                tag: item.tag.clone(),
                rich: item.rich.clone(),
            })
            .collect()
    }
    fn same(&self, item: &Item) -> bool {
        Arc::ptr_eq(&self.data, &item.data)
            && self.source == item.source
            && self.created_ms == item.created_ms
            && self.favorite == item.favorite
            && self.pinned == item.pinned
            && self.tag == item.tag
            && self.rich.as_ref().map(Arc::as_ptr) == item.rich.as_ref().map(Arc::as_ptr)
    }
    fn item(&self, id: u32) -> Result<Item> {
        let raw = match self.format {
            CF_UNICODETEXT => Raw::Text(self.data.to_vec()),
            CF_DIBV5 => Raw::Dib(self.data.to_vec()),
            CF_HDROP => Raw::Files(self.data.to_vec()),
            _ => anyhow::bail!("format"),
        };
        let content = Content::decode(raw).context("payload")?;
        let mut item = Item::from_content(id, &content);
        ensure!(
            item.data == self.data && item.format == self.format,
            "payload"
        );
        item.created_ms = self.created_ms;
        item.source = self.source;
        item.favorite = self.favorite;
        item.pinned = self.pinned;
        item.tag.clone_from(&self.tag);
        item.rich = self.rich.clone();
        if item.rich.is_some() {
            item.text_kind = super::TextKind::Plain;
        }
        Ok(item)
    }
}

type Loaded = Result<(VecDeque<Item>, Catalog), &'static str>;

fn load(path: &Path, cfg: ClipboardConfig, confirmed: bool) -> Loaded {
    let Some((encrypted, mut items, catalog)) = archive::read(path).map_err(|_| READ)? else {
        return Ok((VecDeque::new(), Catalog::default()));
    };
    // A profile copied from elsewhere or reset to defaults is not consent
    // to turn a previously protected archive into a plaintext file.
    if encrypted && !cfg.encrypt && !confirmed {
        return Err(READ);
    }
    let before = items.len();
    let expired = cutoff(now(), cfg.days);
    items.retain(|item| item.favorite || item.created_ms >= expired);
    if encrypted != cfg.encrypt || items.len() != before {
        archive::write(path, &Row::snapshot(&items), &catalog, cfg.encrypt).map_err(|_| WRITE)?;
    }
    Ok((items, catalog))
}

// The panel may be disabled or the app may quit before the first read has
// reached the UI. Merge those last copies here, without requiring another
// event loop turn and without replacing an unread archive.
fn finish_open(
    path: &Path,
    cfg: ClipboardConfig,
    rows: &[Row],
    mut catalog: Catalog,
) -> Result<()> {
    let mut items = rows
        .iter()
        .enumerate()
        .map(|(i, r)| r.item(i as u32))
        .collect::<Result<VecDeque<_>>>()?;
    if let Some((encrypted, previous, older)) = archive::read(path)? {
        ensure!(encrypted == cfg.encrypt, "mode");
        catalog.merge(older);
        merge(&mut items, previous);
    }
    let expired = cutoff(now(), cfg.days);
    items.retain(|item| item.favorite || item.created_ms >= expired);
    let mut bytes = items.iter().map(Item::bytes).sum::<usize>();
    while bytes > MAX_HISTORY || items.len() > MAX_ITEMS {
        let i = items
            .iter()
            .rposition(|r| !r.favorite && !r.pinned)
            .filter(|&i| i > 0)
            .unwrap_or(items.len() - 1);
        bytes -= items.remove(i).unwrap().bytes();
    }
    archive::write(path, &Row::snapshot(&items), &catalog, cfg.encrypt)
}

enum Job {
    Read(ClipboardConfig, bool, Sender<Loaded>),
    Write(ClipboardConfig, Vec<Row>, Catalog),
    Finish(ClipboardConfig, Vec<Row>, Catalog),
    Clear,
    Quit,
}

struct Io {
    queue: Arc<Mutex<VecDeque<Job>>>,
    wake: mpsc::SyncSender<()>,
    status: Receiver<Option<&'static str>>,
    handle: Option<JoinHandle<()>>,
}

impl Io {
    fn start(path: PathBuf) -> Result<Self> {
        let (wake, start) = mpsc::sync_channel(1);
        let (report, status) = mpsc::channel();
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let pending = queue.clone();
        let handle = thread::Builder::new()
            .name("Xoop clipboard storage".into())
            .spawn(move || {
                let mut writable = false;
                while start.recv().is_ok() {
                    loop {
                        let job = pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .pop_front();
                        let result = match job {
                            None => break,
                            Some(Job::Quit) => return,
                            Some(Job::Read(cfg, confirmed, tx)) => {
                                let loaded = load(&path, cfg, confirmed);
                                writable = loaded.is_ok();
                                let error = loaded.as_ref().err().copied();
                                let _ = tx.send(loaded);
                                error
                            }
                            Some(Job::Clear) => {
                                writable = archive::erase(&path).is_ok();
                                (!writable).then_some(CLEAR)
                            }
                            Some(Job::Write(cfg, rows, catalog)) if writable => {
                                archive::write(&path, &rows, &catalog, cfg.encrypt)
                                    .err()
                                    .map(|_| WRITE)
                            }
                            Some(Job::Finish(cfg, rows, catalog)) if writable => {
                                finish_open(&path, cfg, &rows, catalog).err().map(|_| WRITE)
                            }
                            // Never overwrite an unreadable file, even if a
                            // shutdown snapshot was queued before the read failed.
                            _ => continue,
                        };
                        let _ = report.send(result);
                    }
                }
            })?;
        Ok(Self {
            queue,
            wake,
            status,
            handle: Some(handle),
        })
    }

    fn push(&self, job: Job) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(job, Job::Clear) {
            queue.clear();
        } else if matches!(job, Job::Write(..)) && matches!(queue.back(), Some(Job::Write(..))) {
            // Only the latest complete state matters while I/O is busy.
            queue.pop_back();
        }
        queue.push_back(job);
        drop(queue);
        let _ = self.wake.try_send(());
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        self.push(Job::Quit);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Default)]
pub(super) struct Store {
    io: Option<Io>,
    active: bool,
    opening: Option<Receiver<Loaded>>,
    rows: Vec<Row>,
    catalog: Catalog,
    policy: ClipboardConfig,
    error: Option<&'static str>,
}

impl Store {
    pub fn error(&self) -> Option<&'static str> {
        self.error
    }

    fn start(&mut self, failure: &'static str) -> bool {
        if self.io.is_none() {
            self.io = crate::config::Config::path()
                .and_then(|path| Io::start(path.with_file_name("clipboard.xoop")))
                .ok();
        }
        if self.io.is_none() {
            self.error = Some(failure);
        }
        self.io.is_some()
    }

    pub fn open(&mut self, cfg: ClipboardConfig, confirmed: bool) {
        if !cfg.persist || !self.start(READ) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.policy = cfg;
        self.active = true;
        self.opening = Some(rx);
        self.io
            .as_ref()
            .unwrap()
            .push(Job::Read(cfg, confirmed, tx));
    }

    pub fn update_existing(&mut self, cfg: ClipboardConfig, confirmed: bool) {
        if cfg.persist && self.start(READ) {
            let (tx, _) = mpsc::channel();
            self.io
                .as_ref()
                .unwrap()
                .push(Job::Read(cfg, confirmed, tx));
        }
    }

    pub fn loaded(&mut self) -> Option<(VecDeque<Item>, Catalog)> {
        if let Some(io) = &self.io {
            while let Ok(status) = io.status.try_recv() {
                self.error = status;
            }
        }
        let result = match self.opening.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(READ),
        };
        self.opening = None;
        match result {
            Ok((previous, catalog)) => {
                self.rows = Row::snapshot(&previous);
                self.catalog.clone_from(&catalog);
                Some((previous, catalog))
            }
            Err(error) => {
                self.error = Some(error);
                self.active = false;
                self.rows.clear();
                self.catalog = Catalog::default();
                None
            }
        }
    }

    pub fn observe(&mut self, entries: &VecDeque<Item>, catalog: &Catalog, cfg: ClipboardConfig) {
        if !self.active || !cfg.persist {
            return;
        }
        self.policy = cfg;
        if self.rows.len() == entries.len()
            && &self.catalog == catalog
            && self
                .rows
                .iter()
                .zip(entries)
                .all(|(stored, current)| stored.same(current))
        {
            return;
        }
        self.rows = Row::snapshot(entries);
        self.catalog.clone_from(catalog);
        if self.opening.is_none() {
            self.io.as_ref().unwrap().push(Job::Write(
                cfg,
                self.rows.clone(),
                self.catalog.clone(),
            ));
        }
    }

    pub fn close(&mut self) {
        self.active = false;
        let rows = std::mem::take(&mut self.rows);
        let catalog = std::mem::take(&mut self.catalog);
        if self.opening.take().is_some() && !(rows.is_empty() && catalog.is_empty()) {
            self.io
                .as_ref()
                .unwrap()
                .push(Job::Finish(self.policy, rows, catalog));
        }
    }

    pub fn clear(&mut self, active: bool) {
        self.opening = None;
        self.rows.clear();
        self.catalog = Catalog::default();
        self.active = false;
        if self.start(CLEAR) {
            self.io.as_ref().unwrap().push(Job::Clear);
            self.active = active;
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.close();
    }
}
