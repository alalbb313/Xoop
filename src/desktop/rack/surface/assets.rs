//! Single background reader for preview images and full-size pins.
//! Nothing is read from the passive clipboard here. With the window closed
//! a deliberate 600 ms dwell at a screen edge can reopen the rack.
use super::*;
use std::sync::{
    Mutex, Weak,
    atomic::AtomicBool,
    mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
};
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
const WARM_TIME: Duration = Duration::from_secs(5);
const WARM_BYTES: usize = 8 << 20;

enum Job {
    Animate(PathBuf, Weak<()>),
    Cover(i32, PathBuf),
    Preview(i32, PathBuf),
    Pin(i32, PathBuf),
}
enum Done {
    Animated(Weak<()>, Option<Animation>),
    Cover(i32, Option<Bitmap>, Option<PathBuf>),
    Preview(i32, Option<Bitmap>),
    Pin(i32, Option<Content>),
    Edge,
    Trim(Instant),
}
struct Playing {
    id: i32,
    animation: Option<Animation>,
    _lifetime: Arc<()>,
}
pub(super) struct Images {
    tx: SyncSender<Job>,
    playing: Option<Playing>,
    rx: Receiver<Done>,
    monitor: Arc<AtomicBool>,
    edge: bool,
    cache: HashMap<i32, Option<Bitmap>>,
    visible: Vec<i32>,
    closed: Option<Instant>,
    trim: Arc<Mutex<Option<Instant>>>,
    loading: std::collections::HashSet<i32>,
    pin: Option<(i32, Option<Content>)>,
}
fn read(path: &Path) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(65536);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    reader.decode().ok()
}
#[cfg(windows)]
fn top() -> Option<isize> {
    let mut p = POINT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetCursorPos(&mut p) == 0 {
            return None;
        }
        let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let r = info.rcMonitor;
        if p.y > r.top + 40 || p.x < r.left + 16 || p.x >= r.right - 16 {
            return None;
        }
        let b = Rect::new(
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        );
        let dpi = crate::platform::refresh::scale(b);
        ((p.y - r.top) as f32 <= 10. * dpi
            && (p.x - r.left) as f32 >= 18. * dpi
            && (r.right - p.x) as f32 >= 18. * dpi)
            .then_some(monitor as isize)
    }
}
impl Images {
    pub fn new(wake: cpui::Waker, enabled: bool, dir: PathBuf) -> Result<Self> {
        let (tx, jobs) = mpsc::sync_channel(24);
        let (output, rx) = mpsc::channel();
        let monitor = Arc::new(AtomicBool::new(enabled));
        let active = monitor.clone();
        let trim = Arc::new(Mutex::new(None::<Instant>));
        let deadline = trim.clone();
        std::thread::Builder::new()
            .name("Xoop rack previews".into())
            .spawn(move || {
                #[cfg(windows)]
                use windows_sys::Win32::System::Com::{
                    COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
                };
                #[cfg(windows)]
                let com =
                    unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) } >= 0;
                let mut dwell: Option<(_, Instant, bool)> = None;
                loop {
                    let due = deadline
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take_if(|at| at.elapsed() >= WARM_TIME);
                    if let Some(at) = due {
                        if output.send(Done::Trim(at)).is_err() {
                            break;
                        }
                        wake.wake();
                    }
                    let ready = match jobs.recv_timeout(STEP) {
                        Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            let Some(id) = active.load(Ordering::Acquire).then(top).flatten()
                            else {
                                dwell = None;
                                continue;
                            };
                            match dwell {
                                Some((last, t, false))
                                    if id == last && t.elapsed() >= Duration::from_millis(600) =>
                                {
                                    dwell = Some((id, t, true));
                                    Done::Edge
                                }
                                Some((last, ..)) if id == last => continue,
                                _ => {
                                    dwell = Some((id, Instant::now(), false));
                                    continue;
                                }
                            }
                        }
                        Ok(Job::Animate(path, active)) => {
                            if active.strong_count() == 0 {
                                continue;
                            }
                            let animation = Animation::open(&path, &active);
                            if active.strong_count() == 0 {
                                continue;
                            }
                            Done::Animated(active, animation)
                        }
                        Ok(Job::Cover(id, path)) => {
                            let bitmap = read(&path)
                                .map(|p| p.thumbnail(640, 640).into_rgba8())
                                .and_then(|b| {
                                    Bitmap::from_rgba(b.width(), b.height(), b.into_raw())
                                })
                                .or_else(|| cover(&path, 640));
                            let file = bitmap.as_ref().and_then(|b| {
                                let (w, h) = b.size();
                                prepare::write_png(&dir, w, h, b.rgba(), &false.into()).ok()
                            });
                            Done::Cover(id, bitmap, file)
                        }
                        Ok(Job::Preview(id, path)) => {
                            let bitmap = read(&path).and_then(|image| {
                                let rgba = if image.width() > 800 || image.height() > 600 {
                                    image.thumbnail(800, 600).into_rgba8()
                                } else {
                                    image.into_rgba8()
                                };
                                Bitmap::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
                            });
                            Done::Preview(id, bitmap)
                        }
                        Ok(Job::Pin(id, path)) => {
                            Done::Pin(id, read(&path).map(|p| Content::Image(p.into_rgba8())))
                        }
                    };
                    if output.send(ready).is_err() {
                        break;
                    }
                    wake.wake();
                }
                #[cfg(windows)]
                if com {
                    unsafe { CoUninitialize() }
                }
            })?;
        Ok(Self {
            tx,
            playing: None,
            rx,
            monitor,
            edge: false,
            cache: HashMap::new(),
            visible: Vec::new(),
            closed: None,
            trim,
            loading: Default::default(),
            pin: None,
        })
    }
    pub fn monitor(&self, enabled: bool) {
        self.monitor.store(enabled, Ordering::Release)
    }
    pub fn entered(&mut self) -> bool {
        std::mem::take(&mut self.edge)
    }
    pub fn collect(&mut self, deck: &mut Deck) {
        while let Ok(result) = self.rx.try_recv() {
            match result {
                Done::Animated(active, animation) => {
                    if let Some(playing) = &mut self.playing
                        && active.strong_count() != 0
                    {
                        playing.animation = animation
                    }
                }
                Done::Cover(id, bitmap, file) => {
                    self.loading.remove(&id);
                    if deck.get(id).is_none() {
                        continue;
                    }
                    if let Some(img) = &bitmap
                        && let Some(file) = file
                    {
                        let (w, h) = img.size();
                        let _ = deck.edit(|cards| {
                            if let Some(c) = cards.iter_mut().find(|c| c.id == id) {
                                c.thumb_path = file.to_string_lossy().into_owned();
                                c.card_type = 2;
                                c.aspect = w as f32 / h as f32;
                            }
                        });
                    }
                    self.remember(id, bitmap);
                }
                Done::Preview(id, image) => {
                    self.loading.remove(&id);
                    let Some(c) = deck.cards.iter_mut().find(|c| c.id == id) else {
                        continue;
                    };
                    if let Some(img) = &image
                        && c.card_type == 0
                    {
                        let (w, h) = img.size();
                        c.aspect = w as f32 / h as f32;
                    }
                    self.remember(id, image);
                }
                Done::Pin(id, image) => self.pin = Some((id, image)),
                Done::Edge => self.edge = true,
                Done::Trim(at) => self.release_if_closed(at),
            }
        }
    }

    fn release_if_closed(&mut self, at: Instant) {
        // A delayed wake from an earlier close must not evict a new frame.
        if self.closed == Some(at) {
            self.cache = HashMap::new();
            self.visible = Vec::new();
            art::release_images();
            motion::release_target();
        }
    }

    fn remember(&mut self, id: i32, image: Option<Bitmap>) {
        if let Some(at) = self.closed {
            if at.elapsed() >= WARM_TIME || !self.visible.contains(&id) {
                return;
            }
            self.cache.insert(id, image);
            trim_warm(&mut self.cache, &self.visible);
        } else {
            self.cache.insert(id, image);
        }
    }

    // Called after the deck change is committed. A departing card's sprite
    // already owns its pixels, and full-size pins have their own channel.
    pub fn retain_deck(&mut self, deck: &Deck) {
        self.cache.retain(|id, _| deck.get(*id).is_some());
        if self
            .playing
            .as_ref()
            .is_some_and(|p| deck.get(p.id).is_none())
        {
            self.stop_preview();
        }
    }

    pub fn close(&mut self) {
        self.stop_preview();
        if self.closed.is_some() {
            return;
        }
        let at = Instant::now();
        self.closed = Some(at);
        self.cache.retain(|id, _| self.visible.contains(id));
        trim_warm(&mut self.cache, &self.visible);
        // Schedule even for an empty rack: the basket, envelope and card
        // renderer have their own UI-thread caches outside the thumbnails.
        *self.trim.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
    }

    pub fn keep(&mut self, visible: &[frame::Place]) {
        if self.closed.take().is_some() {
            *self.trim.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        self.visible.clear();
        self.visible.extend(visible.iter().map(|p| p.id));
        if self.cache.len() > self.visible.len() + 4 {
            self.cache
                .retain(|id, _| visible.iter().any(|p| p.id == *id))
        }
    }
    pub fn get(&mut self, c: &Card) -> Option<&Bitmap> {
        let recording = c.kind == 2 && c.thumb_path.is_empty();
        let path: &str = if recording { &c.path } else { c.image_path()? };
        if !self.cache.contains_key(&c.id)
            && !self.loading.contains(&c.id)
            && self
                .tx
                .try_send(if recording {
                    Job::Cover(c.id, path.into())
                } else {
                    Job::Preview(c.id, path.into())
                })
                .is_ok()
        {
            self.loading.insert(c.id);
        }
        self.cache.get(&c.id)?.as_ref()
    }
    pub fn stop_preview(&mut self) {
        self.playing = None
    }
    pub fn preview(&mut self, ui: &mut Ui<'_>, c: &Card) -> Option<Bitmap> {
        if self.playing.as_ref().is_none_or(|p| p.id != c.id) {
            self.stop_preview();
            let lifetime = Arc::new(());
            let job = Job::Animate(c.path.clone().into(), Arc::downgrade(&lifetime));
            if self.tx.try_send(job).is_ok() {
                self.playing = Some(Playing {
                    id: c.id,
                    animation: None,
                    _lifetime: lifetime,
                });
            }
        }
        if let Some(animation) = self.playing.as_ref().and_then(|p| p.animation.as_ref()) {
            return Some(animation.current(ui).clone());
        }
        self.get(c).cloned()
    }
    pub fn pin(&mut self, c: &Card) -> Result<()> {
        self.tx
            .try_send(Job::Pin(c.id, c.path.clone().into()))
            .map_err(|_| anyhow::anyhow!("rack busy"))
    }
    pub fn pinned(&mut self) -> Option<(i32, Option<Content>)> {
        self.pin.take()
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        // Disabling or replacing the rack also stops its timer.
        art::release_images();
        motion::release_target();
    }
}

// Stacked edge cards are drawn first. Prefer the unobscured cards at the
// end of the last frame when the shelf stays hidden.
fn trim_warm(cache: &mut HashMap<i32, Option<Bitmap>>, visible: &[i32]) {
    let mut remaining = WARM_BYTES;
    for id in visible.iter().rev() {
        if let Some(Some(bitmap)) = cache.get(id) {
            if let Some(left) = remaining.checked_sub(bitmap.rgba().len()) {
                remaining = left;
            } else {
                cache.remove(id);
            }
        }
    }
}

struct Animation {
    frames: Vec<(Duration, Bitmap)>,
    started: Instant,
}
impl Animation {
    fn open(path: &Path, active: &Weak<()>) -> Option<Self> {
        use image::{
            AnimationDecoder, ImageDecoder, ImageFormat,
            codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
        };
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 << 20);
        let reader = image::ImageReader::open(path)
            .ok()?
            .with_guessed_format()
            .ok()?;
        let format = reader.format()?;
        let raw = reader.into_inner();
        let mut data = match format {
            ImageFormat::Gif => {
                let mut decoder = GifDecoder::new(raw).ok()?;
                decoder.set_limits(limits).ok()?;
                decoder.into_frames()
            }
            ImageFormat::Png => {
                let decoder = PngDecoder::with_limits(raw, limits).ok()?;
                if !decoder.is_apng().ok()? {
                    return None;
                }
                decoder.apng().ok()?.into_frames()
            }
            ImageFormat::WebP => {
                let mut decoder = WebPDecoder::new(raw).ok()?;
                decoder.set_limits(limits).ok()?;
                if !decoder.has_animation() {
                    return None;
                }
                decoder.into_frames()
            }
            _ => return None,
        };
        let mut frames = Vec::new();
        let mut budget = 64usize << 20;
        let mut end = Duration::ZERO;
        loop {
            if active.strong_count() == 0 {
                return None;
            }
            let Some(frame) = data.next() else { break };
            if frames.len() >= 600 {
                return None;
            }
            let frame = frame.ok()?;
            let (n, d) = frame.delay().numer_denom_ms();
            let ms = n / d.max(1);
            let delay = if format == ImageFormat::Png && ms == 0 {
                100
            } else {
                ms.clamp(20, 1000)
            };
            let pixels = frame.into_buffer();
            let pixels = if pixels.width() > 800 || pixels.height() > 600 {
                image::DynamicImage::ImageRgba8(pixels)
                    .thumbnail(800, 600)
                    .into_rgba8()
            } else {
                pixels
            };
            budget = budget.checked_sub(pixels.len())?;
            end += Duration::from_millis(delay as u64);
            let bitmap = Bitmap::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())?;
            frames.push((end, bitmap));
        }
        (frames.len() > 1).then(|| Self {
            frames,
            started: Instant::now(),
        })
    }
    fn current(&self, ui: &mut Ui<'_>) -> &Bitmap {
        let cycle = self.frames.last().unwrap().0.as_millis() as u64;
        let now = Duration::from_millis(self.started.elapsed().as_millis() as u64 % cycle);
        let i = self.frames.partition_point(|(end, _)| *end <= now);
        let (end, bitmap) = &self.frames[i];
        ui.request_repaint_after(*end - now);
        bitmap
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_releases_images_after_idle_and_reopening_cancels_the_release() {
        let token = Arc::new(());
        let active = Arc::downgrade(&token);
        let mut images = Images {
            tx: mpsc::sync_channel(1).0,
            rx: mpsc::channel().1,
            monitor: Arc::new(AtomicBool::new(false)),
            edge: false,
            playing: Some(Playing {
                id: 2,
                animation: None,
                _lifetime: token,
            }),
            visible: (2..=6).collect(),
            closed: None,
            trim: Default::default(),
            loading: Default::default(),
            pin: Some((7, None)),
            cache: HashMap::new(),
        };
        let bytes = 800 * 600 * 4;
        let bitmap = Bitmap::from_rgba(800, 600, vec![0; bytes]).unwrap();
        for id in 1..=6 {
            images.remember(id, Some(bitmap.clone()));
        }
        images.close();
        assert_eq!(active.strong_count(), 0);
        assert_eq!(images.cache.len(), WARM_BYTES / bytes);
        images.remember(1, Some(bitmap));
        assert!(!images.cache.contains_key(&1));
        assert_eq!(images.pinned().unwrap().0, 7);
        assert!(images.trim.lock().unwrap().is_some());
        let closed = images.closed.unwrap();
        assert_eq!(images.cache.len(), WARM_BYTES / bytes);
        assert!(!images.cache.contains_key(&2));
        assert!(images.cache.contains_key(&6));
        images.keep(&[]);
        assert!(images.trim.lock().unwrap().is_none());
        assert!(images.closed.is_none());
        images.release_if_closed(closed);
        assert!(images.cache.contains_key(&6));
        images.visible.push(6);
        images.close();
        images.release_if_closed(images.closed.unwrap());
        assert!(images.cache.is_empty());
        assert!(images.visible.is_empty());
        images.remember(6, None);
        assert!(images.cache.is_empty());
    }
}

// Use Explorer's thumbnail provider on the background worker. This also
// covers video codecs installed by the user, without starting a media player.
#[cfg(windows)]
pub(in crate::desktop) fn cover(path: &Path, side: i32) -> Option<Bitmap> {
    use windows::{
        Win32::{
            Foundation::SIZE,
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
            },
        },
        core::HSTRING,
    };
    use windows_sys::Win32::Graphics::Gdi::*;
    unsafe {
        let name = HSTRING::from(path.as_os_str());
        let provider: IShellItemImageFactory = SHCreateItemFromParsingName(&name, None).ok()?;
        let handle = provider
            .GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY)
            .ok()?
            .0;
        let mut bm = BITMAP::default();
        let valid = GetObjectW(handle, size_of::<BITMAP>() as i32, (&raw mut bm).cast()) != 0;
        let result =
            if valid && (1..=1024).contains(&bm.bmWidth) && (1..=1024).contains(&bm.bmHeight) {
                let w = bm.bmWidth as u32;
                let h = bm.bmHeight as u32;
                let mut info = BITMAPINFO::default();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: bm.bmWidth,
                    biHeight: -bm.bmHeight,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                };
                let mut pixels = vec![0u8; (w * h * 4) as usize];
                let dc = GetDC(std::ptr::null_mut());
                let n = GetDIBits(
                    dc,
                    handle,
                    0,
                    h,
                    pixels.as_mut_ptr().cast(),
                    &mut info,
                    DIB_RGB_COLORS,
                );
                ReleaseDC(std::ptr::null_mut(), dc);
                if n == h as i32 {
                    for pixel in pixels.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                        pixel[3] = 255;
                    }
                    Bitmap::from_rgba(w, h, pixels)
                } else {
                    None
                }
            } else {
                None
            };
        DeleteObject(handle);
        result
    }
}

#[cfg(unix)]
fn top() -> Option<(i32, i32)> {
    let (x, y) = crate::desktop::pointer()?;
    let (x, y) = (x as f32, y as f32);
    #[cfg(target_os = "macos")]
    let b = {
        use objc2_core_foundation::{CGPoint, CGRect};
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGGetDisplaysWithPoint(
                point: CGPoint,
                maximum: u32,
                displays: *mut u32,
                count: *mut u32,
            ) -> i32;
            fn CGDisplayBounds(id: u32) -> CGRect;
        }
        let (mut id, mut n) = (0, 0);
        if unsafe {
            CGGetDisplaysWithPoint(CGPoint::new(x as _, y as _), 1, &raw mut id, &raw mut n)
        } != 0
            || n == 0
        {
            return None;
        }
        let b = unsafe { CGDisplayBounds(id) };
        Rect::new(
            b.origin.x as f32,
            b.origin.y as f32,
            b.size.width as f32,
            b.size.height as f32,
        )
    };
    #[cfg(target_os = "linux")]
    let b = crate::platform::screens()
        .ok()?
        .into_iter()
        .find(|s| s.bounds.contains(x, y))?
        .bounds;
    let dpi = crate::platform::refresh::scale(b);
    (y >= b.y && y <= b.y + 10. * dpi && x >= b.x + 18. * dpi && x <= b.x + b.w - 18. * dpi)
        .then_some((b.x as i32, b.y as i32))
}

#[cfg(unix)]
pub(in crate::desktop) fn cover(path: &Path, side: i32) -> Option<Bitmap> {
    let side = side.clamp(1, 1024) as u32;
    let movie = path.extension().and_then(|x| x.to_str()).is_some_and(|s| {
        matches!(
            s.to_ascii_lowercase().as_str(),
            "mp4" | "webm" | "mov" | "mkv" | "avi"
        )
    });
    let image = if movie {
        if !path.is_absolute() || !path.is_file() {
            return None;
        }
        let result = crate::desktop::runtime::ffmpeg::command()
            .ok()?
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file,pipe",
                "-i",
            ])
            .arg(path)
            .args([
                "-frames:v",
                "1",
                "-vf",
                &format!("scale={side}:{side}:force_original_aspect_ratio=decrease"),
                "-f",
                "image2pipe",
                "-c:v",
                "png",
                "pipe:1",
            ])
            .output()
            .ok()?;
        if !result.status.success() {
            return None;
        }
        image::load_from_memory(&result.stdout).ok()?
    } else {
        read(path)?.thumbnail(side, side)
    }
    .into_rgba8();
    Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
}
