//! Geometry shared by a shortcut's custom/stash action, its editor and the
//! action's own entry inside a cycle. The numeric values match Loop's Codable
//! enums (clockwise from top left, followed by Center and macOS Center).
use crate::layout::Rect;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct ActionSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(deserialize_with = "nullable::<_, _, 1>")]
    pub unit: u8,
    #[serde(deserialize_with = "nullable::<_, _, 8>")]
    pub anchor: u8,
    #[serde(deserialize_with = "nullable::<_, _, 0>")]
    pub position_mode: u8,
    #[serde(deserialize_with = "nullable::<_, _, 0>")]
    pub size_mode: u8,
    #[serde(deserialize_with = "nullable::<_, _, 80>")]
    pub width: f64,
    #[serde(deserialize_with = "nullable::<_, _, 80>")]
    pub height: f64,
    #[serde(deserialize_with = "nullable::<_, _, 0>")]
    pub x_point: f64,
    #[serde(deserialize_with = "nullable::<_, _, 0>")]
    pub y_point: f64,
}

// Older exported shortcuts use explicit nulls as well as absent keys.
fn nullable<'de, D, T, const FALLBACK: u8>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + From<u8>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_else(|| FALLBACK.into()))
}

impl Default for ActionSettings {
    fn default() -> Self {
        Self {
            name: None,
            unit: 1,
            anchor: 8,
            position_mode: 0,
            size_mode: 0,
            width: 80.,
            height: 80.,
            x_point: 0.,
            y_point: 0.,
        }
    }
}

impl ActionSettings {
    pub fn stash() -> Self {
        Self {
            anchor: 0,
            ..Self::default()
        }
    }

    pub fn valid(&self) -> bool {
        self.unit <= 1
            && self.anchor <= 9
            && self.position_mode <= 1
            && self.size_mode <= 2
            && [self.width, self.height, self.x_point, self.y_point]
                .iter()
                .all(|v| v.is_finite() && *v >= 0. && *v <= f64::from(f32::MAX))
    }

    /// The inspector scales pixel inputs by the physical screen dimensions.
    /// Percentages already refer to the view's own bounds.
    pub fn preview_frame(&self, area: Rect, screen: Rect) -> Rect {
        let sample = Rect::new(area.x, area.y, area.w * 0.6, area.h * 0.5);
        let mut scaled = self.clone();
        if self.unit == 0 {
            let x = f64::from(area.w / screen.w.max(1.));
            let y = f64::from(area.h / screen.h.max(1.));
            scaled.width *= x;
            scaled.height *= y;
            scaled.x_point *= x;
            scaled.y_point *= y;
        }
        scaled.frame(area, sample, None, 0.)
    }

    pub fn frame(&self, work: Rect, current: Rect, initial: Option<Rect>, gap: f32) -> Rect {
        let bounds = work.inset(gap);
        let value = |n: f64, extent: f32| {
            let v = if self.unit == 0 {
                n
            } else {
                n / 100. * f64::from(extent)
            };
            v.clamp(0., f64::from(extent)) as f32
        };
        let original = initial.unwrap_or(current);
        let (w, h) = match self.size_mode {
            1 => (current.w, current.h),
            2 => (original.w, original.h),
            _ => (value(self.width, bounds.w), value(self.height, bounds.h)),
        };
        let w = w.clamp(1., bounds.w.max(1.));
        let h = h.clamp(1., bounds.h.max(1.));
        let (dx, dy) = (bounds.w - w, bounds.h - h);
        let (x, y) = if self.position_mode == 1 {
            (value(self.x_point, bounds.w), value(self.y_point, bounds.h))
        } else {
            match self.anchor {
                0 => (0., 0.),
                1 => (dx / 2., 0.),
                2 => (dx, 0.),
                3 => (dx, dy / 2.),
                4 => (dx, dy),
                5 => (dx / 2., dy),
                6 => (0., dy),
                7 => (0., dy / 2.),
                9 => (dx / 2., dy / 4.),
                _ => (dx / 2., dy / 2.),
            }
        };
        if self.size_mode != 0 {
            // Moving an existing window should not shrink it to make room
            // for the inner gutter, even when it touches another tile.
            return Rect::new(bounds.x + x, bounds.y + y, w, h)
                .bounded(bounds)
                .rounded();
        }
        // Crop custom coordinates to the work area. Each interior edge gets
        // half the requested gap, so adjacent rectangles share one gutter.
        let axis = |offset: f32, extent: f32, available: f32| {
            let start = offset.min((available - 1.).max(0.));
            let end = (start + extent).min(available);
            let half = (gap / 2.).clamp(0., ((end - start - 1.) / 2.).max(0.));
            let a = if start > 1. { start + half } else { start };
            let b = if available - end > 1. {
                end - half
            } else {
                end
            };
            (a, (b - a).max(1.))
        };
        let (x, w) = axis(x, w, bounds.w);
        let (y, h) = axis(y, h, bounds.h);
        Rect::new(bounds.x + x, bounds.y + y, w, h).rounded()
    }

    pub fn stash_frame(
        &self,
        screen: Rect,
        work: Rect,
        current: Rect,
        initial: Option<Rect>,
        gap: f32,
        peek: f32,
    ) -> Rect {
        let mut r = self.frame(work, current, initial, gap);
        let peek = peek.min(r.w * 0.2).max(1.);
        r.x = if matches!(self.anchor, 2..=4) {
            screen.x + screen.w - peek
        } else {
            screen.x - r.w + peek
        };
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WORK: Rect = Rect {
        x: -1200.,
        y: 30.,
        w: 1000.,
        h: 800.,
    };

    #[test]
    fn original_wire_format_missing_null_and_pixel_fields() {
        let defaults: ActionSettings =
            serde_json::from_str(r#"{"unit":null,"width":null,"anchor":null}"#).unwrap();
        assert_eq!(defaults, ActionSettings::default());
        let source =
            r#"{"unit":0,"positionMode":1,"xPoint":25,"yPoint":51,"width":400,"height":120}"#;
        let a: ActionSettings = serde_json::from_str(source).unwrap();
        assert!(a.valid());
        assert_eq!(
            a.frame(WORK, WORK, None, 0.),
            Rect::new(-1175., 81., 400., 120.)
        );
        assert_eq!(
            a.preview_frame(Rect::new(0., 0., 500., 400.), WORK),
            Rect::new(13., 26., 200., 60.)
        );
        assert!(!ActionSettings { unit: 3, ..a }.valid());
    }

    #[test]
    fn centering_preserved_sizes_and_coordinate_clipping() {
        let a = ActionSettings::default();
        assert_eq!(
            a.frame(WORK, WORK, None, 0.),
            Rect::new(-1100., 110., 800., 640.)
        );
        let current = Rect::new(0., 0., 400., 200.);
        let first = Rect::new(0., 0., 500., 300.);
        let mut a = ActionSettings {
            anchor: 9,
            size_mode: 1,
            ..a
        };
        assert_eq!(
            a.frame(WORK, current, Some(first), 0.),
            Rect::new(-900., 180., 400., 200.)
        );
        a.size_mode = 2;
        assert_eq!(
            a.frame(WORK, current, Some(first), 0.),
            Rect::new(-950., 155., 500., 300.)
        );
        a.position_mode = 1;
        a.size_mode = 0;
        a.x_point = 50.;
        assert_eq!(
            a.frame(WORK, current, None, 0.),
            Rect::new(-700., 30., 500., 640.)
        );
    }

    #[test]
    fn adjacent_frames_share_a_gap_and_stashes_respect_both_edges() {
        let mut a = ActionSettings {
            width: 50.,
            height: 100.,
            ..ActionSettings::stash()
        };
        let left = a.frame(WORK, WORK, None, 10.);
        let stash = a.stash_frame(WORK, WORK, WORK, None, 0., 20.);
        assert_eq!(stash.x + stash.w, WORK.x + 20.);
        a.anchor = 2;
        let right = a.frame(WORK, WORK, None, 10.);
        assert_eq!(right.x - left.x - left.w, 10.);
        let stash = a.stash_frame(WORK, WORK, WORK, None, 0., 500.);
        assert_eq!(stash.x, WORK.x + WORK.w - 100.);
    }
}
