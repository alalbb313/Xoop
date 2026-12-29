//! Shared editing, ordering and preview for a collage or one image per
//! document page. Workers handle decoding, layout previews and file encoding.
mod artboard;
mod clipboard;
mod document;
mod editor;
#[cfg_attr(unix, path = "collage/import_unix.rs")]
mod import;
mod partition;
mod pdf;
mod pptx;
#[cfg(test)]
mod tests;

use super::{Request, bitmap, file_name, load_image};
use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use cpui::{Bitmap, FileDialog, FileDialogOutcome, Ui};
use document::{Format, Paper, Settings};
use image::{Rgba, RgbaImage};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
};

const MAX_PAGES: usize = 16;
// Split cells may share a single source. Keep imports and document pages
// bounded separately from the number of items on the artboard.
const MAX_CONTAINERS: usize = 256;
const MAX_PIXELS: u64 = 32_000_000;
const LIMIT: &str = "图片或 PDF，最多 16 页";
const PIXELS: &str = "图片超过 3200 万像素";
const PICK: &str = "collage-picker";

#[derive(Clone, Copy)]
enum SaveAs {
    Image(crate::desktop::StillFormat),
    Document(Settings),
}
impl SaveAs {
    fn dialog(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Image(format) => ("collage-image", format.label(), format.extension()),
            Self::Document(s) => ("collage-document", s.format.label(), s.format.extension()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Layout {
    Horizontal,
    Vertical,
    #[default]
    Grid,
}

#[derive(Clone, Copy)]
struct Design {
    layout: Layout,
    gap: u32,
    columns: u32,
    border: u32,
    radius: u32,
    background: u32,
    opacity: u32,
    output: Option<(u32, u32)>,
    // Only user-entered axes constrain locked reflow.
    fixed: [bool; 2],
    // User-adjusted grid boundaries in ten-thousandths of usable space.
    cuts: [[u16; MAX_CONTAINERS - 1]; 2],
}

impl Default for Design {
    fn default() -> Self {
        Self {
            layout: Layout::default(),
            gap: 0,
            columns: 0,
            border: 0,
            radius: 0,
            background: 0xffffff,
            opacity: 100,
            output: None,
            fixed: [false; 2],
            cuts: [[0; MAX_CONTAINERS - 1]; 2],
        }
    }
}

#[derive(Clone)]
struct Part {
    label: String,
    image: Arc<RgbaImage>,
    turns: u8,
    mirror: bool,
    group: partition::Group,
    placement: Option<partition::Placement>,
    // Empty layouts have a logical size and a one-pixel background swatch.
    blank: Option<(u32, u32)>,
}

impl Part {
    fn new(label: String, image: RgbaImage) -> Self {
        Self {
            label,
            image: Arc::new(image),
            turns: 0,
            mirror: false,
            group: Default::default(),
            placement: None,
            blank: None,
        }
    }
    fn size(&self) -> (u32, u32) {
        let (w, h) = self.blank.unwrap_or_else(|| self.image.dimensions());
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }
    fn sample(&self, x: u32, y: u32, w: u32, h: u32) -> Rgba<u8> {
        if self.blank.is_some() {
            return self.image[(0, 0)];
        }
        let x = if self.mirror { w - 1 - x } else { x };
        let (sx, sy, sw, sh) = match self.turns {
            1 => (y, w - 1 - x, h, w),
            2 => (w - 1 - x, h - 1 - y, w, h),
            3 => (h - 1 - y, x, h, w),
            _ => (x, y, w, h),
        };
        if (sw, sh) == self.image.dimensions() {
            return self.image[(sx, sy)];
        }
        image::imageops::sample_bilinear(
            self.image.as_ref(),
            (sx as f32 + 0.5) / sw as f32,
            (sy as f32 + 0.5) / sh as f32,
        )
        .unwrap()
    }
}

fn choice(ui: &mut Ui<'_>, title: &str, selected: bool, busy: bool) -> bool {
    let b = ui.button(title).small().disabled(busy);
    if selected {
        b.primary().clicked();
        false
    } else {
        b.ghost().clicked()
    }
}

fn preview_scale(w: u32, h: u32) -> f64 {
    (1200. / w as f64).min(900. / h as f64).min(1.)
}

struct Plan {
    size: (u32, u32),
    tiles: Vec<(u32, u32, u32, u32)>,
    axes: [Vec<u32>; 2],
}

// Keep the total exact despite rounding. A dragged divider cannot cross
// another divider or make a zero-width cell.
fn distribute(items: &mut [u32], available: u32, cuts: &[u16]) -> Result<()> {
    let count = items.len() as u32;
    ensure!(available >= count && available <= 32768, PIXELS);
    let total = items.iter().sum::<u32>() as u64;
    let (mut original, mut used) = (0u64, 0u32);
    for (i, item) in items.iter_mut().enumerate() {
        original += u64::from(*item);
        let next = if i + 1 == count as usize {
            available
        } else if cuts[i] != 0 {
            (u32::from(cuts[i]) * available + 5000) / 10000
        } else {
            ((original * u64::from(available) + total / 2) / total) as u32
        };
        let next = next.clamp(used + 1, available - (count - i as u32 - 1));
        *item = next - used;
        used = next;
    }
    Ok(())
}

impl Design {
    fn dimensions(self, parts: &[Part]) -> Result<(u32, u32)> {
        Ok(self.plan(parts)?.size)
    }

    fn plan(self, parts: &[Part]) -> Result<Plan> {
        ensure!((1..=MAX_CONTAINERS).contains(&parts.len()), LIMIT);
        if parts
            .iter()
            .any(|p| p.placement.is_some_and(|v| v.current(self)))
        {
            return self.placed_plan(parts);
        }
        let cols = match self.layout {
            Layout::Horizontal => parts.len(),
            Layout::Vertical => 1,
            Layout::Grid if self.columns != 0 => (self.columns as usize).min(parts.len()),
            Layout::Grid => (parts.len() as f32).sqrt().ceil() as usize,
        };
        let mut widths = vec![0; cols];
        let mut heights = vec![0; parts.len().div_ceil(cols)];
        for (i, p) in parts.iter().enumerate() {
            let (w, h) = p.size();
            ensure!(
                (1..=32_768).contains(&w) && (1..=32_768).contains(&h),
                PIXELS
            );
            widths[i % cols] = widths[i % cols].max(w);
            heights[i / cols] = heights[i / cols].max(h);
        }
        let border = self.border.min(400);
        let gap = self.gap.min(200);
        let edge =
            |items: &[u32], i: usize| border + items[..i].iter().sum::<u32>() + gap * i as u32;
        let extent = |items: &[u32]| edge(items, items.len()) - gap + border;
        let (w, h) = self
            .output
            .unwrap_or_else(|| (extent(&widths), extent(&heights)));
        let usable =
            |size: u32, count: usize| size.saturating_sub(2 * border + gap * (count as u32 - 1));
        let (cols_px, rows_px) = (usable(w, widths.len()), usable(h, heights.len()));
        distribute(&mut widths, cols_px, &self.cuts[0])?;
        distribute(&mut heights, rows_px, &self.cuts[1])?;
        ensure!(
            w <= 32_768 && h <= 32_768 && u64::from(w) * u64::from(h) <= MAX_PIXELS,
            PIXELS
        );
        let tiles = parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                let (iw, ih) = part.size();
                let (col, row) = (i % cols, i / cols);
                let fit = (widths[col] as f64 / iw as f64).min(heights[row] as f64 / ih as f64);
                let fit = if self.output.is_some() || self.cuts.iter().flatten().any(|&v| v != 0) {
                    fit
                } else {
                    fit.min(1.)
                };
                let iw = ((iw as f64 * fit).round() as u32).clamp(1, widths[col]);
                let ih = ((ih as f64 * fit).round() as u32).clamp(1, heights[row]);
                (
                    edge(&widths, col) + (widths[col] - iw) / 2,
                    edge(&heights, row) + (heights[row] - ih) / 2,
                    iw,
                    ih,
                )
            })
            .collect();
        Ok(Plan {
            size: (w, h),
            tiles,
            axes: [widths, heights],
        })
    }

    fn fill(self) -> Rgba<u8> {
        let [_, r, g, b] = self.background.to_be_bytes();
        let a = ((self.opacity.min(100) * 255 + 50) / 100) as u8;
        if a == 0 {
            Rgba([0; 4])
        } else {
            Rgba([r, g, b, a])
        }
    }
}

// Straight RGBA source-over. The background opacity applies only to the
// artboard. Keep semi-transparent edges intact when exporting a transparent PNG.
fn over(src: Rgba<u8>, bg: Rgba<u8>) -> Rgba<u8> {
    let a = u32::from(src[3]);
    if a == 0 {
        return bg;
    }
    if a == 255 || bg[3] == 0 {
        return src;
    }
    let b = u32::from(bg[3]) * (255 - a);
    let alpha = a * 255 + b;
    let channel =
        |k: usize| ((u32::from(src[k]) * a * 255 + u32::from(bg[k]) * b + alpha / 2) / alpha) as u8;
    Rgba([
        channel(0),
        channel(1),
        channel(2),
        ((alpha + 127) / 255) as u8,
    ])
}

// Precompute the two pixel offsets and an 8-bit interpolation weight per
// axis. Preview cost tracks its own size, not the resolution of the originals.
type Tap = (usize, usize, u32);

fn taps(src: u32, dst: u32, stride: usize, flip: bool) -> Vec<Tap> {
    let offset = |n: u32| {
        let n = if flip { src - 1 - n } else { n };
        n as usize * stride
    };
    (0..dst)
        .map(|i| {
            let center = (i as f64 + 0.5) * src as f64 / dst as f64 - 0.5;
            let x = center.clamp(0., (src - 1) as f64);
            let lo = x as u32;
            (
                offset(lo),
                offset((lo + 1).min(src - 1)),
                (x.fract() * 256.).round() as u32,
            )
        })
        .collect()
}

fn filtered(bytes: &[u8], (l, r, u): Tap, (t, b, v): Tap) -> Rgba<u8> {
    let mut alpha = 0;
    let mut rgb = [0; 3];
    for (offset, weight) in [
        (l + t, (256 - u) * (256 - v)),
        (r + t, u * (256 - v)),
        (l + b, (256 - u) * v),
        (r + b, u * v),
    ] {
        let pixel = &bytes[offset..offset + 4];
        let a = u32::from(pixel[3]) * weight;
        alpha += a;
        for i in 0..3 {
            rgb[i] += u32::from(pixel[i]) * a;
        }
    }
    if alpha == 0 {
        return Rgba([0; 4]);
    }
    let [r, g, b] = rgb.map(|channel| ((channel + alpha / 2) / alpha) as u8);
    Rgba([r, g, b, ((alpha + 32768) >> 16) as u8])
}

fn compose(parts: &[Part], design: Design, preview: bool) -> Result<RgbaImage> {
    let plan = design.plan(parts)?;
    let (width, height) = plan.size;
    let scale = if preview {
        preview_scale(width, height)
    } else {
        1.
    };
    let edge = |n: u32| (n as f64 * scale).round() as u32;
    let bg = design.fill();
    let mut result = RgbaImage::from_pixel(edge(width).max(1), edge(height).max(1), bg);
    for (p, (x, y, tw, th)) in parts.iter().zip(plan.tiles) {
        let (iw, ih) = p.size();
        // Round both edges in artboard space to avoid seams between cells.
        let left = edge(x).min(result.width() - 1);
        let top = edge(y).min(result.height() - 1);
        let w = (edge(x + tw) - left).max(1);
        let h = (edge(y + th) - top).max(1);
        let radius = (design.radius.min(200) as f32 * scale as f32).min(w.min(h) as f32 * 0.5);
        if !p.group.plain() || p.blank.is_some() {
            p.paint_group(
                &mut result,
                design,
                (tw as f32, th as f32),
                (left, top, w, h),
            );
            continue;
        }
        let native = (w, h) == (iw, ih);
        if native
            && p.turns == 0
            && !p.mirror
            && radius == 0.
            && bg[3] == 0
            && !plan.axes[0].is_empty()
        {
            image::imageops::replace(&mut result, p.image.as_ref(), left.into(), top.into());
            continue;
        }
        let (xs, ys) = if native {
            (Vec::new(), Vec::new())
        } else {
            let pitch = p.image.width() as usize * 4;
            let (sx, sy) = if p.turns % 2 == 0 {
                (4, pitch)
            } else {
                (pitch, 4)
            };
            (
                taps(iw, w, sx, matches!(p.turns, 1 | 2) != p.mirror),
                taps(ih, h, sy, matches!(p.turns, 2 | 3)),
            )
        };
        for dy in 0..h {
            let ry = radius - dy.min(h - 1 - dy) as f32 - 0.5;
            for dx in 0..w {
                let mut src = if native {
                    p.sample(dx, dy, iw, ih)
                } else {
                    filtered(p.image.as_raw(), xs[dx as usize], ys[dy as usize])
                };
                if ry > 0. {
                    let rx = radius - dx.min(w - 1 - dx) as f32 - 0.5;
                    if rx > 0. {
                        let coverage = (radius + 0.5 - (rx * rx + ry * ry).sqrt()).clamp(0., 1.);
                        src[3] = (src[3] as f32 * coverage).round() as u8;
                    }
                }
                let pixel = &mut result[(left + dx, top + dy)];
                *pixel = over(src, *pixel);
            }
        }
    }
    Ok(result)
}

#[derive(Default)]
struct Budget {
    count: usize,
    pixels: u64,
}
impl Budget {
    fn check(&self, count: usize, pixels: u64) -> Result<()> {
        ensure!(count <= MAX_PAGES.saturating_sub(self.count), LIMIT);
        ensure!(pixels <= MAX_PIXELS.saturating_sub(self.pixels), PIXELS);
        Ok(())
    }
    fn add(&mut self, img: &RgbaImage) -> Result<()> {
        let n = img.as_raw().len() as u64 / 4;
        self.check(1, n)?;
        self.count += 1;
        self.pixels += n;
        Ok(())
    }
}

fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
}

fn load(paths: Vec<PathBuf>, mut budget: Budget) -> Result<Vec<Part>> {
    budget.check(paths.len(), 0)?;
    let mut parts = Vec::new();
    for path in paths {
        let metadata = path.metadata().context("操作失败")?;
        ensure!(metadata.is_file(), "操作失败");
        ensure!(metadata.len() <= 128 << 20, "文件过大");
        let label = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if is_pdf(&path) {
            import::load(&path, &label, &mut parts, &mut budget)?;
        } else {
            let (w, h) = image::ImageReader::open(&path)?
                .with_guessed_format()?
                .into_dimensions()?;
            budget.check(1, u64::from(w) * u64::from(h))?;
            let image = load_image(&path)?;
            budget.add(&image)?;
            parts.push(Part::new(label, image));
        }
    }
    Ok(parts)
}

#[derive(Clone, Copy)]
struct Destination {
    tile: usize,
    cell: usize,
    stretch: bool,
}
enum Outcome {
    PasteMarks,
    PasteMany(Vec<Part>, (f32, f32)),
    Loaded(Vec<Part>, bool, Option<Destination>),
    Saved(PathBuf),
}

#[derive(Default)]
pub(super) struct Collage {
    parts: Vec<Part>,
    design: Design,
    view: editor::View,
    ink: crate::desktop::board::collage::Layer,
    space: Option<artboard::Space>,
    document: bool,
    settings: Settings,
    selected: usize,
    preview: Option<Bitmap>,
    rendering: Option<Receiver<Result<RgbaImage>>>,
    dirty: bool,
    pending: Option<Receiver<Result<Outcome>>>,
    saving: Option<SaveAs>,
    still: crate::desktop::StillFormat,
    status: String,
}
impl Collage {
    pub(super) fn take_tool_color(&mut self) -> Option<u32> {
        self.ink.take_tool_color()
    }

    pub(super) fn take_tool_style(&mut self) -> Option<crate::desktop::board::ToolStyle> {
        self.ink.take_tool_style()
    }

    pub(super) fn configure_ink(&mut self, cfg: &crate::desktop::ToolsConfig) {
        self.still = cfg.still;
        self.ink.configure(cfg);
    }

    fn refresh(&mut self) {
        self.status.clear();
        // Choosing a new gallery preset deliberately leaves free placement.
        for p in &mut self.parts {
            if p.placement.is_some_and(|v| !v.current(self.design)) {
                p.placement = None;
            }
        }
        self.selected = self.selected.min(self.parts.len().saturating_sub(1));
        self.dirty = true;
        if self.parts.is_empty() {
            self.ink = Default::default();
            self.space = None;
            self.preview = None;
        }
    }

    // One in-flight preview at a time. Slider drags replace the queued state.
    // The last good frame stays visible and stale results never become exports.
    fn pump_preview(&mut self, ui: &Ui<'_>) {
        if let Some(rx) = &self.rendering {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("操作失败")),
                Err(mpsc::TryRecvError::Empty) => return,
            };
            self.rendering = None;
            if !self.dirty {
                match result {
                    Ok(image) => {
                        let frame = bitmap(image);
                        if !self.document
                            && let Ok(plan) = self.design.plan(&self.parts)
                        {
                            let next = artboard::Space::new(&self.parts, &plan, self.design);
                            if let Some(prev) = &self.space {
                                let (scale, shift) = prev.mapping(&next, self.selected);
                                self.ink.reframe(scale, shift);
                            }
                            self.space = Some(next);
                            self.ink.set_source(frame.clone(), plan.size);
                        }
                        self.preview = Some(frame);
                    }
                    Err(err) => {
                        self.preview = None;
                        self.status = tr(&err.to_string()).to_owned();
                    }
                }
            }
        }
        if !std::mem::take(&mut self.dirty) || self.parts.is_empty() {
            return;
        }
        let (send, recv) = mpsc::channel();
        let wake = ui.waker();
        let parts = self.parts.clone();
        let design = self.design;
        let settings = self.settings;
        let selected = self.document.then_some(self.selected);
        let preview = !self.ink.full_preview();
        let spawn = thread::Builder::new()
            .name("Xoop preview".into())
            .spawn(move || {
                let frame = match selected {
                    Some(i) => Ok(settings.preview(&parts[i])),
                    None => compose(&parts, design, preview),
                };
                if send.send(frame).is_ok() {
                    wake.wake();
                }
            });
        if spawn.is_ok() {
            self.rendering = Some(recv);
        } else {
            self.preview = None;
            self.status = tr("操作失败").into();
        }
    }

    fn task(&mut self, ui: &Ui<'_>, work: impl FnOnce() -> Result<Outcome> + Send + 'static) {
        if self.pending.is_some() {
            return;
        }
        self.status.clear();
        let (send, recv) = mpsc::channel();
        let wake = ui.waker();
        let started = thread::Builder::new()
            .name("Xoop collage".into())
            .spawn(move || {
                let _ = send.send(work());
                wake.wake();
            });
        if started.is_ok() {
            self.pending = Some(recv);
        } else {
            self.status = tr("操作失败").into();
        }
    }

    fn add(&mut self, ui: &Ui<'_>, paths: Vec<PathBuf>, destination: Option<Destination>) {
        if paths.is_empty() || self.saving.is_some() || self.pending.is_some() {
            return;
        }
        let document = paths.iter().any(|p| is_pdf(p));
        let destination = destination.filter(|_| !self.document && !document && paths.len() == 1);
        let budget = Budget {
            count: if destination.is_some() {
                self.parts.len().saturating_sub(1).min(MAX_PAGES - 1)
            } else {
                self.parts.len()
            },
            pixels: partition::source_pixels(&self.parts, destination),
        };
        self.task(ui, move || {
            Ok(Outcome::Loaded(load(paths, budget)?, document, destination))
        });
    }

    fn poll(&mut self, ui: &mut Ui<'_>) -> Option<Request> {
        if let Some(result) = ui.file_dialog_outcome(PICK) {
            let destination = self.view.divider.pick.take();
            match result {
                FileDialogOutcome::Chosen(paths) => self.add(ui, paths.to_vec(), destination),
                FileDialogOutcome::Unavailable => self.status = tr("操作失败").into(),
                _ => (),
            }
        }
        if let Some(target) = self.saving
            && let Some(result) = ui.file_dialog_outcome(target.dialog().0)
        {
            self.saving = None;
            match result {
                FileDialogOutcome::Chosen(paths) if !paths.is_empty() => {
                    let path = paths[0].clone();
                    let parts = self.parts.clone();
                    let design = self.design;
                    let marked = matches!(target, SaveAs::Image(_))
                        .then(|| self.ink.export())
                        .flatten();
                    self.task(ui, move || {
                        match target {
                            SaveAs::Document(settings) => settings.save(&parts, &path),
                            SaveAs::Image(format) => {
                                let image = match marked {
                                    Some(image) => image,
                                    None => compose(&parts, design, false)?,
                                };
                                format.save_as(&path, &image)
                            }
                        }
                        .map(Outcome::Saved)
                        .context("导出失败")
                    });
                }
                FileDialogOutcome::Unavailable => self.status = tr("导出失败").into(),
                _ => (),
            }
        }
        if !ui.input().dropped.is_empty() {
            let destination = self.view.divider.drop_target(
                &self.parts,
                self.design,
                ui.pointer(),
                ui.input().shift,
            );
            self.add(ui, ui.input().dropped.clone(), destination);
        }
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("操作失败")),
            Err(mpsc::TryRecvError::Empty) => {
                ui.request_repaint_after(std::time::Duration::from_millis(100));
                return None;
            }
        };
        self.pending = None;
        match result {
            Ok(Outcome::PasteMarks) => {
                if !self.document {
                    self.ink.paste_marks();
                }
                ui.request_repaint();
            }
            Ok(Outcome::PasteMany(parts, point)) => {
                if self.view.divider.insert_pasted(
                    &mut self.parts,
                    &mut self.selected,
                    self.design,
                    parts,
                    point,
                ) {
                    self.refresh();
                } else {
                    self.status = tr(PIXELS).into();
                }
            }
            Ok(Outcome::Loaded(mut parts, doc, destination)) => {
                self.document |= doc;
                self.view.divider.forget_history();
                if let Some(d) = destination
                    && let Ok(plan) = self.design.plan(&self.parts)
                    && let Some(&(_, _, w, h)) = plan.tiles.get(d.tile)
                    && let Some(part) = self.parts.get_mut(d.tile)
                    && let Some(image) = parts.pop()
                {
                    if part.group.replace(
                        d.cell,
                        image.image,
                        d.stretch,
                        (w as f32, h as f32),
                        self.design.gap as f32,
                    ) {
                        self.selected = d.tile;
                    }
                } else {
                    self.selected = self.parts.len();
                    self.parts.extend(parts);
                }
                self.refresh();
            }
            Ok(Outcome::Saved(path)) => {
                self.status = format!(
                    "{} · {}",
                    tr("已导出"),
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            Err(e) => self.status = tr(&e.to_string()).to_owned(),
        }
        None
    }
}
