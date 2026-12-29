//! WinQuickTranslate uses one transparent HWND: a stable editor and a
//! separate rounded card, with a transparent gap between them.
use super::*;
use crate::desktop::board::toolbar::symbol;
use cpui::{CursorIcon, Font, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Stamp {
    date: [u16; 3],
    time: [u16; 2],
}

impl Stamp {
    #[cfg(windows)]
    pub(super) fn now() -> Self {
        use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
        let mut t = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut t) };
        Self {
            date: [t.wYear, t.wMonth, t.wDay],
            time: [t.wHour, t.wMinute],
        }
    }
    #[cfg(not(windows))]
    pub(super) fn now() -> Self {
        // localtime_r writes into caller-owned storage on both Unix targets.
        unsafe {
            let time = libc::time(std::ptr::null_mut());
            let mut local = std::mem::MaybeUninit::uninit();
            if libc::localtime_r(&time, local.as_mut_ptr()).is_null() {
                return Self::default();
            }
            let t = local.assume_init();
            Self {
                date: [
                    (t.tm_year + 1900) as u16,
                    (t.tm_mon + 1) as u16,
                    t.tm_mday as u16,
                ],
                time: [t.tm_hour as u16, t.tm_min as u16],
            }
        }
    }

    fn label(self, today: Self, source: &str) -> String {
        let prefix = if self.date == today.date {
            format!("{:02}:{:02}", self.time[0], self.time[1])
        } else {
            format!("{:02}-{:02}", self.date[1], self.date[2])
        };
        let mut chars = source.trim().chars();
        let mut title = chars
            .by_ref()
            .take(5)
            .collect::<String>()
            .replace(['\r', '\n', '\t'], " ");
        if chars.next().is_some() {
            title.push('…');
        }
        if title.is_empty() {
            title.push_str(tr("新建翻译"));
        }
        format!("{prefix}  {title}")
    }
}

#[derive(Default)]
pub(super) struct Drawer {
    reserved: bool,
    last: Option<Instant>,
    width: f32,
}

impl Drawer {
    fn tick(&mut self, open: bool, now: Instant) {
        let Some(last) = self.last.replace(now) else {
            return;
        };
        // The reference advances by 28 DIPs each 16 ms. Derive progress from time
        // instead of frame count, including mid-animation direction changes.
        let step = now.duration_since(last).as_secs_f32() * (28. / 0.016);
        self.width = (self.width + if open { step } else { -step }).clamp(0., HISTORY_WIDTH);
    }
}

impl Panel {
    pub(super) fn reserve_history(&mut self, ui: &mut Ui<'_>) -> bool {
        if self.drawer.reserved {
            self.drawer.tick(self.sidebar, Instant::now());
        }
        let reserve = self.sidebar || self.drawer.width > 0.;
        if reserve != self.drawer.reserved {
            {
                self.left = crate::desktop::studio::floating::set_history(
                    ui,
                    reserve,
                    self.left,
                    (HISTORY_WIDTH + CARD_GAP) as usize,
                );
            }
            self.drawer.reserved = reserve;
            self.drawer.last = reserve.then(Instant::now);
            ui.request_repaint();
        }
        if self.drawer.width != if self.sidebar { HISTORY_WIDTH } else { 0. } {
            ui.request_repaint();
        }
        reserve
    }

    pub(super) fn history_ready(&self) -> bool {
        self.drawer.width == HISTORY_WIDTH && self.sidebar
    }

    pub(super) fn history(&mut self, ui: &mut Ui<'_>, text: &mut String, only: bool) {
        if only {
            self.history_body(ui, text, true);
            return;
        }
        let width = self.drawer.width;
        let slot = ui.row().w(HISTORY_WIDTH).h_fill().overflow_hidden();
        let slot = if self.left { slot.justify_end() } else { slot };
        slot.children(|ui| {
            if width > 0. {
                ui.row()
                    .h_fill()
                    .w(width)
                    .overflow_hidden()
                    .rounded(12)
                    .bordered()
                    .bg_surface()
                    .children(|ui| {
                        ui.column()
                            .w(HISTORY_WIDTH)
                            .min_w(HISTORY_WIDTH)
                            .h_fill()
                            .children(|ui| {
                                self.history_body(ui, text, false);
                            });
                    });
            }
        });
    }

    fn history_body(&mut self, ui: &mut Ui<'_>, text: &mut String, only: bool) {
        let busy = self.job.is_some() || !self.background.is_empty() || self.sessions.loading;
        let today = Stamp::now();
        let mut pick = None;
        let mut remove = None;
        let mut clear = false;
        let mut create = false;
        ui.column()
            .fill()
            .rounded(12)
            .bg_surface()
            .p(12)
            .gap(8)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(36)
                    .items_center()
                    .gap(4)
                    .children(|ui| {
                        ui.text(tr("翻译历史"))
                            .text_size(13)
                            .muted()
                            .w_fill()
                            .truncate();
                        clear = ui
                            .button(tr("清空"))
                            .ghost()
                            .small()
                            .disabled(busy)
                            .clicked();
                        if only && icon(ui, "关闭", IconName::Close, false) {
                            self.sidebar = false;
                        }
                    });
                if self.sessions.failed {
                    ui.text(tr("无法读写翻译历史")).muted().text_size(12);
                }
                create = ui
                    .button(tr("新建翻译"))
                    .icon(IconName::Plus)
                    .w_fill()
                    .disabled(self.sessions.loading)
                    .clicked();
                ui.scroll().fill().pr(6).gap(4).children(|ui| {
                    for (i, e) in self.history.iter().enumerate() {
                        let first = e
                            .previous
                            .first()
                            .map_or(e.source.as_str(), |(source, _)| source.as_str());
                        let title = e.stamp.label(today, first);
                        let selected = self.session == Some(i);
                        let mouse = ui.pointer();
                        let mut deleting = false;
                        let response = ui
                            .canvas(Sizing::FILL, 32.)
                            .track_pointer()
                            .aria_label(&title)
                            .paint(|p| {
                                let (w, h) = p.size();
                                let response = p.response();
                                let r = response.rect();
                                let hover = response.hovered() && !busy;
                                deleting = hover
                                    && mouse.is_some_and(|(x, y)| {
                                        Rect::new(r.right() - 24., r.y + 6., 20., 20.)
                                            .contains(x, y)
                                    });
                                if selected {
                                    p.rounded(
                                        Rect::new(0., 0., w, h),
                                        6.,
                                        p.theme().accent.alpha(0.18),
                                    );
                                }
                                let fg = if selected {
                                    p.theme().foreground
                                } else {
                                    p.theme().muted_foreground
                                };
                                let font = Font::ui(13.);
                                let max = (w - if hover { 30. } else { 12. }).max(0.);
                                let mut label = title.clone();
                                if p.measure(font, &label) > max {
                                    while !label.is_empty()
                                        && p.measure(font, &label) + p.measure(font, "…") > max
                                    {
                                        label.pop();
                                    }
                                    label.push('…');
                                }
                                p.text(font, (6., 9.), label, fg);
                                if hover {
                                    let col = if deleting {
                                        p.theme().danger
                                    } else {
                                        p.theme().muted_foreground
                                    };
                                    symbol(p, '\u{e65b}', (w - 14., 16.), 16., col);
                                }
                            });
                        if response.hovered() && !busy {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if response.clicked() && !busy {
                            if deleting {
                                remove = Some(i);
                            } else {
                                pick = Some(i);
                            }
                        }
                    }
                });
            });
        if busy && !create {
            return;
        }
        if let Some(i) = remove {
            self.remove_session(i, text);
            ui.request_repaint();
        } else if clear || create {
            let Some(route) = self.current.as_ref().map(|d| d.route) else {
                return;
            };
            text.clear();
            self.set(route, text);
            if clear {
                self.history.clear();
                self.sessions.changed(&self.history);
            }
            if create {
                self.start_session();
                self.sidebar = false;
            }
            ui.request_repaint();
        } else if let Some(i) = pick {
            let route = self.history[i].route;
            text.clear();
            self.set(route, text);
            self.session = Some(i);
            self.sidebar = false;
            ui.request_repaint();
        }
    }

    pub(super) fn remove_session(&mut self, i: usize, text: &mut String) {
        if i >= self.history.len() {
            return;
        }
        let item = self.history.remove(i);
        self.sessions.changed(&self.history);
        match self.session {
            Some(active) if active == i => {
                text.clear();
                self.set(item.route, text);
            }
            Some(active) if active > i => self.session = Some(active - 1),
            _ => {}
        }
    }

    pub(super) fn start_session(&mut self) {
        if let Some(i) = self.history.iter().position(|e| e.source.is_empty()) {
            self.session = Some(i);
        } else if let Some(draft) = self.current.clone() {
            self.history.insert(0, draft);
            self.history.truncate(30);
            self.sessions.changed(&self.history);
            self.session = Some(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sidebar_reverses_without_resizing_the_host_mid_animation() {
        let mut drawer = Drawer::default();
        let now = Instant::now();
        drawer.tick(true, now);
        drawer.tick(true, now + Duration::from_millis(32));
        assert!((drawer.width - 56.).abs() < 0.01);
        drawer.tick(false, now + Duration::from_millis(48));
        assert!((drawer.width - 28.).abs() < 0.01);
        drawer.tick(true, now + Duration::from_millis(250));
        assert_eq!(drawer.width, HISTORY_WIDTH);
        drawer.tick(false, now + Duration::from_millis(500));
        assert_eq!(drawer.width, 0.);
    }
    #[test]
    fn timestamp_rolls_over_at_local_midnight_and_title_is_unicode_safe() {
        let stamp = Stamp {
            date: [2026, 1, 1],
            time: [8, 3],
        };
        assert_eq!(stamp.label(stamp, "2026🫐hello"), "08:03  2026🫐…");
        assert_eq!(stamp.label(Stamp::default(), "hello"), "01-01  hello");
    }
}
