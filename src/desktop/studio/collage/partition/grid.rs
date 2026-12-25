use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(in super::super) enum Kind {
    #[default]
    Free,
    TopBottom,
    LeftRight,
}
impl Kind {
    pub fn counts(self) -> [u32; 2] {
        match self {
            Self::LeftRight => [2, 1],
            _ => [1, 1],
        }
    }
}
#[derive(Clone)]
pub(in super::super) struct Grid {
    pub kind: Kind,
    pub count: [u32; 2],
    band: f32,
    // Grid: column and row tracks. Bands: tracks within the first and
    // second band, independently. Lengths exclude inter-cell gaps.
    tracks: [Vec<f32>; 2],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct Seam {
    pub line: Line,
    pub vertical: bool,
    track: Option<usize>,
    index: usize,
    usable: f32,
}
impl Grid {
    pub fn new(kind: Kind, count: [u32; 2]) -> Self {
        let count = count.map(|n| n.clamp(1, 6));
        let tracks = if kind == Kind::Free {
            [count[1], count[0]]
        } else {
            count
        };
        Self {
            kind,
            count,
            band: 0.5,
            tracks: tracks.map(|n| vec![1. / n as f32; n as usize]),
        }
    }
    pub fn change(&mut self, seam: Seam, delta: Point) {
        let delta = if seam.vertical { delta.0 } else { delta.1 };
        let frac = delta / seam.usable.max(1.);
        if let Some(track) = seam.track {
            let v = &mut self.tracks[track];
            let i = seam.index;
            let sum = v[i] + v[i + 1];
            let min = (24. / seam.usable.max(1.)).min(sum * 0.5);
            v[i] = (v[i] + frac).clamp(min, sum - min);
            v[i + 1] = sum - v[i];
        } else {
            self.band = (self.band + frac).clamp(0.1, 0.9);
        }
    }
    pub fn layout(&self, (w, h): Point, gap: f32) -> (Vec<Rect>, Vec<Seam>) {
        let mut cells = Vec::new();
        let mut seams = Vec::new();
        // Keep even the smallest output valid when a large gap was set
        // before resizing. A group never consumes pixels outside its frame.
        let mut slices =
            |vertical: bool, track: Option<usize>, fractions: &[f32], lo: f32, hi: f32| {
                let span = if vertical { w } else { h };
                let n = fractions.len();
                let gap = if n > 1 {
                    gap.min((span - n as f32).max(0.) / (n - 1) as f32)
                } else {
                    0.
                };
                let usable = span - gap * (n - 1) as f32;
                let mut start = 0.;
                let mut slots = Vec::with_capacity(n);
                for (index, &fraction) in fractions.iter().enumerate() {
                    let end = if index + 1 == n {
                        span
                    } else {
                        start + fraction * usable
                    };
                    slots.push((start, end));
                    if index + 1 != n {
                        let pos = end + gap * 0.5;
                        let line = if vertical {
                            Line((pos, lo), (pos, hi))
                        } else {
                            Line((lo, pos), (hi, pos))
                        };
                        seams.push(Seam {
                            line,
                            vertical,
                            track,
                            index,
                            usable,
                        });
                    }
                    start = end + gap;
                }
                slots
            };
        if self.kind == Kind::Free {
            let cols = slices(true, Some(0), &self.tracks[0], 0., h);
            let rows = slices(false, Some(1), &self.tracks[1], 0., w);
            for (y, b) in rows {
                for &(x, r) in &cols {
                    cells.push(Rect::new(x, y, r - x, b - y));
                }
            }
        } else {
            let lr = self.kind == Kind::LeftRight;
            let bands = slices(
                lr,
                None,
                &[self.band, 1. - self.band],
                0.,
                if lr { h } else { w },
            );
            for (i, (a, b)) in bands.into_iter().enumerate() {
                for (u, v) in slices(!lr, Some(i), &self.tracks[i], a, b) {
                    cells.push(if lr {
                        Rect::new(a, u, b - a, v - u)
                    } else {
                        Rect::new(u, a, v - u, b - a)
                    });
                }
            }
        }
        (cells, seams)
    }
}

impl Grid {
    pub(super) fn turn_or_reflect(&mut self, clockwise: bool) {
        use Kind::*;
        match (self.kind, clockwise) {
            (Free, true) => {
                self.count.swap(0, 1);
                self.tracks.swap(0, 1);
                self.tracks[0].reverse();
            }
            (TopBottom, true) | (LeftRight, false) => {
                if clockwise {
                    self.kind = LeftRight;
                }
                self.count.swap(0, 1);
                self.tracks.swap(0, 1);
                self.band = 1. - self.band;
            }
            (LeftRight, true) | (TopBottom, false) => {
                if clockwise {
                    self.kind = TopBottom;
                }
                for track in &mut self.tracks {
                    track.reverse();
                }
            }
            (Free, false) => self.tracks[0].reverse(),
        }
    }
}
