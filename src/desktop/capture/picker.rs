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
            mut progress: impl FnMut(&[WindowFrame]),
        ) -> Response {
            let mut out = Response {
                query,
                path: vec![query.root],
                retry: false,
            };
            if let Some(hit) = query.hit
                && current()
            {
                let (frames, retry) =
                    unix::element_frames(hit, query.at, &current, &mut |frames| {
                        progress(&tree::path(query.root, frames.iter().copied(), query.at));
                    });
                out.path = tree::path(query.root, frames, query.at);
                out.retry = retry;
            }
            out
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
    last_sent: Option<(Instant, Query)>,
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
            // Cancel retries but keep the first lookup for a newly entered
            // sibling, even if it is still waiting for the next frame.
            if self.query.is_some_and(|q| q.attempt > 0) {
                self.deadline = None;
            }
        }
        self.path.get(self.level).copied()
    }

    fn track(&mut self, hit: Option<WindowHit>, root: WindowFrame, point: Point, now: Instant) {
        let same = self.query.is_some_and(|q| q.hit == hit && q.root == root);
        let locked = same && self.lock.is_some_and(|r| contains(r, point));
        if same && self.query.is_some_and(|q| q.at == point) {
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
        // Preserve the wheel selection while refreshing its descendants.
        if !locked {
            self.lock = None;
            self.level = self.path.len() - 1;
        }
        self.deadline = Some(if same {
            self.last_sent
                .map_or(now, |(last, _)| last + Duration::from_millis(16))
        } else {
            now
        });
    }

    fn result(&mut self, response: Response, now: Instant) {
        let Response { query, path, retry } = response;
        let Some(active) = self.query else { return };
        let exact = active == query;
        // The pointer can advance between two submissions. Reuse a ready
        // child only if it encloses both points in the same window.
        if !exact
            && (self.last_sent.is_none_or(|(_, sent)| sent != query)
                || active.hit != query.hit
                || active.root != query.root
                || self.lock.is_some())
        {
            return;
        }
        // A slower partial pass or failed provider cannot widen a good hit.
        if let Some(&leaf) = path.last()
            && path.first() == Some(&query.root)
            && nested(query.root, leaf, query.at) == Some(leaf)
            && contains(leaf, active.at)
            && self.path.last().is_none_or(|&old| {
                // Leaf-first providers publish the same control again on
                // each pixel of motion. Don't drop its known wheel levels
                // while the parent lookups are still in flight.
                if leaf == old {
                    exact && path.len() >= self.path.len()
                } else if exact {
                    tree::area(leaf) <= tree::area(old)
                } else {
                    nested(old, leaf, active.at) == Some(leaf)
                }
            })
        {
            if let Some(lock) = self.lock {
                // A partial hit can precede its ancestors. Keep the same
                // rectangle selected even when its index changes.
                if path.contains(&lock)
                    && let Some(level) = path.iter().position(|&r| r == self.path[self.level])
                {
                    self.path = path;
                    self.level = level;
                }
            } else {
                self.path = path;
                self.level = self.path.len() - 1;
            }
        }
        if exact && self.lock.is_none() && retry && query.attempt < REFINE_LIMIT {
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
    ) -> Option<WindowFrame> {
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
                        self.last_sent = Some((now, query));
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
    fn wheel_preserves_the_parent_but_never_returns_to_a_departed_button() {
        let mut picker = state();
        controls(&mut picker);
        let bar = (-400, 20, 200, 90);
        let next = (105, 31, 175, 60);
        let now = Instant::now();
        assert_eq!(picker.choose(-1.), Some(bar));
        assert_eq!(picker.choose(-1.), Some(root().frame));
        picker.track(Some(root()), root().frame, (121, 33), now);
        assert_eq!(picker.path, [root().frame, bar]);
        assert_eq!(picker.choose(0.), Some(root().frame));
        picker.result(
            Response {
                query: picker.query.unwrap(),
                path: vec![root().frame, bar, next],
                retry: false,
            },
            now,
        );
        assert_eq!(picker.choose(0.), Some(root().frame));
        assert_eq!(picker.choose(1.), Some(bar));
        assert_eq!(picker.choose(1.), Some(next));
    }

    #[test]
    fn partial_refresh_inside_a_control_keeps_its_nearest_parent() {
        let mut picker = state();
        controls(&mut picker);
        let now = Instant::now();
        picker.track(Some(root()), root().frame, (-24, 35), now);
        picker.result(
            Response {
                query: picker.query.unwrap(),
                path: vec![root().frame, (-80, 31, 20, 60)],
                retry: false,
            },
            now,
        );
        assert_eq!(picker.choose(-1.), Some((-400, 20, 200, 90)));
    }

    #[test]
    fn late_ancestors_keep_the_selected_control_at_its_new_depth() {
        let mut picker = state();
        let button = (-80, 31, 20, 60);
        picker.result(
            Response {
                query: picker.query.unwrap(),
                path: vec![root().frame, button],
                retry: false,
            },
            Instant::now(),
        );
        assert_eq!(picker.choose(-1.), Some(root().frame));
        assert_eq!(picker.choose(1.), Some(button));
        controls(&mut picker);
        assert_eq!(picker.choose(0.), Some(button));
        assert_eq!(picker.choose(-1.), Some((-400, 20, 200, 90)));
    }

    #[test]
    fn a_ready_result_between_submissions_must_contain_both_points() {
        let button = (-80, 31, 20, 60);
        let now = Instant::now();
        let other = WindowHit {
            hwnd: 123,
            ..root()
        };
        for (hit, at, expected) in [
            (root(), (-26, 36), button),
            (root(), (20, 36), root().frame),
            (other, (-26, 36), root().frame),
        ] {
            let mut picker = state();
            let query = picker.query.unwrap();
            picker.last_sent = Some((now, query));
            picker.track(Some(hit), hit.frame, at, now);
            let scheduled = picker.deadline;
            picker.result(
                Response {
                    query,
                    path: vec![root().frame, button],
                    retry: true,
                },
                now,
            );
            assert_eq!(picker.choose(0.), Some(expected));
            assert_eq!(picker.deadline, scheduled);
            assert_eq!(picker.query.unwrap().attempt, 0);
        }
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
