//! On libinput, two-finger translation is reported on the smooth scroll
//! valuators. Never infer a gesture from wheel buttons or ordinary motion.
use super::*;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use x11rb::protocol::xinput::{self as xi, ConnectionExt as _, XIGetPropertyItems};

const END_DELAY: Duration = Duration::from_millis(130);

#[derive(Default)]
pub(super) struct Scroll {
    devices: HashMap<xi::DeviceId, Vec<Axis>>,
    last: Option<Instant>,
}

struct Axis {
    number: u16,
    horizontal: bool,
    pixels: f32,
}

fn signed(value: xi::Fp3232) -> f32 {
    (value.integral as f64 + (value.frac as f64 / 4294967296.)) as f32
}

fn axes(x: &X11, id: xi::DeviceId) -> Result<Vec<Axis>> {
    let conn = &x.conn;
    let property = |name: &[u8]| -> Option<XIGetPropertyItems> {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        if atom == 0 {
            return None;
        }
        Some(
            conn.xinput_xi_get_property(id, false, atom, 0, 0, 1)
                .ok()?
                .reply()
                .ok()?
                .items,
        )
    };
    let flag =
        |name| matches!(property(name),Some(XIGetPropertyItems::Data8(b)) if b.first() == Some(&1));
    if !flag(b"libinput Scroll Method Enabled") {
        return Ok(vec![]);
    }
    let natural = flag(b"libinput Natural Scrolling Enabled");
    let distance = match property(b"libinput Scroll Pixel Distance") {
        Some(XIGetPropertyItems::Data32(b)) => b.first().copied().unwrap_or(0) as f32,
        _ => 0.,
    };
    let mut axes = vec![];
    for dev in conn.xinput_xi_query_device(id)?.reply()?.infos {
        if dev.type_ != xi::DeviceType::SLAVE_POINTER || !dev.enabled {
            continue;
        }
        for class in dev.classes {
            let xi::DeviceClassData::Scroll(scroll) = class.data else {
                continue;
            };
            let increment = signed(scroll.increment);
            if increment == 0. {
                continue;
            }
            let pixels = if distance > 0. {
                distance / increment
            } else {
                1.
            };
            axes.push(Axis {
                number: scroll.number,
                horizontal: scroll.scroll_type == xi::ScrollType::HORIZONTAL,
                pixels: if natural { -pixels } else { pixels },
            });
        }
    }
    Ok(axes)
}

fn delta(axes: &[Axis], motion: &xi::RawMotionEvent) -> Option<(f32, f32)> {
    let mut dx = 0.;
    let mut dy = 0.;
    for axis in axes {
        let n = usize::from(axis.number);
        let bit = 1u32 << (n % 32);
        let Some(&word) = motion.valuator_mask.get(n / 32) else {
            continue;
        };
        if word & bit == 0 {
            continue;
        }
        // Values are packed, with one entry per set bit.
        let prior = motion.valuator_mask[..n / 32]
            .iter()
            .map(|m| m.count_ones())
            .sum::<u32>();
        let i = prior + (word & (bit - 1)).count_ones();
        let pixels = signed(*motion.axisvalues_raw.get(i as usize)?) * axis.pixels;
        if axis.horizontal {
            dx += pixels;
        } else {
            dy += pixels;
        }
    }
    (dx != 0. || dy != 0.).then_some((dx, dy))
}

impl Scroll {
    pub fn invalidate(&mut self) {
        self.devices.clear();
    }
    pub fn motion(&mut self, x: &X11, event: &xi::RawMotionEvent) -> Option<(f32, f32, bool)> {
        let axes = self
            .devices
            .entry(event.sourceid)
            .or_insert_with(|| axes(x, event.sourceid).unwrap_or_default());
        let (dx, dy) = delta(axes, event)?;
        let start = self.last.replace(Instant::now()).is_none();
        Some((dx, dy, start))
    }
    pub fn timeout(&self) -> i32 {
        self.last.map_or(-1, |time| {
            END_DELAY.saturating_sub(time.elapsed()).as_millis() as i32
        })
    }
    pub fn finish(&mut self) -> bool {
        self.last.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_scroll_valuators_contribute_and_negative_deltas_are_signed() {
        let motion = xi::RawMotionEvent {
            valuator_mask: vec![0b101, 0b10],
            axisvalues_raw: vec![
                xi::Fp3232 {
                    integral: 300,
                    frac: 0,
                },
                xi::Fp3232 {
                    integral: -1,
                    frac: 1 << 31,
                },
                xi::Fp3232 {
                    integral: 2,
                    frac: 0,
                },
            ],
            ..Default::default()
        };
        let axes = [
            Axis {
                number: 2,
                horizontal: false,
                pixels: 2.,
            },
            Axis {
                number: 33,
                horizontal: true,
                pixels: -3.,
            },
        ];
        assert_eq!(delta(&axes, &motion), Some((-6., -1.)));
        assert_eq!(delta(&[], &motion), None);
    }
}
