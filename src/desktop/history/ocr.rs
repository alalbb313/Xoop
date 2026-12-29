//! Session-only OCR text for clipboard search. Never persisted or pasted.
use super::{CF_DIBV5, Filter, Item, decode_dib};
use crate::desktop::capture::{OcrOptions, ocr_revision};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

const DEBOUNCE: Duration = Duration::from_millis(160);
const MAX_CHARS: usize = 20_000;
// WinRT OCR can still be finishing a call after the panel has closed. Never
// admit a second image until it returns, including across panel sessions.
static RUNNING: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
const START_ERROR: &str = "无法启动 Windows 文字识别";
#[cfg(unix)]
const START_ERROR: &str = "文字识别失败";

struct Permit;
impl Permit {
    fn acquire() -> Option<Self> {
        RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release);
    }
}

fn normalize(text: &str) -> String {
    // Windows OCR inserts spaces between some CJK words and across line wraps.
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .take(MAX_CHARS)
        .collect()
}

enum ResultText {
    Indexed(String),
    Unavailable(&'static str),
}

fn recognize(bytes: Arc<[u8]>) -> ResultText {
    let Some(image) = decode_dib(&bytes) else {
        return ResultText::Indexed(String::new());
    };
    drop(bytes);
    match super::super::capture::clipboard_ocr(&image) {
        Ok(text) => ResultText::Indexed(normalize(&text)),
        Err(error) => {
            const INSTALL: &str = "请在 Windows 语言设置中安装文字识别语言包";
            const START: &str = "无法启动 Windows 文字识别";
            match error.to_string().as_str() {
                INSTALL => ResultText::Unavailable(INSTALL),
                START => ResultText::Unavailable(START),
                // Empty or unreadable images should not block later ones.
                _ => ResultText::Indexed(String::new()),
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Index {
    preference: Option<(OcrOptions, usize)>,
    // One entry per live image. Empty strings cache completed misses.
    texts: HashMap<u32, String>,
    live: HashSet<u32>,
    pending: Option<(u32, Receiver<ResultText>)>,
    query: String,
    needle: String,
    due: Option<Instant>,
    unavailable: Option<&'static str>,
}

pub(super) struct Results {
    pub rows: Vec<usize>,
    pub reset: bool,
    pub retry: Option<Duration>,
    pub unavailable: Option<&'static str>,
}

impl Index {
    pub fn rekey(&mut self, previous: u32, next: u32) {
        if let Some(text) = self.texts.remove(&previous) {
            self.texts.insert(next, text);
        }
        if let Some((id, _)) = self.pending.as_mut()
            && *id == previous
        {
            *id = next;
        }
    }

    pub fn retain(&mut self, items: &VecDeque<Item>) {
        if self.texts.is_empty() && self.pending.is_none() {
            return;
        }
        self.live.clear();
        self.live.extend(
            items
                .iter()
                .filter(|entry| entry.format == CF_DIBV5)
                .map(|entry| entry.id),
        );
        let live = &self.live;
        self.texts.retain(|id, _| live.contains(id));
        if self
            .pending
            .as_ref()
            .is_some_and(|(id, _)| !live.contains(id))
        {
            self.pending = None;
        }
    }

    fn sync_engine(&mut self, options: OcrOptions, revision: usize) {
        let preference = (options, revision);
        if self
            .preference
            .replace(preference)
            .is_some_and(|p| p != preference)
        {
            // Text, misses and initialization errors all belong to the old
            // engine. Disconnect any outstanding reply before polling it.
            self.texts.clear();
            self.pending = None;
            self.unavailable = None;
        }
    }

    fn poll(&mut self) {
        self.sync_engine(OcrOptions::default(), ocr_revision());
        let Some((id, rx)) = &self.pending else {
            return;
        };
        match rx.try_recv() {
            Ok(ResultText::Indexed(text)) => {
                self.texts.insert(*id, text);
            }
            Ok(ResultText::Unavailable(message)) => self.unavailable = Some(message),
            Err(TryRecvError::Disconnected) => self.unavailable = Some(START_ERROR),
            Err(TryRecvError::Empty) => return,
        }
        self.pending = None;
    }

    fn request(&mut self, item: &Item, now: Instant) -> Option<Duration> {
        if self.unavailable.is_some() {
            return None;
        }
        if let Some(deadline) = self.due
            && deadline > now
        {
            return Some(deadline - now);
        }
        if self.pending.is_none()
            && let Some(permit) = Permit::acquire()
        {
            let (tx, rx) = mpsc::sync_channel(1);
            let bytes = item.data.clone();
            if thread::Builder::new()
                .name("Xoop clipboard OCR".into())
                .spawn(move || {
                    let _permit = permit;
                    let _ = tx.send(recognize(bytes));
                })
                .is_err()
            {
                self.unavailable = Some(START_ERROR);
                return None;
            }
            self.pending = Some((item.id, rx));
        }
        Some(Duration::from_millis(65))
    }

    pub fn background(&mut self, items: &VecDeque<Item>, now: Instant) {
        self.poll();
        if self.pending.is_none()
            && self.unavailable.is_none()
            && let Some(entry) = items
                .iter()
                .find(|e| e.format == CF_DIBV5 && !self.texts.contains_key(&e.id))
        {
            self.request(entry, now);
        }
    }

    pub fn search(
        &mut self,
        items: &VecDeque<Item>,
        filter: Filter,
        query: &str,
        now: Instant,
        auto_ocr: bool,
    ) -> Results {
        if !auto_ocr {
            self.pending = None;
            self.texts.clear();
            self.unavailable = None;
        }
        let reset = query != self.query;
        if reset {
            if query.is_empty() {
                self.query.clear();
                self.needle.clear();
                self.due = None;
            } else {
                self.query = query.to_string();
                self.needle = normalize(query);
                self.due = Some(now + DEBOUNCE);
            }
        }
        self.retain(items);
        self.poll();
        let mut rows = Vec::new();
        let mut next = None;
        for (i, entry) in items.iter().enumerate() {
            if !filter.includes(entry) {
                continue;
            }
            if entry.matches(query) {
                rows.push(i);
            } else if auto_ocr && entry.format == CF_DIBV5 && !self.needle.is_empty() {
                match self.texts.get(&entry.id) {
                    Some(text) if text.contains(&self.needle) => rows.push(i),
                    None if next.is_none() => next = Some(entry),
                    _ => {}
                }
            }
        }
        rows.sort_by_key(|i| !items[*i].pinned);
        let retry = next.and_then(|entry| self.request(entry, now));
        Results {
            rows,
            reset,
            retry,
            unavailable: next.and(self.unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::history::{Content, History};

    fn image(id: u32) -> Item {
        Item::from_content(id, &Content::Image(image::RgbaImage::new(8, 4)))
    }

    #[test]
    fn indexing_only_starts_after_a_query_for_visible_images_settles() {
        let items = VecDeque::from([image(1)]);
        let mut index = Index::default();
        let now = Instant::now();
        assert!(
            index
                .search(&items, Filter::All, "", now, true)
                .retry
                .is_none()
        );
        assert!(
            index
                .search(&items, Filter::Text, "abc", now, true)
                .retry
                .is_none()
        );
        assert!(
            index
                .search(&items, Filter::Images, "8 × 4", now, true)
                .retry
                .is_none()
        );
        let first = index.search(&items, Filter::Images, "abcd", now, true);
        assert_eq!(first.retry, Some(DEBOUNCE));
        let typed = index.search(&items, Filter::Images, "abcde", now + DEBOUNCE / 2, true);
        assert_eq!(typed.retry, Some(DEBOUNCE));
        assert!(index.pending.is_none());
        assert_eq!(normalize(&"a".repeat(25_000)).len(), MAX_CHARS);
    }

    #[test]
    fn retaining_live_images_discards_text_ids_and_stale_pending_work() {
        let mut items = VecDeque::from([
            image(2),
            Item::from_content(1, &Content::Text("text".into())),
        ]);
        let mut index = Index::default();
        index.texts.insert(1, "old".into());
        index.texts.insert(2, "live".into());
        let (tx, rx) = mpsc::sync_channel(1);
        index.pending = Some((3, rx));
        index.retain(&items);
        assert_eq!(index.texts.len(), 1);
        assert_eq!(index.texts[&2], "live");
        assert!(tx.send(ResultText::Indexed(String::new())).is_err());
        items.clear();
        index.retain(&items);
        assert!(index.texts.is_empty());
    }

    #[test]
    fn recognition_updates_search_only_and_never_resurrects_removed_images() {
        let mut items = VecDeque::from([image(1), image(2)]);
        let mut index = Index::default();
        let now = Instant::now();
        let (tx, rx) = mpsc::sync_channel(1);
        index.pending = Some((1, rx));
        tx.send(ResultText::Indexed(normalize("FoO\n图 片")))
            .ok()
            .unwrap();
        let matches = index.search(&items, Filter::All, "foo图片", now, true);
        assert_eq!(matches.rows, vec![0]);
        assert_eq!(items[0].title, "8 × 4");
        assert!(!items[0].matches("foo"));
        assert!(matches!(items[0].content(), Some(Content::Image(_))));
        let (tx, rx) = mpsc::sync_channel(1);
        index.pending = Some((2, rx));
        items.pop_back();
        index.retain(&items);
        assert!(tx.send(ResultText::Indexed("late".into())).is_err());
        index.rekey(1, 4);
        items[0].id = 4;
        let copied = index.search(&items, Filter::All, "图片", now, true);
        assert_eq!(copied.rows, vec![0]);
        assert!(copied.retry.is_none());
        index.search(&items, Filter::All, "", now, true);
        assert!(index.texts.contains_key(&4));
        let disabled = index.search(&items, Filter::All, "图片", now, false);
        assert!(disabled.retry.is_none() && disabled.rows.is_empty());
        assert!(index.texts.is_empty());
    }

    #[test]
    fn changing_ocr_engine_retries_misses_and_discards_late_results() {
        let mut index = Index::default();
        let options = OcrOptions {
            preference: 1,
            locale: "en",
        };
        index.sync_engine(options, 0);
        index.texts.insert(1, "previous".into());
        index.texts.insert(2, String::new());
        index.unavailable = Some("unavailable");
        let (tx, rx) = mpsc::sync_channel(1);
        index.pending = Some((3, rx));
        index.sync_engine(options, 0);
        assert_eq!(index.texts.len(), 2);
        assert!(index.pending.is_some());
        index.sync_engine(
            OcrOptions {
                preference: 2,
                ..options
            },
            0,
        );
        assert!(index.texts.is_empty());
        assert!(index.unavailable.is_none());
        assert!(tx.send(ResultText::Indexed("late".into())).is_err());
    }

    #[test]
    fn installing_models_and_changing_locale_retry_passive_misses() {
        let mut index = Index::default();
        let options = OcrOptions {
            preference: 1,
            locale: "en",
        };
        index.sync_engine(options, 0);
        index.texts.insert(42, String::new());
        index.sync_engine(options, 1);
        assert!(index.texts.is_empty());
        index.texts.insert(42, String::new());
        index.sync_engine(
            OcrOptions {
                locale: "ja",
                ..options
            },
            1,
        );
        assert!(index.texts.is_empty());
    }

    #[test]
    fn disabling_history_drops_the_index_and_invalidates_inflight_results() {
        let mut history = History::default();
        let index = Arc::new(std::sync::Mutex::new(Index::default()));
        history.index = Some(Arc::downgrade(&index));
        let (tx, rx) = mpsc::sync_channel(1);
        index.lock().unwrap().texts.insert(3, "memory".into());
        index.lock().unwrap().pending = Some((4, rx));
        history.set_enabled(false);
        assert!(index.lock().unwrap().texts.is_empty());
        assert!(tx.send(ResultText::Indexed("stale".into())).is_err());
        assert!(history.index.is_none());
    }
}
