//! Window picking operates on the same frozen desktop as the capture. Only
//! physical rectangles cross back from the accessibility worker. No window
//! styles, pointer captures, or contents are changed during hit testing.
use super::{WindowFrame, WindowHit, window_hit};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod anchors;
#[cfg(windows)]
mod native;
mod tree;
mod worker;

#[cfg(unix)]
mod native {
    use super::{Query, Response, WindowFrame, tree};
    use crate::desktop::capture::unix;
    pub(super) struct Inspector;

    impl Inspector {
        pub(super) fn new() -> Self {
            Self
        }
        pub(super) fn inspect(
            &mut self,
            query: Query,
            current: impl Fn() -> bool,
            _progress: impl FnMut(&[WindowFrame]),
        ) -> Response {
            let path = if let Some(hit) = query.hit
                && current()
            {
                tree::path(query.root, unix::element_frames(hit, query.at), query.at)
            } else {
                vec![query.root]
            };
            Response {
                query,
                path,
                retry: false,
            }
        }
    }
}

type Point = (i32, i32);
const DWELL: Duration = Duration::from_millis(80);
const REFINE_LIMIT: u8 = 5;

fn contains((l, t, r, b): WindowFrame, (x, y): Point) -> bool {
    l <= x && x < r && t <= y && y < b
}

fn intersection(a: WindowFrame, b: WindowFrame) -> WindowFrame {
    (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3))
}

fn nested(parent: WindowFrame, child: WindowFrame, point: Point) -> Option<WindowFrame> {
    let candidate = intersection(parent, child);
    (contains(candidate, point)
        && candidate.2.saturating_sub(candidate.0) >= 5
        && candidate.3.saturating_sub(candidate.1) >= 5)
        .then_some(candidate)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Query {
    seq: u64,
    hit: Option<WindowHit>,
    at: Point,
    root: WindowFrame,
    attempt: u8,
}

struct Response {
    query: Query,
    path: Vec<WindowFrame>,
    retry: bool,
}

#[derive(Default)]
pub(in crate::desktop) struct Picker {
    worker: Option<worker::Worker>,
    query: Option<Query>,
    monitor: Option<WindowFrame>,
    deadline: Option<Instant>,
    last_sent: Option<Instant>,
    path: Vec<WindowFrame>,
    level: usize,
    lock: Option<WindowFrame>,
}

impl Picker {
    // CPUI's scroll is positive downwards. Up selects the parent, down
    // returns to the more specific child. Hold that choice inside the child.
    fn choose(&mut self, scroll: f32) -> Option<WindowFrame> {
        let fine = self.level;
        if scroll < 0. {
            self.level = self.level.saturating_sub(1);
        } else if scroll > 0. && self.level + 1 < self.path.len() {
            self.level += 1;
        }
        if fine != self.level {
            self.lock = self.path.get(fine.max(self.level)).copied();
            self.deadline = None;
        }
        self.path.get(self.level).copied()
    }

    fn track(&mut self, hit: Option<WindowHit>, root: WindowFrame, point: Point, now: Instant) {
        let same = self.query.is_some_and(|q| q.hit == hit && q.root == root);
        if same
            && (self.lock.is_some_and(|r| contains(r, point))
                || self.query.is_some_and(|q| q.at == point))
        {
            return;
        }
        let seq = self.query.map_or(1, |q| q.seq.wrapping_add(1));
        self.query = Some(Query {
            seq,
            hit,
            at: point,
            root,
            attempt: 0,
        });
        self.lock = None;
        if same {
            // Moving within a button must not first blow the highlight up
            // to the entire window. Keep the deepest enclosing ancestor.
            self.path.truncate(
                self.path
                    .iter()
                    .take_while(|r| contains(**r, point))
                    .count(),
            );
        } else {
            self.path.clear();
        }
        if self.path.is_empty() {
            self.path.push(root);
        }
        self.level = self.path.len() - 1;
        self.deadline = Some(if same {
            self.last_sent
                .map_or(now, |last| last + Duration::from_millis(16))
        } else {
            now
        });
    }

    fn result(&mut self, response: Response, now: Instant) {
        let Response { query, path, retry } = response;
        if self.query != Some(query) || self.lock.is_some() {
            return;
        }
        // A slower partial pass or failed provider cannot widen a good hit.
        if let Some(&leaf) = path.last()
            && path.first() == Some(&query.root)
            && nested(query.root, leaf, query.at) == Some(leaf)
            && self
                .path
                .last()
                .is_none_or(|old| tree::area(leaf) <= tree::area(*old))
        {
            self.path = path;
            self.level = self.path.len() - 1;
        }
        if retry && query.attempt < REFINE_LIMIT {
            self.deadline = Some(now + DWELL);
            self.query = Some(Query {
                attempt: query.attempt + 1,
                ..query
            });
        }
    }

    pub(in crate::desktop) fn active(&self) -> bool {
        self.query.is_some()
    }

    pub(in crate::desktop) fn cancel(&mut self) {
        *self = Self::default();
    }

    pub(in crate::desktop) fn pick(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        point: Point,
        scroll: f32,
        find_elements: bool,
    ) -> Option<WindowFrame> {
        if !find_elements {
            self.cancel();
            return None;
        }
        let hit = window_hit(point.0, point.1);
        #[cfg(windows)]
        if !self.monitor.is_some_and(|m| contains(m, point)) {
            self.monitor = anchors::monitor_at(point);
        }
        #[cfg(unix)]
        if !self.monitor.is_some_and(|m| contains(m, point)) {
            self.monitor = super::unix::monitors()
                .into_iter()
                .map(|[x, y, w, h]| (x, y, x + w, y + h))
                .find(|&frame| contains(frame, point));
        }
        let root = match (hit, self.monitor) {
            (Some(window), Some(screen)) => intersection(window.frame, screen),
            (Some(window), None) => window.frame,
            (None, Some(screen)) => screen,
            (None, None) => return None,
        };
        let now = Instant::now();
        // Consume results for the last submitted point before tracking
        // this frame's cursor. Otherwise every mouse move can invalidate
        // a ready result before it is ever shown. track immediately drops
        // any rectangles the new cursor has left.
        while let Some(response) = self.worker.as_ref().and_then(worker::Worker::read) {
            self.result(response, now);
        }
        self.track(hit, root, point, now);
        {
            if let Some(deadline) = self.deadline
                && let Some(query) = self.query
            {
                if deadline > now {
                    ui.request_repaint_after(deadline - now);
                } else {
                    self.deadline = None;
                    if self.worker.is_none() {
                        self.worker = worker::Worker::start(ui.waker());
                    }
                    if let Some(worker) = &self.worker {
                        worker.send(query);
                        self.last_sent = Some(now);
                    } else if query.attempt < REFINE_LIMIT {
                        // A just-closed capture may still be releasing COM
                        // references. Retry without waiting on this frame.
                        self.query = Some(Query {
                            attempt: query.attempt + 1,
                            ..query
                        });
                        self.deadline = Some(now + DWELL);
                        ui.request_repaint_after(DWELL);
                    }
                }
            }
        }
        self.choose(scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> WindowHit {
        WindowHit {
            frame: (-900, -40, 200, 950),
            hwnd: 42,
            pid: 44,
        }
    }
    fn state() -> Picker {
        let mut picker = Picker::default();
        picker.track(Some(root()), root().frame, (-25, 35), Instant::now());
        picker.deadline = None;
        picker
    }
    fn controls(picker: &mut Picker) {
        picker.result(
            Response {
                query: picker.query.unwrap(),
                path: vec![root().frame, (-400, 20, 200, 90), (-80, 31, 20, 60)],
                retry: false,
            },
            Instant::now(),
        );
    }

    #[test]
    fn nested_controls_clip_to_parent_and_wheel_locks_level() {
        let mut picker = state();
        controls(&mut picker);
        assert_eq!(picker.choose(0.), Some((-80, 31, 20, 60)));
        assert_eq!(picker.choose(-60.), Some((-400, 20, 200, 90)));
        picker.track(Some(root()), root().frame, (-26, 36), Instant::now());
        assert_eq!(picker.choose(-60.), Some(root().frame));
        assert_eq!(picker.choose(60.), Some((-400, 20, 200, 90)));
        controls(&mut picker);
        assert_eq!(picker.choose(60.), Some((-80, 31, 20, 60)));
        assert_eq!(
            nested(root().frame, (-400, 20, 300, 90), (-25, 35)),
            Some((-400, 20, 200, 90))
        );
        assert!(nested(root().frame, (-25, 32, -22, 44), (-25, 35)).is_none());
    }

    #[test]
    fn hover_keeps_geometry_and_ignores_outdated_results() {
        let mut picker = state();
        controls(&mut picker);
        let old = picker.query.unwrap();
        picker.track(Some(root()), root().frame, (-26, 36), Instant::now());
        assert_eq!(picker.choose(0.), Some((-80, 31, 20, 60)));
        picker.track(Some(root()), root().frame, (121, 33), Instant::now());
        assert_eq!(picker.choose(0.), Some((-400, 20, 200, 90)));
        picker.result(
            Response {
                query: old,
                path: vec![root().frame, (120, 20, 130, 45)],
                retry: true,
            },
            Instant::now(),
        );
        assert_eq!(picker.choose(0.), Some((-400, 20, 200, 90)));
        picker.cancel();
        assert!(!picker.active());
        picker.result(
            Response {
                query: old,
                path: vec![root().frame],
                retry: true,
            },
            Instant::now(),
        );
        assert_eq!(picker.choose(0.), None);
    }

    #[test]
    fn coarse_results_refine_only_while_stationary_and_never_undo_finer_hits() {
        let mut picker = state();
        controls(&mut picker);
        for attempt in 0..=REFINE_LIMIT {
            let query = picker.query.unwrap();
            assert_eq!(query.attempt, attempt);
            picker.deadline = None;
            picker.result(
                Response {
                    query,
                    path: vec![query.root],
                    retry: true,
                },
                Instant::now(),
            );
            assert_eq!(picker.deadline.is_some(), attempt < REFINE_LIMIT);
            assert_eq!(picker.choose(0.), Some((-80, 31, 20, 60)));
        }
    }

    #[test]
    fn crossing_displays_unlocks_the_old_path_even_for_the_same_window() {
        let mut picker = state();
        controls(&mut picker);
        let old = picker.query.unwrap();
        // Select the parent, then move into the right monitor while the
        // cursor is still inside the old element's unclipped bounds.
        picker.choose(-1.);
        let right = (0, 0, 200, 950);
        let now = Instant::now();
        picker.track(Some(root()), right, (4, 36), now);
        assert_eq!(picker.choose(0.), Some(right));
        assert_eq!(picker.deadline, Some(now));
        assert!(picker.lock.is_none());
        picker.result(
            Response {
                query: old,
                path: vec![old.root, (-80, 31, 20, 60)],
                retry: false,
            },
            now,
        );
        assert_eq!(picker.choose(0.), Some(right));
        picker.result(
            Response {
                query: picker.query.unwrap(),
                path: tree::path(right, [(-80, 31, 20, 60)], (4, 36)),
                retry: false,
            },
            now,
        );
        assert_eq!(picker.choose(0.), Some((0, 31, 20, 60)));
    }
}
