//! One job per selected service. Switching away does not give the new
//! service any text. Requests keep their submitted route and provider.
use super::*;
use crate::desktop::{TRANSLATORS, provider_index};
use std::cell::Cell;

thread_local! { static SELECTED: Cell<u8> = const { Cell::new(0) }; }
pub(super) fn selected() -> u8 {
    SELECTED.get()
}
fn normalized(id: u8) -> u8 {
    if id <= 8 { id } else { 0 }
}

pub(super) fn missing(provider: u8, route: Route, text: &str) -> u64 {
    if normalized(provider) == 0 {
        language::missing(route, text)
    } else {
        0
    }
}
pub(super) fn run(
    provider: u8,
    route: Route,
    text: &str,
    install: bool,
    stop: &AtomicBool,
) -> Result<Translation> {
    let local = |install| {
        language::translate(route, text, |batch| {
            engine::run(route, batch, install, stop)
        })
    };
    if normalized(provider) == 0 {
        return Ok((local(install)?, false));
    }
    let mut partial = false;
    let result = language::translate_rows(route, text, |batch| {
        let outcome = online::translate(provider, route, batch, stop)?;
        partial = outcome.partial;
        Ok(outcome.text)
    });
    match result {
        Ok(out) => Ok((out, partial)),
        Err(_)
            if provider == 6
                && !stop.load(Ordering::Relaxed)
                && language::missing(route, text) == 0 =>
        {
            Ok((local(false)?, false))
        }
        Err(e) => Err(e),
    }
}

impl Panel {
    pub(in crate::desktop::studio) fn apply_provider(&mut self, code: u8) {
        if !self.provider_changed {
            self.switch_service(normalized(code));
        }
        SELECTED.set(self.provider);
    }
    pub(in crate::desktop::studio) fn take_provider(&mut self) -> Option<u8> {
        std::mem::take(&mut self.provider_changed).then_some(self.provider)
    }
    pub(in crate::desktop::studio) fn use_dictionary(&mut self, enabled: bool) {
        if !enabled {
            self.lookup = None;
        }
        self.dict_enabled = enabled;
    }

    fn switch_service(&mut self, code: u8) {
        if code == self.provider {
            return;
        }
        if let (Some(job), Some(entry)) = (self.job.take(), self.outgoing.take()) {
            self.background.push((self.provider, job, entry));
        }
        self.provider = code;
        if let Some(i) = self.background.iter().position(|(id, _, _)| *id == code) {
            let (_, job, entry) = self.background.remove(i);
            self.job = Some(job);
            self.outgoing = Some(entry);
        }
        self.error = None;
        self.lookup = None;
        if let Some(entry) = &self.current {
            self.missing = missing(code, entry.route, &entry.source);
        }
    }

    pub(super) fn poll_background(&mut self) {
        let mut i = 0;
        while i < self.background.len() {
            let Some(result) = self.background[i].1.result() else {
                i += 1;
                continue;
            };
            let (_, job, mut entry) = self.background.remove(i);
            match result {
                Ok((text, partial)) => {
                    if partial {
                        self.notice = Some((Instant::now(), "部分内容未翻译"));
                    }
                    entry.translated = text;
                    self.complete_bubble(&job.stop, entry);
                }
                Err(_) => {
                    self.remove_bubble(&job.stop);
                    self.notice = Some((Instant::now(), "翻译服务不可用"));
                    if self.restore.is_none()
                        && self.current.as_ref().is_some_and(|e| e.source.is_empty())
                    {
                        self.restore = Some(entry);
                    }
                }
            }
        }
    }
    pub(super) fn provider_menu(&mut self, ui: &mut Ui<'_>, width: f32) {
        let mut selected = provider_index(self.provider);
        let options = [1usize, 2, 3, 4, 5, 0, 6].map(|i| (i, tr(TRANSLATORS[i])));
        let hint = match selected {
            0 => "离线翻译",
            6 => "自动选择会依次尝试在线服务。",
            _ => "在线服务会接收待译文字",
        };
        ui.select(&mut selected, &options)
            .w(if width < 350. { 88. } else { 100. })
            .tooltip(tr(hint));
        let code = if selected == 4 {
            let mut tone = match self.provider {
                7 | 8 => self.provider,
                _ => 4,
            };
            ui.select(
                &mut tone,
                &[(4, tr("标准")), (7, tr("非正式")), (8, tr("正式"))],
            )
            .w(88.)
            .tooltip(tr("语气"));
            tone
        } else {
            selected as u8
        };
        if code != self.provider {
            self.switch_service(code);
            self.provider_changed = true;
            SELECTED.set(code);
            if code != 0 {
                self.notice = Some((
                    Instant::now(),
                    if code == 6 {
                        "自动选择会依次尝试在线服务。"
                    } else {
                        "在线服务会接收待译文字"
                    },
                ));
            }
            ui.waker().wake();
            ui.request_repaint();
        }
    }
}

// Requests are painted in submission order, even when the network returns
// them out of order. An Arc identifies a single request across provider changes.
pub(super) struct Bubble {
    pub token: Arc<AtomicBool>,
    pub provider: u8,
    pub install: bool,
    pub entry: Entry,
}
impl Panel {
    pub(super) fn schedule_bubble(&mut self, entry: &Entry) {
        if let Some(job) = self.job.as_ref() {
            self.bubbles.push_back(Bubble {
                token: job.stop.clone(),
                provider: self.provider,
                install: job.install,
                entry: entry.clone(),
            });
        }
    }
    pub(super) fn complete_bubble(&mut self, key: &Arc<AtomicBool>, entry: Entry) {
        if let Some(slot) = self
            .bubbles
            .iter_mut()
            .find(|row| Arc::ptr_eq(&row.token, key))
        {
            slot.entry = entry;
            self.flush_bubbles();
        } else {
            // A panel restored from an older single-request state.
            self.commit(entry);
        }
    }
    pub(super) fn remove_bubble(&mut self, key: &Arc<AtomicBool>) {
        self.bubbles.retain(|row| !Arc::ptr_eq(&row.token, key));
        self.flush_bubbles();
    }
    pub(super) fn cancel_bubble(&mut self, key: Arc<AtomicBool>) {
        let restore = if self
            .job
            .as_ref()
            .is_some_and(|job| Arc::ptr_eq(&job.stop, &key))
        {
            self.job = None;
            self.outgoing.take()
        } else {
            self.background
                .iter()
                .position(|(_, job, _)| Arc::ptr_eq(&job.stop, &key))
                .map(|i| self.background.remove(i).2)
        };
        if self
            .current
            .as_ref()
            .is_some_and(|draft| draft.source.is_empty())
        {
            self.restore = restore;
        }
        self.remove_bubble(&key);
    }
    fn flush_bubbles(&mut self) {
        while self
            .bubbles
            .front()
            .is_some_and(|b| !b.entry.translated.is_empty())
        {
            if let Some(b) = self.bubbles.pop_front() {
                self.commit(b.entry);
            }
        }
    }
    pub(super) fn finish_bubbles(&mut self) {
        self.bubbles.retain(|b| !b.entry.translated.is_empty());
        self.flush_bubbles();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completion_does_not_reorder_conversations() {
        let mut panel = Panel::default();
        panel.set(Route(0, 1), "");
        let mut keys = Vec::new();
        for word in ["first", "second"] {
            let key = Arc::new(AtomicBool::new(false));
            let mut entry = panel.current.clone().unwrap();
            entry.source = word.into();
            panel.bubbles.push_back(Bubble {
                provider: 3,
                token: key.clone(),
                install: false,
                entry,
            });
            keys.push(key);
        }
        let mut second = panel.bubbles[1].entry.clone();
        second.translated = "2".into();
        panel.complete_bubble(&keys[1], second);
        assert!(panel.history.is_empty());
        let mut first = panel.bubbles[0].entry.clone();
        first.translated = "1".into();
        panel.complete_bubble(&keys[0], first);
        assert!(panel.bubbles.is_empty());
        let session = panel.active().unwrap();
        assert_eq!(
            session.previous,
            vec![(String::from("first"), String::from("1"))]
        );
        assert_eq!(session.translated, "2");
    }
    #[test]
    fn invalid_settings_never_select_a_network_provider() {
        for id in 9..=u8::MAX {
            assert_eq!(normalized(id), 0);
        }
        assert_eq!(provider_index(7), 4);
        assert_eq!(provider_index(8), 4);
    }
    #[test]
    fn tones_retain_the_identity_of_an_in_flight_job() {
        let mut p = Panel::default();
        p.switch_service(7);
        p.set(Route(0, 1), "working");
        let (sender, recv) = mpsc::channel();
        p.job = Some(Job {
            stop: Arc::new(AtomicBool::new(false)),
            recv,
            install: false,
        });
        p.outgoing = p.current.clone();
        p.switch_service(8);
        assert!(p.job.is_none());
        assert_eq!(p.background.len(), 1);
        p.switch_service(7);
        assert!(p.job.is_some());
        assert!(p.background.is_empty());
        drop(sender);
    }
    #[test]
    fn changing_service_does_not_send_the_current_draft() {
        let mut p = Panel::default();
        p.set(Route(0, 1), "draft");
        p.switch_service(3);
        assert!(p.job.is_none() && p.background.is_empty());
        assert_eq!(p.current.as_ref().unwrap().source, "draft");
        assert_eq!(p.missing, 0);
    }
}
