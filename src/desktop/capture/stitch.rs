//! Match consecutive viewports in either direction, including backtracking.
//! Preserve fixed headers and footers once, outside the scrolling content.
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hasher},
};

fn rows(image: &RgbaImage, height: usize) -> Vec<u64> {
    let width = image.width() as usize;
    let stride = width * 4;
    let offset = image.as_raw().len() - height * stride;
    // Ignore narrow edge strips (scrollbars and window shadows) when
    // locating the seam, but preserve the original pixels in the result.
    let inset = (width / 32).min(24) * 4;
    image.as_raw()[offset..]
        .chunks_exact(stride)
        .map(|row| {
            let mut hash = DefaultHasher::new();
            hash.write(&row[inset..stride - inset]);
            hash.finish()
        })
        .collect()
}

// Keep fingerprints of the last real viewport. The flattened result no
// longer contains that viewport's sticky header after a successful join.
#[derive(Clone)]
pub(crate) struct Page {
    pub image: RgbaImage,
    last: Vec<u64>,
    profile: Vec<Fingerprints>,
    viewport: u32,
    pub(crate) added_top: u32,
}

// Matching runs on the capture thread, but the UI owns the last usable
// image. Grow the allocation on the worker only when necessary. Most frames
// can replace just the tail below the seam, regardless of document length.
pub(crate) struct Patch {
    pixels: Pixels,
    last: Vec<u64>,
    profile: Vec<Fingerprints>,
    pub(crate) viewport: u32,
    pub(crate) added_top: u32,
}
enum Pixels {
    Full(RgbaImage),
    Tail { keep: usize, suffix: Vec<u8> },
    Keep,
}

impl From<Page> for Patch {
    fn from(page: Page) -> Self {
        Self {
            pixels: Pixels::Full(page.image),
            last: page.last,
            profile: page.profile,
            viewport: page.viewport,
            added_top: page.added_top,
        }
    }
}

impl Pixels {
    fn apply(self, page: &mut Page) {
        match self {
            Pixels::Full(image) => page.image = image,
            Pixels::Keep => (),
            Pixels::Tail { keep, suffix } => {
                let width = page.image.width();
                let mut bytes = std::mem::take(&mut page.image).into_raw();
                bytes.truncate(keep);
                bytes.extend_from_slice(&suffix);
                let height = bytes.len() / (width as usize * 4);
                page.image =
                    RgbaImage::from_raw(width, height as u32, bytes).expect("validated whole rows");
            }
        }
    }
}

impl Patch {
    pub(crate) fn apply(self, page: &mut Page) {
        self.pixels.apply(page);
        page.last = self.last;
        page.profile = self.profile;
        page.viewport = self.viewport;
        page.added_top = self.added_top;
    }
}

impl Page {
    pub fn new(image: RgbaImage) -> Self {
        let last = if image.width() != 0 {
            rows(&image, image.height() as usize)
        } else {
            Vec::new()
        };
        let profile = profile(&image, last.len());
        Self {
            image,
            last,
            profile,
            viewport: 0,
            added_top: 0,
        }
    }

    pub fn viewport(&self) -> u32 {
        self.viewport
    }

    // Offset moves the *frame*, not the page. Its displacement is exact
    // even on blank areas and repeated patterns. Keep the original seam
    // fingerprints intact until the frame returns to its starting position.
    pub(crate) fn offset(
        &mut self,
        from: u32,
        to: u32,
        read: impl FnOnce(u32, u32) -> Result<RgbaImage>,
    ) -> Result<()> {
        let h = self.last.len() as u32;
        let top = i64::from(self.viewport) + i64::from(to) - i64::from(from);
        let above = (-top).max(0) as u32;
        let below = (top + i64::from(h) - i64::from(self.image.height())).max(0) as u32;
        let extra = above.max(below);
        if extra > 0 {
            // Read only rows that extend beyond the accumulated document.
            // A quick swipe can move by more than a whole crop in one frame.
            let y = if above > 0 { to } else { to + h - below };
            let strip = read(y, extra)?;
            ensure!(
                strip.dimensions() == (self.image.width(), extra),
                "长截图选区不一致或过小"
            );
            join(&self.image, &strip, extra, 0, above > 0)?.apply(self);
        }
        self.viewport = top.max(0) as u32;
        self.added_top = above;
        Ok(())
    }
    // The opening frame may still be settling. Keep the original selection
    // untouched until we know it overlaps the real aperture.
    pub fn append(&self, next: &RgbaImage) -> Result<Option<Self>> {
        let Some(patch) = self.patch(next)? else {
            return Ok(None);
        };
        let mut page = self.clone();
        patch.apply(&mut page);
        Ok(Some(page))
    }

    pub(crate) fn patch(&self, next: &RgbaImage) -> Result<Option<Patch>> {
        ensure!(
            next.width() == self.image.width()
                && next.width() > 0
                && next.height() as usize == self.last.len()
                && (4..=16_384).contains(&next.height()),
            "长截图选区不一致或过小"
        );
        let last = rows(next, self.last.len());
        if self.last == last {
            return Ok(None);
        }
        let profile = profile(next, last.len());
        let matched = locate(&self.last, &last).or_else(|err| {
            self.local_match(&profile)
                .or_else(|| self.text_match(&profile))
                .ok_or(err)
        });
        // A blinking caret or hover highlight must not permanently stop the
        // driver. Only treat a *failed* match as stationary when the change
        // is localized and textured anchors stay put across the viewport.
        if matched.is_err() && stationary(&self.last, &last) {
            return Ok(None);
        }
        let (delta, middle) = matched?;
        let h = next.height();
        let top = self.viewport as i64 + delta as i64;
        let added_top = (-top).max(0) as u32;
        let added_bottom = (top + h as i64 - self.image.height() as i64).max(0) as u32;
        let pixels = match (added_top, added_bottom) {
            (0, 0) => Pixels::Keep,
            (0, n) => join(&self.image, next, n, middle, false)?,
            (n, _) => join(&self.image, next, n, middle, true)?,
        };
        Ok(Some(Patch {
            pixels,
            last,
            profile,
            viewport: top.max(0) as u32,
            added_top,
        }))
    }
}

fn stationary(prev: &[u64], curr: &[u64]) -> bool {
    let h = prev.len();
    if h < 60 {
        return false;
    }
    let mut anchors = [0; 3];
    let mut changes = 0;
    for y in 0..h {
        if prev[y] != curr[y] {
            changes += 1;
            if changes > h / 8 {
                return false;
            }
        } else if y > 0 && prev[y] != prev[y - 1] && curr[y - 1] == prev[y - 1] {
            anchors[y * 3 / h] += 1;
        }
    }
    anchors.iter().all(|&n| n >= 4)
}

fn locate(prev: &[u64], curr: &[u64]) -> Result<(i32, usize)> {
    let h = prev.len();
    let head = (0..h)
        .find(|&i| prev[i] != curr[i])
        .context("请向下滚动后再追加")?;
    let end = (0..h).rfind(|&i| prev[i] != curr[i]).unwrap() + 1;
    let min_overlap = (h / 10).clamp(3, 60);
    let fail = "未找到可靠的重叠区域，请少滚动一些";
    ensure!(end - head > min_overlap, fail);
    // Vote for a vertical displacement using non-repeated row boundaries.
    // Avoid quadratic work on flat backgrounds and repeated decorations.
    let mut positions = HashMap::<u64, Vec<usize>>::new();
    for y in head + 1..end {
        if prev[y] != prev[y - 1] {
            positions.entry(prev[y]).or_default().push(y);
        }
    }
    let limit = end - head - min_overlap;
    let mut votes = vec![0u32; 2 * limit + 1];
    for y in head..end {
        if y != head && curr[y] == curr[y - 1] {
            continue;
        }
        if let Some(matches) = positions.get(&curr[y])
            && matches.len() <= 64
        {
            for &row in matches {
                if row != y && row.abs_diff(y) <= limit {
                    votes[limit + row - y] += 1;
                }
            }
        }
    }
    let (index, &best) = votes.iter().enumerate().max_by_key(|(_, n)| *n).unwrap();
    ensure!(
        best >= 2 && votes.iter().filter(|&&n| n == best).count() == 1,
        fail
    );
    let delta = index as i32 - limit as i32;
    let shift = delta.unsigned_abs() as usize;
    let overlap = end - head - shift;
    let (upper, lower) = if delta > 0 {
        (prev, curr)
    } else {
        (curr, prev)
    };
    // A patterned, stationary sidebar can make a wrong offset line up
    // over most of a sparse page. Empty rows which never changed are
    // not evidence of movement. Score the moving rows independently.
    let mut compared = 0;
    let mut aligned = 0;
    let mut total_aligned = 0;
    for y in head..end - shift {
        let same = usize::from(upper[y + shift] == lower[y]);
        total_aligned += same;
        if prev[y] != curr[y] || prev[y + shift] != curr[y + shift] {
            compared += 1;
            aligned += same;
        }
    }
    ensure!(
        total_aligned * 4 >= overlap * 3 && compared >= 3 && aligned * 4 >= compared * 3,
        fail
    );
    // In a repeating pattern the shortest shift has the most votes
    // simply because it has the longest overlap. Require unique anchors.
    let first = if delta > 0 { head } else { head + shift };
    let distinct = (first..first + overlap)
        .filter(|&y| {
            let old = (y as i32 + delta) as usize;
            (curr[y] != prev[y] || curr[old] != prev[old])
                && positions
                    .get(&curr[y])
                    .is_some_and(|rows| rows.as_slice() == [old])
        })
        .take(2)
        .count();
    ensure!(distinct == 2, fail);
    Ok((delta, head + overlap / 2))
}

// A sticky sidebar can make every row hash different. As in the original
// LongMatch, compare changed samples and check the proposed location in
// the accumulated image. Keep the original viewport profile across a join,
// since its sticky bars may no longer be present in the flattened pixels.
const BANDS: usize = 16;
type Fingerprints = [u64; BANDS];

fn fingerprint(row: &[u8]) -> Fingerprints {
    let width = row.len() / 4;
    let inset = (width / 32).min(24);
    let useful = width - 2 * inset;
    let samples = (useful / BANDS).min(16);
    std::array::from_fn(|i| {
        let center = inset + (2 * i + 1) * useful / (2 * BANDS);
        let x = (center - samples / 2) * 4;
        let mut hash = DefaultHasher::new();
        hash.write(&row[x..x + 4 * samples]);
        hash.finish()
    })
}

fn profile(image: &RgbaImage, height: usize) -> Vec<Fingerprints> {
    if image.width() < 48 || !(24..=16_384).contains(&height) {
        return Vec::new();
    }
    let stride = image.width() as usize * 4;
    image
        .as_raw()
        .chunks_exact(stride)
        .skip(image.height() as usize - height)
        .map(fingerprint)
        .collect()
}

#[derive(Default, Clone, Copy)]
struct Vote {
    count: usize,
    bands: u16,
    first: usize,
    last: usize,
}
impl Vote {
    fn add(&mut self, band: usize, y: usize) {
        if self.count == 0 {
            self.first = y;
        }
        self.count += 1;
        self.bands |= 1 << band;
        self.first = self.first.min(y);
        self.last = self.last.max(y);
    }
    fn plausible(self, minimum: usize) -> bool {
        self.bands.count_ones() >= 4 && self.count >= 12 && self.last - self.first >= minimum / 2
    }
}

impl Page {
    // Sparse documents often move fewer than a quarter of the rows. A
    // fixed sidebar ruins full-row hashes, while individual strips of text
    // repeat within a paragraph. Match the combined text columns, excluding
    // stationary gutters and the moving thumb at either edge.
    fn text_match(&self, next: &[Fingerprints]) -> Option<(i32, usize)> {
        let prev = &self.profile;
        let h = prev.len();
        if h < 64 || next.len() != h {
            return None;
        }
        let bands: Vec<_> = (1..BANDS - 1)
            .filter(|&b| {
                let changes = (0..h).filter(|&y| prev[y][b] != next[y][b]).count();
                // Exclude strips straddling a textured sidebar. The blank rows
                // between text lines must be flat in both views.
                changes > 0
                    && changes <= h / 2
                    && (1..h)
                        .filter(|&y| prev[y][b] == prev[y - 1][b] && next[y][b] == next[y - 1][b])
                        .count()
                        >= h / 2
            })
            .collect();
        if bands.len() < 3 {
            return None;
        }
        let key = |row: &Fingerprints| {
            let mut hash = DefaultHasher::new();
            for &b in &bands {
                hash.write_u64(row[b]);
            }
            hash.finish()
        };
        let old: Vec<_> = prev.iter().map(key).collect();
        let new: Vec<_> = next.iter().map(key).collect();
        let (delta, middle) = locate(&old, &new).ok()?;
        let head = (0..h).find(|&y| old[y] != new[y])?;
        let end = (0..h).rfind(|&y| old[y] != new[y])? + 1;
        let shift = delta.unsigned_abs() as usize;
        let (start, stop) = if delta > 0 {
            (head, end - shift)
        } else {
            (head + shift, end)
        };
        let stride = self.image.width() as usize * 4;

        // A single animated widget, a blank margin or a repeated line is
        // insufficient. Require distinct transitions on separate lines, and
        // verify every changed row against the canvas before using the seam.
        let mut unique = HashMap::new();
        for y in 1..h {
            if old[y] != old[y - 1] {
                unique
                    .entry(old[y])
                    .and_modify(|v| *v = usize::MAX)
                    .or_insert(y);
            }
        }
        let mut anchors = 0;
        let mut first = h;
        let mut last = 0;
        let mut support = 0u16;
        for y in start..stop {
            let at = (y as i32 + delta) as usize;
            if old[at] != new[y] {
                return None;
            }
            if old[y] == new[y] {
                continue;
            }
            let offset = (self.viewport as usize + at) * stride;
            if key(&fingerprint(
                self.image.as_raw().get(offset..offset + stride)?,
            )) != new[y]
            {
                return None;
            }
            if unique.get(&new[y]) == Some(&at) {
                anchors += 1;
                first = first.min(y);
                last = y;
                for &b in &bands {
                    if prev[y][b] != next[y][b] {
                        support |= 1 << b;
                    }
                }
            }
        }
        (anchors >= 4 && last - first >= (h / 8).max(16) && support.count_ones() >= 3)
            .then_some((delta, middle))
    }

    fn local_match(&self, next: &[Fingerprints]) -> Option<(i32, usize)> {
        let prev = &self.profile;
        let h = prev.len();
        if h < 24 || h != next.len() {
            return None;
        }
        let minimum = (h / 6).max(16);
        let limit = h - minimum;
        let mut vote = vec![Vote::default(); limit * 2 + 1];
        let mut positions = HashMap::<u64, usize>::with_capacity(h);
        let mut changed = vec![0u16; h];
        for band in 0..BANDS {
            positions.clear();
            // Count a run only at its boundary. Repeated boundaries cannot
            // tell one copy of a table, blank line or texture from another.
            for y in 1..h {
                let key = prev[y][band];
                if key != prev[y - 1][band] {
                    positions
                        .entry(key)
                        .and_modify(|v| *v = usize::MAX)
                        .or_insert(y);
                }
            }
            for y in 0..h {
                let key = next[y][band];
                if key == prev[y][band] {
                    continue;
                }
                changed[y] |= 1 << band;
                if y == 0 || key == next[y - 1][band] {
                    continue;
                }
                if let Some(&row) = positions.get(&key)
                    && row.abs_diff(y) <= limit
                {
                    vote[limit + row - y].add(band, y);
                }
            }
        }
        let active = changed.iter().filter(|&&m| m != 0).count();
        if active < h / 4 || active < 16 {
            return None;
        }
        let mut candidates = vote
            .iter()
            .enumerate()
            .filter(|(_, v)| v.plausible(minimum))
            .collect::<Vec<_>>();
        // Reject highly repetitive frames rather than scoring unboundedly
        // many translations. This caps work even for a 16K viewport.
        if candidates.is_empty() || candidates.len() > 12 {
            return None;
        }
        candidates.sort_unstable_by_key(|(_, v)| std::cmp::Reverse(v.count));
        let stride = self.image.width() as usize * 4;
        let mut accepted = None;
        for (index, v) in candidates {
            let delta = index as i32 - limit as i32;
            let shift = delta.unsigned_abs() as usize;
            let begin = if delta < 0 { shift } else { 0 };
            let end = if delta < 0 { h } else { h - shift };
            let mut observed = 0;
            let mut aligned = 0;
            let mut reliable = 0;
            let mut support = 0u16;
            let mut seam = None;
            let center = (v.first + v.last) / 2;
            for y in begin..end {
                let previous = (y as i32 + delta) as usize;
                // Discard both copies of a stationary header/footer. When
                // scrolling up the shifted frame is the newer one.
                let mask = changed[y] & changed[previous];
                if mask == 0 {
                    continue;
                }
                let offset = (self.viewport as usize + previous) * stride;
                let canvas = fingerprint(self.image.as_raw().get(offset..offset + stride)?);
                let mut same = 0u16;
                for band in 0..BANDS {
                    if mask & (1 << band) != 0
                        && next[y][band] == prev[previous][band]
                        && next[y][band] == canvas[band]
                    {
                        same |= 1 << band;
                    }
                }
                let n = same.count_ones();
                support |= same;
                aligned += n;
                observed += mask.count_ones();
                if n >= 4 && n * 3 >= mask.count_ones() {
                    reliable += 1;
                    // Favour a well-matched row near the middle, away
                    // from moving overlays and the fixed page edges.
                    let rank = (
                        y.abs_diff(center) + ((BANDS - n as usize) * minimum / 16),
                        y,
                    );
                    seam = Some(seam.map_or(rank, |best: (usize, usize)| best.min(rank)));
                }
            }
            if reliable < minimum * 2 / 3
                || observed < 64
                || aligned * 100 < observed * 35
                || (support & v.bands).count_ones() < 4
            {
                continue;
            }
            // Two independently scrolling panes can yield coherent
            // offsets even when one accounts for a majority of pixels.
            // A second plausible translation invalidates the whole join.
            if accepted.is_some() || aligned * 100 < observed * 55 {
                return None;
            }
            let y = seam?.1;
            accepted = Some((delta, y - begin));
        }
        accepted
    }
}

fn join(
    top: &RgbaImage,
    next: &RgbaImage,
    extra: u32,
    middle: usize,
    prepend: bool,
) -> Result<Pixels> {
    let (width, h) = next.dimensions();
    let shift = extra as usize;
    let new_height = top
        .height()
        .checked_add(shift as u32)
        .context("长截图过大")?;
    let pixels = u64::from(width) * u64::from(new_height);
    // Keep the last editable result when the next frame would exceed the
    // editor's bounds. A rejected append must never discard earlier work.
    ensure!(
        width <= 32_768
            && new_height <= crate::desktop::board::MAX_CAPTURE_HEIGHT
            && pixels <= 64_000_000,
        "长截图过大，请先保存"
    );
    let stride = width as usize * 4;
    let size = pixels as usize * 4;
    if !prepend && top.as_raw().capacity() >= size {
        let suffix = &next.as_raw()[middle * stride..];
        return Ok(Pixels::Tail {
            keep: size - suffix.len(),
            suffix: suffix.to_vec(),
        });
    }
    let mut bytes = Vec::new();
    // Reserve room for at least one more viewport where possible. Keep the
    // same hard ceiling and retry with just this frame on a tight machine.
    let max_rows = crate::desktop::board::MAX_CAPTURE_HEIGHT as usize;
    let limit = max_rows.saturating_mul(stride).min(64_000_000 * 4);
    let reserve = (size + (size / 3).max(next.as_raw().len())).min(limit);
    if prepend || bytes.try_reserve_exact(reserve).is_err() {
        bytes.try_reserve_exact(size)?;
    }
    if prepend {
        bytes.extend_from_slice(&next.as_raw()[..(middle + shift) * stride]);
        bytes.extend_from_slice(&top.as_raw()[middle * stride..]);
    } else {
        let prior = new_height as usize - h as usize + middle;
        bytes.extend_from_slice(&top.as_raw()[..prior * stride]);
        bytes.extend_from_slice(&next.as_raw()[middle * stride..]);
    }
    RgbaImage::from_raw(width, new_height, bytes)
        .map(Pixels::Full)
        .context("无法拼接长截图")
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, imageops::crop_imm};

    #[test]
    fn offset_can_jump_beyond_a_whole_crop_and_retrace_without_reading_again() {
        let source = RgbaImage::from_fn(64, 500, |x, y| Rgba([x as u8, y as u8, 7, 255]));
        let read = |y, h| Ok(crop_imm(&source, 0, y, 64, h).to_image());
        let mut page = Page::new(read(150, 50).unwrap());
        page.offset(150, 450, read).unwrap();
        page.offset(450, 0, read).unwrap();
        assert_eq!(page.added_top, 150);
        page.offset(0, 150, |_, _| panic!("already captured"))
            .unwrap();
        assert_eq!(page.image, source);
        assert_eq!(page.viewport(), 150);
        assert!(page.patch(&read(150, 50).unwrap()).unwrap().is_none());
    }

    fn stitch(top: &RgbaImage, next: &RgbaImage) -> Result<RgbaImage> {
        let count = next.height() as usize;
        ensure!(
            count <= top.height() as usize && top.width() > 0,
            "test dimensions"
        );
        let page = Page {
            image: top.clone(),
            last: rows(top, count),
            profile: profile(top, count),
            viewport: top.height() - count as u32,
            added_top: 0,
        };
        Ok(page.append(next)?.context("no change")?.image)
    }
    fn page() -> RgbaImage {
        RgbaImage::from_fn(160, 300, |x, y| {
            Rgba([x as u8, y as u8, (y >> 8) as u8, 255])
        })
    }

    #[test]
    fn refuses_an_append_that_cannot_be_opened_in_the_editor() {
        let page = RgbaImage::from_fn(16, 36_100, |x, y| {
            Rgba([x as u8, y as u8, (y >> 8) as u8, 255])
        });
        let top = crop_imm(&page, 0, 0, 16, 35_950).to_image();
        let last = crop_imm(&page, 0, 35_900, 16, 100).to_image();
        let top = stitch(&top, &last).unwrap();
        assert_eq!(top.height(), 36_000);
        let next = crop_imm(&page, 0, 35_950, 16, 100).to_image();
        assert_eq!(
            stitch(&top, &next).unwrap_err().to_string(),
            "长截图过大，请先保存"
        );
    }

    #[test]
    fn reverse_and_retrace_only_extend_new_rows() -> Result<()> {
        let source = page();
        let tile = |y| crop_imm(&source, 0, y, 160, 140).to_image();
        let mut p = Page::new(tile(80));
        for y in [40, 0, 50, 100, 60, 130, 160, 120] {
            p = p.append(&tile(y))?.unwrap();
            assert_eq!(p.viewport(), if y == 40 { 0 } else { y });
        }
        assert_eq!(p.image, source);
        Ok(())
    }
    #[test]
    fn small_scrolls_and_backtracking_reuse_storage_and_keep_identical_rows() -> Result<()> {
        let source = page();
        let tile = |y| crop_imm(&source, 0, y, 160, 140).to_image();
        let mut p = Page::new(tile(0));
        p.patch(&tile(8))?.unwrap().apply(&mut p);
        let allocation = p.image.as_raw().as_ptr();
        for y in (16..=144).step_by(8).chain([132, 116, 144]) {
            let patch = p.patch(&tile(y))?.unwrap();
            assert!(!matches!(&patch.pixels, Pixels::Full(_)));
            patch.apply(&mut p);
            assert_eq!(p.image.as_raw().as_ptr(), allocation);
            assert_eq!(p.viewport(), y);
        }
        assert_eq!(p.image, crop_imm(&source, 0, 0, 160, 284).to_image());
        Ok(())
    }

    #[test]
    fn stitch_multiple_scrolls_without_duplicates() -> Result<()> {
        let source = page();
        let tile = |y| crop_imm(&source, 0, y, 160, 140).to_image();
        let first = stitch(&tile(0), &tile(80))?;
        let second = stitch(&first, &tile(160))?;
        assert_eq!(second, source);
        Ok(())
    }

    #[test]
    fn stitch_keeps_fixed_header_and_footer_once_and_ignores_scrollbar() -> Result<()> {
        let source = page();
        let tile = |offset| {
            RgbaImage::from_fn(160, 160, |x, y| {
                if x >= 156 {
                    return Rgba([offset as u8, 0, 0, 255]);
                }
                if !(12..150).contains(&y) {
                    return Rgba([0, 0, 0, 255]);
                }
                *source.get_pixel(x, y + offset)
            })
        };
        let result = stitch(&tile(0), &tile(60))?;
        assert_eq!(result.dimensions(), (160, 220));
        for y in 12..210 {
            assert_eq!(result.get_pixel(20, y), source.get_pixel(20, y));
        }
        Ok(())
    }

    #[test]
    fn unchanged_frames_and_fixed_bars_do_not_accumulate() -> Result<()> {
        let frame = |scroll: u32| {
            RgbaImage::from_fn(160, 140, |x, y| {
                let v = if (16..130).contains(&y) {
                    y + scroll
                } else {
                    0
                };
                Rgba([x as u8, v as u8, (v >> 8) as u8, 255])
            })
        };
        let mut page = Page::new(frame(0));
        for n in 1..=12 {
            let view = frame(n * 55);
            page = page.append(&view)?.unwrap();
            assert!(page.append(&view)?.is_none());
        }
        assert_eq!(page.image.height(), 800);
        for y in 16..790 {
            assert_eq!(
                page.image.get_pixel(42, y).0,
                [42, y as u8, (y >> 8) as u8, 255]
            );
        }
        Ok(())
    }

    #[test]
    fn stitch_rejects_non_overlaps_and_no_scroll() {
        let page = page();
        let a = crop_imm(&page, 0, 0, 160, 100).to_image();
        let b = crop_imm(&page, 0, 140, 160, 100).to_image();
        assert!(stitch(&a, &a).is_err());
        assert!(stitch(&a, &b).is_err());
        assert!(stitch(&b, &a).is_err());
        assert!(stitch(&a, &RgbaImage::new(0, 0)).is_err());
    }

    fn mixed(offset: u32, tick: u8) -> RgbaImage {
        RgbaImage::from_fn(160, 160, |x, y| {
            if x < 36 {
                return Rgba([3, y as u8, x as u8, 255]);
            }
            if (126..146).contains(&x) {
                return Rgba([tick, 73, y as u8, 255]);
            }
            if !(12..150).contains(&y) {
                return Rgba([7, 47, 22, 255]);
            }
            let row = offset + y;
            Rgba([x as u8, row as u8, (row >> 8) as u8, 255])
        })
    }

    #[test]
    fn changing_strip_and_fixed_sidebar_allow_bidirectional_stitching() -> Result<()> {
        let mut p = Page::new(mixed(60, 0));
        for (i, offset) in [0, 50, 100, 160, 70, 10].into_iter().enumerate() {
            let next = mixed(offset, i as u8 + 1);
            assert!(locate(&p.last, &rows(&next, 160)).is_err());
            p = p.append(&next)?.unwrap();
            assert_eq!(p.viewport(), offset);
        }
        assert_eq!(p.image.height(), 320);
        for y in 12..310 {
            assert_eq!(
                p.image.get_pixel(80, y).0,
                [80, y as u8, (y >> 8) as u8, 255]
            );
        }
        Ok(())
    }

    #[test]
    fn local_hover_can_settle_and_resume_without_growing_the_page() {
        let start = mixed(0, 0);
        let mut hover = start.clone();
        for y in 60..72 {
            for x in 60..102 {
                hover.put_pixel(x, y, Rgba([50, 150, 230, 255]));
            }
        }
        let p = Page::new(start.clone());
        assert!(p.patch(&hover).unwrap().is_none());
        assert_eq!(p.image, start);
        assert_eq!(p.patch(&mixed(43, 0)).unwrap().unwrap().viewport, 43);
        assert!(!stationary(&[0; 100], &[1; 100]));
        let mut sparse = [0; 100];
        sparse[10] = 15;
        assert!(!stationary(&[0; 100], &sparse));
    }

    #[test]
    fn rejects_animation_without_overlap_or_scroll() {
        let p = Page::new(mixed(0, 0));
        assert!(p.append(&mixed(300, 1)).is_err());
        assert!(p.append(&mixed(0, 1)).is_err());
    }

    #[test]
    fn rejects_a_local_shift_that_contradicts_the_accumulated_image() {
        let mut p = Page::new(mixed(0, 0));
        let next = mixed(55, 1);
        assert!(p.append(&next).is_ok());
        // Simulate a region replaced by unrelated pixels at a previous join.
        p.image = mixed(500, 7);
        assert!(p.append(&next).is_err());
    }

    #[test]
    fn rejects_independently_scrolling_panes_and_periodic_rows() {
        let panes = |a: u32, b: u32| {
            RgbaImage::from_fn(160, 160, |x, y| {
                let row = y + if x < 98 { a } else { b };
                Rgba([x as u8, row as u8, (row >> 8) as u8, 255])
            })
        };
        assert!(Page::new(panes(0, 0)).append(&panes(27, 57)).is_err());
        let stripes = |n: u32| {
            RgbaImage::from_fn(160, 160, |x, y| {
                Rgba([x as u8, ((y + n) % 12) as u8, 0, 255])
            })
        };
        assert!(Page::new(stripes(0)).append(&stripes(5)).is_err());
    }

    // A browser with a stationary navigation rail, sticky header/footer,
    // a scrollbar wider than the ignored inset and widely spaced text.
    fn document(offset: u32, repeat: bool) -> RgbaImage {
        RgbaImage::from_fn(320, 420, |x, y| {
            if x < 54 {
                return Rgba([36, y as u8, x as u8, 255]);
            }
            if x >= 304 {
                let top = offset % 280;
                let grey = if (top..top + 65).contains(&y) {
                    124
                } else {
                    233
                };
                return Rgba([grey, grey, grey, 255]);
            }
            if !(32..400).contains(&y) {
                return Rgba([12, 90, 201, 255]);
            }
            let row = y + offset;
            let col = x / 12;
            let line = if repeat { 0 } else { row / 88 };
            let glyph = (line * 29 + col * 13 + (row % 88) * 7) % 31;
            let ink = (72..285).contains(&x) && row % 88 < 9 && x % 12 < 1 + glyph % 10;
            if ink {
                Rgba([26, 44, 61, 255])
            } else {
                Rgba([248, 248, 248, 255])
            }
        })
    }

    #[test]
    fn sparse_page_preserves_text_across_scroll_and_retrace() -> Result<()> {
        // At 97 -> 145 the fixed rail repeats after 256 rows. A vote
        // dominated by unchanged blank rows used to jump to offset 353.
        let mut page = Page::new(document(0, false));
        for offset in [45, 97, 145, 205, 158, 99, 36, 0, 66, 120, 190, 228] {
            let view = document(offset, false);
            assert!(locate(&page.last, &rows(&view, 420)).is_err());
            if offset == 97 {
                assert!(page.local_match(&profile(&view, 420)).is_none());
            }
            page = page.append(&view)?.context("missing text")?;
            assert_eq!(page.viewport(), offset);
        }
        assert_eq!(page.image.height(), 648);
        let first = document(0, false);
        let final_view = document(228, false);
        for y in 0..648 {
            for x in 54..304 {
                let expected = if y < 400 {
                    first[(x, y)]
                } else {
                    final_view[(x, y - 228)]
                };
                assert_eq!(page.image[(x, y)], expected, "{x},{y}");
            }
        }
        Ok(())
    }

    #[test]
    fn sparse_page_rejects_repeated_lines_no_overlap_and_unrelated_canvas() {
        assert!(
            Page::new(document(0, true))
                .append(&document(52, true))
                .is_err()
        );
        let mut p = Page::new(document(0, false));
        assert!(p.append(&document(620, false)).is_err());
        p.image = document(850, false);
        assert!(p.append(&document(52, false)).is_err());
    }
}
