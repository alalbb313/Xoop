//! One stroke owns a window until the last finger lifts. The origin and
//! activation zone remain fixed even when a preview changes the window frame.
use crate::{
    config::{Config, GestureKind},
    gesture::Choice,
    layout::{Action, angle_slot},
    platform::Touch,
};

pub const SWIPE_STEP: f32 = 0.15;
pub const MAGNIFY_STEP: f32 = 0.20;
const DISTANCE: f32 = 0.025;
const MAGNIFY: f32 = 0.04;

#[derive(Default, Debug)]
pub struct Stroke {
    pub fingers: u8,
    pub titlebar: bool,
    x: f32,
    y: f32,
    z: f32,
    mode: Option<bool>,
    previous: Option<(usize, GestureKind, i32)>,
}
impl Stroke {
    pub fn new(fingers: u8, titlebar: bool) -> Self {
        Self {
            fingers,
            titlebar,
            ..Default::default()
        }
    }
    pub fn update(&mut self, t: Touch, cfg: &Config, choice: &mut Choice) -> bool {
        if ![t.dx, t.dy, t.zoom].into_iter().all(f32::is_finite) {
            return false;
        }
        self.x += t.dx / 1000.;
        self.y += t.dy / 1000.;
        self.z += t.zoom;
        let d = self.x.hypot(self.y);
        if self.mode.is_none() && (d >= DISTANCE || self.z.abs() >= MAGNIFY) {
            self.mode = Some(self.z.abs() / MAGNIFY > d / DISTANCE);
        }
        let Some(magnify) = self.mode else {
            return false;
        };
        let reset = |stroke: &mut Self, c: &mut Choice| {
            let changed = c.action.is_some();
            stroke.previous = None;
            *c = Choice::default();
            changed
        };
        use GestureKind::*;
        let binding = |kind| {
            cfg.active_gestures(self.fingers, self.titlebar)
                .find(|b| b.kind == kind)
        };
        let radial = binding(Radial).is_some();
        let (slot, dir, step) = if magnify {
            if self.z.abs() < MAGNIFY * 0.5 {
                return reset(self, choice);
            }
            let step = ((self.z.abs() - MAGNIFY).max(0.) / MAGNIFY_STEP + 0.000001).floor() as i32;
            (
                cfg.slot_count() - 1,
                if self.z < 0. { Pinch } else { Spread },
                if self.z < 0. { -step } else { step },
            )
        } else {
            if d < DISTANCE * 0.5 {
                return reset(self, choice);
            }
            let n = cfg.slot_count() - 1;
            let slot = angle_slot(self.x, self.y, n, true);
            let cardinal = if radial && n == 8 {
                slot
            } else if radial {
                angle_slot(self.x, self.y, 8, false)
            } else {
                angle_slot(self.x, self.y, 4, false) * 2
            };
            let dir = match cardinal {
                0 => Up,
                2 => Right,
                4 => Down,
                6 => Left,
                _ => Radial,
            };
            (
                slot,
                dir,
                ((d - DISTANCE).max(0.) / SWIPE_STEP + 0.000001).floor() as i32,
            )
        };
        let single = binding(dir).filter(|b| b.kind != Radial);
        if single.is_none() && !radial {
            return reset(self, choice);
        }
        let previous = self.previous.replace((slot, dir, step));
        let delta = previous
            .filter(|(s, k, _)| (*s, *k) == (slot, dir))
            .map(|(_, _, i)| step - i);
        if delta == Some(0) {
            return false;
        }
        let reverse = delta.map_or(magnify && self.z < 0., |n| n < 0);
        let sequence = match single {
            Some(b) if b.action == Action::Cycle => &cfg.custom_cycle[..],
            Some(b) => std::slice::from_ref(&b.action),
            None => cfg.cycle(slot),
        };
        if delta.is_none() {
            *choice = Choice::default();
            choice.select(Some(slot), sequence, false, false);
            if reverse && sequence.len() > 1 {
                choice.select(Some(slot), sequence, true, true);
            }
        } else {
            for _ in 0..delta.unwrap_or_default().unsigned_abs().min(64) {
                choice.select(Some(slot), sequence, true, reverse);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::GestureBinding, platform::Phase};
    fn config() -> Config {
        Config {
            enable_gestures: true,
            ..Config::default()
        }
    }
    fn event(dx: f32, dy: f32, zoom: f32) -> Touch {
        Touch {
            fingers: 2,
            phase: Phase::Move,
            dx,
            dy,
            zoom,
        }
    }
    #[test]
    fn restrict_two_fingers_and_suppress_conflicting_pairs() {
        let mut c = config();
        c.gestures[0].anywhere = true;
        assert!(!c.gesture_allowed(2, false));
        assert!(c.gesture_allowed(2, true));
        c.gestures.push(c.gestures[0]);
        assert!(!c.gesture_allowed(2, true));
        c.gestures[1].fingers = 3;
        assert!(c.gesture_allowed(3, false));
        assert!(!c.gesture_allowed(4, true));
    }
    #[test]
    fn swipe_advance_reverse_override_diagonal_and_cancel() {
        let mut c = config();
        let mut s = Stroke::new(2, true);
        let mut choice = Choice::default();
        for (x, a) in [
            (12., None),
            (28., Some(Action::Right)),
            (160., Some(Action::RightThird)),
            (-130., Some(Action::Right)),
            (-70., None),
        ] {
            s.update(event(x, 0., 0.), &c, &mut choice);
            assert_eq!(choice.action, a);
        }
        c.gestures.push(GestureBinding {
            kind: GestureKind::Left,
            action: Action::Minimize,
            ..Default::default()
        });
        s.update(event(-50., 0., 0.), &c, &mut choice);
        assert_eq!(choice.action, Some(Action::Minimize));
        s.update(event(0., -50., 0.), &c, &mut choice);
        assert_eq!(choice.action, Some(Action::NW));
    }
    #[test]
    fn pinch_spread_and_retract() {
        let mut c = config();
        let mut s = Stroke::new(2, true);
        let mut choice = Choice::default();
        c.gestures.push(GestureBinding {
            kind: GestureKind::Pinch,
            action: Action::Smaller,
            ..Default::default()
        });
        for (z, want) in [
            (-0.06, Some(Action::Smaller)),
            (0.06, None),
            (0.07, Some(Action::Maximize)),
            (0.21, Some(Action::MacCenter)),
        ] {
            s.update(event(0., 0., z), &c, &mut choice);
            assert_eq!(choice.action, want);
        }
    }
}
