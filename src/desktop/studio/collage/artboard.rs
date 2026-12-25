//! ImageEditCollage::syncAnnotOrigin. Free placement rebases the layout
//! after each drag. A stationary tile gives the change of origin.
use super::*;
use std::sync::Weak;
type Tile = (u32, u32, u32, u32);

pub(super) struct Space {
    tiles: Vec<(Weak<RgbaImage>, Tile)>,
    size: (u32, u32),
    output: Option<(u32, u32)>,
    border: u32,
}
impl Space {
    pub fn new(parts: &[Part], plan: &Plan, design: Design) -> Self {
        Self {
            tiles: parts
                .iter()
                .zip(&plan.tiles)
                .map(|(p, t)| (Arc::downgrade(&p.image), *t))
                .collect(),
            size: plan.size,
            output: design.output,
            border: design.border.min(400),
        }
    }

    pub fn mapping(&self, next: &Self, moving: usize) -> ((f32, f32), (f32, f32)) {
        let scale = if self.output != next.output {
            let axis = |a: u32, b: u32| {
                b.saturating_sub(2 * next.border).max(1) as f32
                    / a.saturating_sub(2 * self.border).max(1) as f32
            };
            (
                axis(self.size.0, next.size.0),
                axis(self.size.1, next.size.1),
            )
        } else {
            (1., 1.)
        };
        let margin = |k: f32| next.border as f32 - self.border as f32 * k;
        let mut delta = (margin(scale.0), margin(scale.1));
        if self.size != next.size && scale == (1., 1.) {
            let mut candidates = Vec::new();
            for (index, (id, (x, y, w, h))) in next.tiles.iter().enumerate() {
                if index == moving && next.tiles.len() > 1 {
                    continue;
                }
                if let Some((_, (ox, oy, _, _))) = self
                    .tiles
                    .iter()
                    .find(|(old, tile)| id.ptr_eq(old) && tile.2 == *w && tile.3 == *h)
                {
                    candidates.push((*x as f32 - *ox as f32, *y as f32 - *oy as f32));
                }
            }
            if let Some(common) = candidates
                .iter()
                .max_by_key(|d| candidates.iter().filter(|v| v == d).count())
            {
                delta = *common;
            }
        }
        (scale, delta)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expanding_left_and_undo_move_the_ink_in_opposite_directions() {
        let parts = [
            Part::new(String::new(), RgbaImage::new(8, 8)),
            Part::new(String::new(), RgbaImage::new(8, 8)),
        ];
        let design = Design::default();
        let mut plan = design.plan(&parts).unwrap();
        let before = Space::new(&parts, &plan, design);
        plan.size.0 += 13;
        plan.tiles[1].0 += 13;
        let after = Space::new(&parts, &plan, design);
        assert_eq!(before.mapping(&after, 0), ((1., 1.), (13., 0.)));
        assert_eq!(after.mapping(&before, 0), ((1., 1.), (-13., 0.)));
    }
}
