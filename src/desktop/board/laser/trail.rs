//! LaserStroke uses a tapered, single-fill outline rather than
//! overlapping translucent discs. Coordinates are logical canvas units.
use super::*;

const LIMIT: usize = 512;
const SAMPLES: usize = 160;
const CAP: usize = 8;
const FOLLOW: f32 = 0.6;

#[derive(Clone, Copy)]
struct Sample {
    xy: Point,
    at: Instant,
}

#[derive(Clone, Copy)]
struct Vertex {
    xy: Point,
    normal: Point,
    radius: f32,
}

pub(super) struct Trail {
    points: VecDeque<Sample>,
    last: Option<Point>,
    color: u32,
    width: f32,
    life: Duration,
    alpha: f32,
}

impl Trail {
    pub fn new(width: f32, color: u32, life_ms: u64, alpha: f32) -> Self {
        Self {
            points: VecDeque::new(),
            last: None,
            width: width.max(1.),
            color,
            life: Duration::from_millis(life_ms),
            alpha,
        }
    }

    pub fn alive(&self, now: Instant) -> bool {
        self.points
            .back()
            .is_some_and(|s| now.saturating_duration_since(s.at) < self.life)
    }

    pub fn sample(&mut self, xy: Point, at: Instant) {
        while self.points.len() > 1 && at.saturating_duration_since(self.points[1].at) >= self.life
        {
            self.points.pop_front();
        }
        if !self.alive(at) {
            self.points.clear();
        }
        if self.last == Some(xy) {
            return;
        }
        self.last = Some(xy);
        let xy = self.points.back().map_or(xy, |s| mix(s.xy, xy, FOLLOW));
        if self.points.len() >= LIMIT {
            self.points.pop_front();
        }
        self.points.push_back(Sample { xy, at });
    }

    fn vertices(&self, now: Instant, scale: f32) -> Vec<Vertex> {
        let n = self.points.len();
        if n < 3 || !self.alive(now) {
            return vec![];
        }
        // Keep both endpoints and a continuous density when a high-rate
        // mouse crosses the sample budget. Jumping straight to stride 2
        // dropped half the trail's vertices in a single frame.
        let count = n.min(SAMPLES);
        let mut v = Vec::with_capacity(count);
        let age = |p: Sample| now.saturating_duration_since(p.at).as_secs_f32();
        for j in 0..count {
            let scaled = j * (n - 1);
            let i = scaled / (count - 1);
            let rem = scaled % (count - 1);
            let a = self.points[i];
            let elapsed = age(a);
            let (xy, seconds) = if rem == 0 {
                (a.xy, elapsed)
            } else {
                let b = self.points[i + 1];
                let f = rem as f32 / (count - 1) as f32;
                (mix(a.xy, b.xy, f), elapsed + (age(b) - elapsed) * f)
            };
            let t = (seconds / self.life.as_secs_f32()).min(1.);
            let radius = self.width * 0.5 * (1. - t * t);
            if radius * scale < 0.2 && v.is_empty() {
                continue;
            }
            v.push(Vertex {
                xy,
                radius,
                normal: (0., 0.),
            });
        }
        if v.len() < 3 {
            return vec![];
        }
        let mut prev = v[0].xy;
        for i in 1..v.len() - 1 {
            let xy = v[i].xy;
            v[i].xy = mix(xy, mix(prev, v[i + 1].xy, 0.5), 0.5);
            prev = xy;
        }
        for i in 0..v.len() {
            let (ax, ay) = v[i.saturating_sub(1)].xy;
            let (bx, by) = v[(i + 1).min(v.len() - 1)].xy;
            let (x, y) = (bx - ax, by - ay);
            let d = x.hypot(y);
            v[i].normal = if d < 1e-4 { (0., 1.) } else { (-y / d, x / d) };
        }
        v
    }

    fn outline(&self, now: Instant, scale: f32) -> Vec<Point> {
        let v = self.vertices(now, scale);
        if v.len() < 3 {
            return vec![];
        }
        let mut out = Vec::with_capacity(v.len() * 2 + CAP * 2);
        // Reverse the tangent with the vertices to round both ends.
        for side in [-1., 1.] {
            for j in 0..v.len() {
                let i = if side < 0. { j } else { v.len() - 1 - j };
                let Vertex {
                    xy: (x, y),
                    normal: (nx, ny),
                    radius,
                } = v[i];
                let r = radius * side;
                out.push((x + nx * r, y + ny * r));
                if j == v.len() - 1 {
                    for k in 1..CAP {
                        let (s, c) = (std::f32::consts::PI * k as f32 / CAP as f32).sin_cos();
                        out.push((x + (nx * c - ny * s) * r, y + (ny * c + nx * s) * r));
                    }
                }
            }
        }
        out
    }

    pub fn paint(&self, ui: &mut Ui<'_>, now: Instant) {
        let points = self.outline(now, ui.scale_factor());
        let Some(&first) = points.first() else { return };
        let ((l, t), (r, b)) = points
            .iter()
            .fold((first, first), |((l, t), (r, b)), &(x, y)| {
                ((l.min(x), t.min(y)), (r.max(x), b.max(y)))
            });
        let rect = Rect::new(
            l.floor() - 1.,
            t.floor() - 1.,
            r.ceil() - l.floor() + 2.,
            b.ceil() - t.floor() + 2.,
        );
        let mid = mix(points[points.len() - 1], first, 0.5);
        let mut path = Path::new();
        path.move_to(mid.0 - rect.x, mid.1 - rect.y);
        for (i, &(x, y)) in points.iter().enumerate() {
            let end = mix((x, y), points[(i + 1) % points.len()], 0.5);
            path.quad_to(x - rect.x, y - rect.y, end.0 - rect.x, end.1 - rect.y);
        }
        path.close();
        overlay(ui, rect, |p| {
            p.fill_path(
                &path,
                cpui::FillRule::NonZero,
                Color::hex(self.color).alpha(self.alpha),
            )
        });
    }

    pub fn composite(&self, dst: &mut sk::PixmapMut<'_>, now: Instant, scale: f32, origin: Point) {
        let points = self.outline(now, scale);
        let Some(&first) = points.first() else { return };
        let mid = mix(points[points.len() - 1], first, 0.5);
        let mut path = sk::PathBuilder::new();
        path.move_to(mid.0, mid.1);
        for (i, &(x, y)) in points.iter().enumerate() {
            let end = mix((x, y), points[(i + 1) % points.len()], 0.5);
            path.quad_to(x, y, end.0, end.1);
        }
        path.close();
        if let Some(path) = path.finish() {
            dst.fill_path(
                &path,
                &paint(self.color, self.alpha),
                sk::FillRule::Winding,
                sk::Transform::from_row(scale, 0., 0., scale, -origin.0, -origin.1),
                None,
            );
        }
    }
}

fn mix((x, y): Point, (a, b): Point, f: f32) -> Point {
    (x + (a - x) * f, y + (b - y) * f)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stationary_samples_do_not_extend_the_fade() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut line = Trail::new(4., 0x0fdc78, 600, 1.);
        for i in 0..4 {
            line.sample((i as f32 * 10., 0.), at(i * 100));
        }
        assert_eq!(line.points[1].xy, (6., 0.));
        let v = line.vertices(at(300), 1.);
        assert_eq!((v[0].radius, v[3].radius), (1.5, 2.));
        assert_eq!(line.outline(at(300), 1.).len(), 22);
        line.sample((30., 0.), at(600));
        assert!(line.alive(at(899)));
        assert!(!line.alive(at(900)));
        line.sample((50., 10.), at(901));
        assert_eq!(line.points.len(), 1);
        assert!(line.outline(at(901), 1.).is_empty());
    }
    #[test]
    fn presentation_and_recording_share_the_same_fade() {
        struct Scene(Trail, Instant);
        impl cpui::App for Scene {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.paint(ui, self.1);
            }
        }
        let now = Instant::now();
        let mut line = Trail::new(8., 0xff1200, 600, 1.);
        for i in 0..15 {
            line.sample((12. + i as f32 * 6., 30.), now);
        }
        let mut scene = Scene(line, now);
        let mut output = cpui::Offscreen::new_transparent(128., 72., 2.).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        for age in [0, 500, 600] {
            scene.1 = now + Duration::from_millis(age);
            ctx.frame(&mut output, &mut scene);
            let mut record = sk::Pixmap::new(256, 144).unwrap();
            scene
                .0
                .composite(&mut record.as_mut(), scene.1, 2., (0., 0.));
            let view = output.snapshot();
            let screen = view.pixels.iter().filter(|&&c| c >> 24 != 0).count();
            let frame = record.pixels().iter().filter(|c| c.alpha() != 0).count();
            if age < 600 {
                assert!(screen > 0 && frame > 0);
                assert!(screen.abs_diff(frame) < frame / 4);
            } else {
                assert_eq!((screen, frame), (0, 0));
            }
        }
    }

    #[test]
    fn dense_input_keeps_both_endpoints_and_vertex_count() {
        let now = Instant::now();
        let mut line = Trail::new(4., 0, 600, 1.);
        for i in 0..=SAMPLES * 2 {
            line.sample((i as f32, 10.), now);
            if line.points.len() >= SAMPLES {
                let vertices = line.vertices(now, 1.);
                assert_eq!(vertices.len(), SAMPLES);
                assert_eq!(vertices[0].xy, line.points[0].xy);
                assert_eq!(vertices.last().unwrap().xy, line.points.back().unwrap().xy);
            }
        }
    }

    #[test]
    fn long_drag_bounds_geometry_without_losing_head() {
        let t = Instant::now();
        let mut line = Trail::new(5., 0x0fdc78, 240, 0.5);
        for x in 0..2000 {
            line.sample((x as f32, 10.), t);
        }
        assert_eq!(line.points.len(), LIMIT);
        let v = line.vertices(t, 1.5);
        assert!(v.len() <= SAMPLES + 1);
        assert_eq!(v.last().unwrap().xy, line.points.back().unwrap().xy);
        assert!(line.outline(t + Duration::from_millis(240), 1.).is_empty());
    }
}
