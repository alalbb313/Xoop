//! A single outstanding capture prevents a slow display driver from
//! blocking the toolbar, accumulating work, or delaying pointer events.
use super::*;
use std::sync::mpsc;

const DIAMETER: f32 = 230.;

#[derive(Clone)]
struct Job {
    center: [i32; 2],
    edge: u32,
    zoom: f32,
    source: Source,
}
#[derive(Clone)]
enum Source {
    Board(Bitmap),
    Desktop((i32, i32)),
}
struct Worker {
    request: mpsc::SyncSender<Job>,
    reply: mpsc::Receiver<Option<RgbaImage>>,
    busy: bool,
}
impl Worker {
    fn new() -> Option<Self> {
        let (request, input) = mpsc::sync_channel::<Job>(1);
        let (output, reply) = mpsc::channel();
        std::thread::Builder::new()
            .name("Xoop magnifier".into())
            .spawn(move || {
                while let Ok(job) = input.recv() {
                    if output.send(job.render()).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            request,
            reply,
            busy: false,
        })
    }
}

pub(super) struct Lens {
    pub override_on: Option<bool>,
    zoom: f32,
    worker: Option<Worker>,
    frame: Option<Bitmap>,
    rect: Rect,
    last: Option<Job>,
}

impl Default for Lens {
    fn default() -> Self {
        Self {
            override_on: None,
            zoom: 1.5,
            worker: None,
            frame: None,
            rect: Rect::new(0., 0., 0., 0.),
            last: None,
        }
    }
}

impl Lens {
    pub(super) fn update(
        &mut self,
        ui: &mut Ui<'_>,
        pos: Option<Point>,
        view: View,
        origin: (i32, i32),
        live: bool,
        source: &Bitmap,
    ) {
        let Some(at) = pos.filter(|&pt| inside(view.bounds, pt)) else {
            self.frame = None;
            self.worker = None;
            self.last = None;
            return;
        };
        let input = ui.input();
        if input.command && input.scroll != 0. {
            self.zoom = (self.zoom * if input.scroll < 0. { 1.1 } else { 1. / 1.1 }).clamp(1.2, 4.);
        }
        let scale = 1. / view.scale.0.max(0.01);
        let center = view.pixel(at);
        let edge = (DIAMETER * scale).round().clamp(4., 2048.) as u32;
        self.rect = Rect::new(
            at.0 - DIAMETER / 2.,
            at.1 - DIAMETER / 2.,
            DIAMETER,
            DIAMETER,
        );
        if self.worker.is_none() {
            self.worker = Worker::new();
        }
        if let Some(worker) = &mut self.worker {
            match worker.reply.try_recv() {
                Ok(frame) => {
                    self.frame = frame.and_then(|image| {
                        Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
                    });
                    if self.frame.is_none() {
                        self.last = None;
                    }
                    worker.busy = false;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.worker = None;
                    return;
                }
                _ => (),
            }
            // demo_fx already schedules one animation frame every refresh.
            // A second wake after every sample would spin even when idle.
            if !worker.busy {
                let src = if live {
                    Source::Desktop(origin)
                } else {
                    Source::Board(source.clone())
                };
                let job = Job {
                    center: [center.0.round() as i32, center.1.round() as i32],
                    edge,
                    zoom: self.zoom,
                    source: src,
                };
                if self
                    .last
                    .as_ref()
                    .is_none_or(|last| !last.same_sample(&job))
                    && worker.request.try_send(job.clone()).is_ok()
                {
                    self.last = Some(job);
                    worker.busy = true;
                }
            }
        }
        if let Some(bitmap) = &self.frame {
            place(ui, self.rect, bitmap);
        }
    }

    pub(super) fn composite(&self, dst: &mut RgbaImage, scale: f32, origin: Point) {
        if let Some(frame) = &self.frame {
            let (w, h) = frame.size();
            if let Some(src) = image::ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, frame.rgba()) {
                blit(
                    dst,
                    scale,
                    Rect::new(
                        self.rect.x - origin.0 / scale,
                        self.rect.y - origin.1 / scale,
                        self.rect.w,
                        self.rect.h,
                    ),
                    &src,
                );
            }
        }
    }
}

fn place(ui: &mut Ui<'_>, r: Rect, bitmap: &Bitmap) {
    ui.container(Style::row().absolute().left(r.x).top(r.y).size(r.w, r.h))
        .children(|ui| {
            ui.image(bitmap).size(r.w, r.h);
        });
}

pub(super) fn show(ui: &mut Ui<'_>, r: Rect, img: &RgbaImage) {
    if let Some(bitmap) = Bitmap::from_rgba(img.width(), img.height(), img.as_raw().clone()) {
        place(ui, r, &bitmap);
    }
}

pub(super) fn blit(
    dst: &mut RgbaImage,
    scale: f32,
    r: Rect,
    src: &impl image::GenericImageView<Pixel = Rgba<u8>>,
) {
    let (x, y) = ((r.x * scale).round() as i64, (r.y * scale).round() as i64);
    let (w, h) = (
        (r.w * scale).round().max(1.) as u32,
        (r.h * scale).round().max(1.) as u32,
    );
    if src.dimensions() == (w, h) {
        image::imageops::overlay(dst, src, x, y);
    } else {
        let scaled = image::imageops::resize(src, w, h, image::imageops::FilterType::Triangle);
        image::imageops::overlay(dst, &scaled, x, y);
    }
}

impl Job {
    // Bitmap clones share immutable RGBA. Keep only the current source
    // alive while the lens is visible, and never cache a live desktop.
    fn same_sample(&self, job: &Self) -> bool {
        let same_image = match (&self.source, &job.source) {
            (Source::Board(a), Source::Board(b)) => {
                a.size() == b.size() && std::ptr::eq(a.rgba(), b.rgba())
            }
            _ => false,
        };
        same_image && self.center == job.center && self.edge == job.edge && self.zoom == job.zoom
    }

    fn render(self) -> Option<RgbaImage> {
        let edge = self.edge;
        let radius = edge as f32 / 2.;
        let inner = radius - (edge / 100).max(1) as f32;
        let zoom = self.zoom.clamp(1.2, 4.);
        let (w, h, pixels, cx, cy);
        let capture;
        match &self.source {
            Source::Board(bitmap) => {
                (w, h) = bitmap.size();
                pixels = bitmap.rgba();
                [cx, cy] = self.center;
            }
            Source::Desktop((left, top)) => {
                let half = (radius / zoom).ceil() as i32 + 1;
                let side = half * 2 + 1;
                let region = [
                    left + self.center[0] - half,
                    top + self.center[1] - half,
                    side,
                    side,
                ];
                capture = capture::region(region).ok()?;
                (w, h) = capture.dimensions();
                pixels = capture.as_raw().as_slice();
                (cx, cy) = (half, half);
            }
        }
        let read = |x: usize, y: usize| {
            let at = (y * w as usize + x) * 4;
            [
                pixels[at] as f32,
                pixels[at + 1] as f32,
                pixels[at + 2] as f32,
            ]
        };
        let pixel = |x: f32, y: f32| {
            let px = (cx as f32 + x / zoom).clamp(0., w as f32 - 1.);
            let py = (cy as f32 + y / zoom).clamp(0., h as f32 - 1.);
            let (l, t) = (px as usize, py as usize);
            let (r, b) = ((l + 1).min(w as usize - 1), (t + 1).min(h as usize - 1));
            let (fx, fy) = (px.fract(), py.fract());
            let (a, b, c, d) = (read(l, t), read(r, t), read(l, b), read(r, b));
            [0, 1, 2]
                .map(|i| (a[i] + (b[i] - a[i]) * fx) * (1. - fy) + (c[i] + (d[i] - c[i]) * fx) * fy)
        };
        Some(RgbaImage::from_fn(edge, edge, |x, y| {
            let (dx, dy) = (x as f32 - radius, y as f32 - radius);
            let d2 = dx * dx + dy * dy;
            if d2 > radius * radius {
                return Rgba([0; 4]);
            }
            let border = if d2 > inner * inner {
                let d = d2.sqrt();
                (d - inner + 0.5).min(radius - d + 0.5).clamp(0., 1.)
            } else {
                0.
            };
            let [r, g, b] = pixel(dx, dy).map(|p| (p + (245. - p) * border).round() as u8);
            Rgba([r, g, b, 255])
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unchanged_lens_uses_the_current_bitmap_only() {
        let job = Job {
            center: [4, 4],
            edge: 30,
            zoom: 2.,
            source: Source::Board(Bitmap::from_rgba(8, 8, vec![0; 8 * 8 * 4]).unwrap()),
        };
        assert!(job.same_sample(&job.clone()));
        assert!(!job.same_sample(&Job {
            center: [5, 4],
            ..job.clone()
        }));
        assert!(!job.same_sample(&Job {
            zoom: 3.,
            ..job.clone()
        }));
        assert!(!job.same_sample(&Job {
            source: Source::Board(Bitmap::from_rgba(8, 8, vec![0; 8 * 8 * 4]).unwrap()),
            ..job.clone()
        }));
    }

    #[test]
    fn lens_samples_center_and_clips_at_edges() {
        let board = RgbaImage::from_fn(20, 20, |x, y| Rgba([x as u8, y as u8, 16, 255]));
        let view = Job {
            center: [1, 19],
            edge: 20,
            zoom: 2.,
            source: Source::Board(Bitmap::from_rgba(20, 20, board.into_raw()).unwrap()),
        };
        let image = view.render().unwrap();
        assert_eq!(image[(10, 10)], Rgba([1, 19, 16, 255]));
        assert_eq!(image[(14, 10)], Rgba([3, 19, 16, 255]));
        assert_eq!(image[(4, 14)], Rgba([0, 19, 16, 255]));
        assert_eq!(image[(0, 0)], Rgba([0; 4]));
    }
}
