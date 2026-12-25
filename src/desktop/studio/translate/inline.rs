//! Translation belongs to the active OCR selection. Dropping this task
//! cancels its job and disconnects the receiver before another crop can use it.
#[path = "flow.rs"]
pub(in crate::desktop::studio) mod flow;
use super::*;
use cpui::{Rect, Style};

pub(in crate::desktop::studio) struct Inline {
    provider: u8,
    preferred: Option<(usize, usize)>,
    route: Option<Route>,
    missing: u64,
    job: Option<Job>,
    error: Option<&'static str>,
    done: bool,
    started: Option<Instant>,
}

use super::language::for_capture as direction;

// On a one-line crop the toolbar can sit directly below the text.
// Keep the download action reachable, even at the edge of a monitor.
fn prompt_bounds((w, h): (f32, f32), area: Rect, bar: Rect, actionable: bool) -> Rect {
    let width = (w - 12.).clamp(1., 316.);
    let height = if actionable { 70. } else { 40. };
    let x = (area.x + (area.w - width) * 0.5).clamp(0., (w - width).max(0.));
    let y = (area.y + (area.h - height) * 0.5).clamp(0., (h - height).max(0.));
    let mut bounds = Rect::new(x, y, width, height);
    let overlap = bounds.intersect(bar);
    if overlap.w > 0. && overlap.h > 0. {
        let above = bar.y - height - 6.;
        let below = bar.y + bar.h + 6.;
        if above >= 0. && (below + height > h || (above - y).abs() <= (below - y).abs()) {
            bounds.y = above;
        } else if below + height <= h {
            bounds.y = below;
        }
    }
    bounds
}

impl Inline {
    pub fn new(preferred: Option<(usize, usize)>) -> Self {
        Self {
            provider: services::selected(),
            preferred,
            route: None,
            missing: 0,
            job: None,
            error: None,
            done: false,
            started: None,
        }
    }

    pub fn pair(&self) -> Option<(usize, usize)> {
        self.route.map(|r| (r.0, r.1)).or(self.preferred)
    }
    pub fn waiting_for_ocr(&self) -> bool {
        self.route.is_none() && !self.done
    }

    pub fn start(&mut self, text: String, wake: cpui::Waker) {
        let route = direction(&text, self.preferred);
        self.route = Some(route);
        if text.trim().is_empty() || text.chars().count() > 5000 {
            self.error = Some(if text.trim().is_empty() {
                "未识别到文字"
            } else {
                "翻译文字过长"
            });
            self.done = true;
            return;
        }
        let changed = self.update_service(services::selected(), route, &text);
        if !changed && self.missing == 0 {
            self.launch(text, wake);
        }
    }

    // Re-evaluate the install/retry action when switching services during
    // OCR. Do not send the crop to a newly selected service without a click.
    fn update_service(&mut self, provider: u8, route: Route, text: &str) -> bool {
        let changed = self.provider != provider;
        self.provider = provider;
        self.missing = services::missing(provider, route, text);
        self.error = None;
        changed
    }

    fn launch(&mut self, text: String, wake: cpui::Waker) {
        let Some(route) = self.route else { return };
        if online::missing_credentials(self.provider) {
            self.error = Some("请先配置翻译服务");
            return;
        }
        self.job = Job::launch(self.provider, route, text, self.missing != 0, wake).ok();
        self.error = self.job.is_none().then_some("翻译失败");
        self.started = Some(Instant::now());
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn translating(&self) -> bool {
        self.job.as_ref().is_some_and(|job| !job.install)
    }
    pub fn sweep(&self) -> Option<Duration> {
        self.started
            .filter(|_| self.translating())
            .map(|t| t.elapsed())
    }

    pub fn poll(&mut self) -> Option<String> {
        let job = self.job.as_ref()?;
        let result = job.result()?;
        let install = job.install;
        self.job = None;
        match result {
            Ok((out, partial)) => {
                self.error = partial.then_some("部分内容未翻译");
                self.started = partial.then(Instant::now);
                self.done = true;
                Some(out)
            }
            Err(err) => {
                if let Some(route) = self.route {
                    self.missing = services::missing(self.provider, route, "");
                }
                if self.provider == 0 && err.is::<engine::NeedsRepair>() {
                    // The native runtime may have installed correctly but
                    // need a second package for this host. Ask before fetching.
                    self.missing = self.missing.max(1);
                    self.error = None;
                    return None;
                }
                self.error = Some(if err.is::<engine::NeedsNode>() {
                    "Node.js ≥ 18"
                } else if install && self.missing > 0 {
                    "下载失败"
                } else if self.provider != 0 {
                    "翻译服务不可用"
                } else {
                    "翻译失败"
                });
                None
            }
        }
    }

    pub fn prompt(&self, size: (f32, f32), area: Rect, bar: Rect) -> Option<Rect> {
        self.route?;
        if self.translating()
            || self.done
                && (self.error.is_none()
                    || self
                        .started
                        .is_some_and(|t| t.elapsed() >= Duration::from_secs(3)))
        {
            return None;
        }
        Some(prompt_bounds(
            size,
            area,
            bar,
            self.job.is_none() && !self.done,
        ))
    }

    // A missing model requires the same explicit download as the translation
    // window. Nothing from the selection goes into a download request.
    pub fn controls(
        &mut self,
        ui: &mut Ui<'_>,
        area: Rect,
        bar: Rect,
        text: impl FnOnce() -> String,
    ) {
        let Some(route) = self.route else { return };
        let selected = services::selected();
        if !self.done && self.job.is_none() && self.provider != selected {
            self.update_service(selected, route, &text());
            ui.waker().wake();
            ui.request_repaint();
            return;
        }
        let Some(bounds) = self.prompt(ui.window_size(), area, bar) else {
            return;
        };
        if self.done
            && let Some(since) = self.started
        {
            ui.request_repaint_after(Duration::from_secs(3).saturating_sub(since.elapsed()));
        }
        let target = &LANGUAGES[route.1].label;
        let mut submit = false;
        ui.container(
            Style::stack()
                .absolute()
                .left(bounds.x)
                .top(bounds.y)
                .size(bounds.w, bounds.h),
        )
        .children(|ui| {
            ui.column()
                .fill()
                .center()
                .p(9)
                .gap(4)
                .bg_muted()
                .rounded_lg()
                .children(|ui| {
                    if let Some(job) = &self.job {
                        let status = tr(if job.install {
                            "下载中…"
                        } else {
                            "翻译中…"
                        });
                        ui.text(format!("{status}  {target}"));
                    } else {
                        if let Some(error) = self.error {
                            ui.text(tr(error));
                        } else {
                            ui.text(format!("{}  →  {target}", LANGUAGES[route.0].label));
                        }
                        if !self.done {
                            let label = if self.missing > 0 {
                                download_label(self.missing)
                            } else {
                                tr("重试").to_owned()
                            };
                            submit = ui.button(label).primary().small().clicked();
                        }
                    }
                });
        });
        if submit {
            self.launch(text(), ui.waker());
            ui.waker().wake();
            ui.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_pack_prompt_avoids_toolbar_on_single_line_crops() {
        for (area_y, bar_y) in [(0., 24.), (150., 174.), (460., 410.)] {
            let bar = Rect::new(0., bar_y, 720., 42.);
            let area = Rect::new(280., area_y, 110., 20.);
            for actionable in [true, false] {
                let prompt = prompt_bounds((720., 480.), area, bar, actionable);
                assert!(prompt.y >= 0. && prompt.y + prompt.h <= 480.);
                assert!(prompt.y + prompt.h <= bar.y || prompt.y >= bar.y + bar.h);
            }
        }
    }

    #[test]
    fn inline_keeps_selected_target_instead_of_guessing_it_from_pixels() {
        let fr = LANGUAGES.iter().position(|l| l.code == "fr").unwrap();
        assert_eq!(direction("Hello!", Some((0, fr))), Route(0, fr));
        assert_eq!(direction("你好", Some((1, fr))), Route(1, fr));
        for old in [None, Some((1, 1)), Some((usize::MAX, 0))] {
            assert_eq!(direction("Hello!", old), initial("Hello!"));
        }
    }

    #[test]
    fn switching_service_discards_previous_download_and_requires_an_explicit_retry() {
        let mut task = Inline::new(Some((0, 1)));
        task.provider = 0;
        task.route = Some(Route(0, 1));
        task.missing = 42000;
        task.error = Some("下载失败");
        assert!(task.update_service(3, Route(0, 1), "Hello"));
        assert_eq!(task.provider, 3);
        assert_eq!(task.missing, 0);
        assert!(task.error.is_none());
        assert!(!task.running() && !task.done);
    }

    #[test]
    fn a_missing_fallback_prompts_instead_of_reporting_a_failed_download() {
        let mut task = Inline::new(Some((0, 1)));
        task.provider = 0;
        task.route = Some(Route(0, 1));
        let (tx, recv) = mpsc::channel();
        task.job = Some(Job {
            stop: Arc::new(AtomicBool::new(false)),
            recv,
            install: true,
        });
        tx.send(Err(engine::NeedsRepair.into())).unwrap();
        assert!(task.poll().is_none());
        assert!(task.error.is_none() && !task.running() && !task.done);
        assert!(task.missing > 0);
    }

    #[test]
    fn translation_only_delivers_once_and_cancels_when_selection_closes() {
        let mut task = Inline::new(Some((0, 1)));
        let (tx, recv) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        task.job = Some(Job {
            stop: stop.clone(),
            recv,
            install: false,
        });
        assert!(task.poll().is_none());
        tx.send(Ok(("你好\n世界".to_owned(), false))).unwrap();
        assert_eq!(task.poll().as_deref(), Some("你好\n世界"));
        assert!(task.poll().is_none());
        assert!(stop.load(Ordering::Relaxed));
        let (tx, recv) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        task.job = Some(Job {
            stop: stop.clone(),
            recv,
            install: false,
        });
        drop(task);
        assert!(stop.load(Ordering::Relaxed));
        assert!(tx.send(Ok(("late".into(), false))).is_err());
    }
}
