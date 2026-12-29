//! Capture the root through a reusable X11 connection. Never reinterpret
//! X server pixels as native-endian BGRA without checking the visual.
use super::*;
use x11rb::{
    connection::Connection,
    protocol::{
        xfixes::ConnectionExt as _,
        xproto::{ConnectionExt as _, ImageFormat, ImageOrder},
    },
    rust_connection::RustConnection,
};

pub(super) fn monitors() -> Vec<[i32; 4]> {
    crate::platform::screens()
        .unwrap_or_default()
        .into_iter()
        .map(|screen| {
            let r = screen.bounds;
            [r.x as i32, r.y as i32, r.w as i32, r.h as i32]
        })
        .collect()
}

pub(in crate::desktop::capture) fn top_level_frames() -> Vec<WindowHit> {
    frames(None)
}

pub(in crate::desktop) fn live_hit(x: i32, y: i32) -> Option<WindowHit> {
    frames(Some((x, y))).into_iter().next()
}

fn frames(at: Option<(i32, i32)>) -> Vec<WindowHit> {
    crate::platform::screenshot_windows(at)
        .unwrap_or_default()
        .into_iter()
        .map(|(win, pid, r)| WindowHit {
            frame: (
                r.x as i32,
                r.y as i32,
                (r.x + r.w) as i32,
                (r.y + r.h) as i32,
            ),
            hwnd: win as usize,
            pid,
        })
        .collect()
}

pub(super) fn focused() -> Option<[i32; 4]> {
    let r = crate::platform::focused_screenshot().ok()?;
    Some([r.x as i32, r.y as i32, r.w as i32, r.h as i32])
}

// X11 clips descendants to the parent's drawable interior. Geometry excludes
// the child's painted border, but a pointer on that border still hits it.
fn child_bounds(
    clip: WindowFrame,
    client: WindowFrame,
    border: u16,
    depth: u8,
    (x, y): (i32, i32),
) -> Option<(WindowFrame, WindowFrame)> {
    // InputOnly event surfaces can cover real controls but paint no pixels.
    if depth == 0 {
        return None;
    }
    let (l, t, r, b) = client;
    let visible = |pad: i32| {
        (
            clip.0.max(l - pad),
            clip.1.max(t - pad),
            clip.2.min(r + pad),
            clip.3.min(b + pad),
        )
    };
    let frame = visible(i32::from(border));
    (frame.0 <= x && x < frame.2 && frame.1 <= y && y < frame.3).then(|| (frame, visible(0)))
}

pub(in crate::desktop::capture) fn element_frames(
    hit: WindowHit,
    (x, y): (i32, i32),
    current: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(&[WindowFrame]),
) -> (Vec<WindowFrame>, bool) {
    if !current() {
        return (vec![], false);
    }
    let Ok((conn, index)) = x11rb::connect(None) else {
        return (vec![], false);
    };
    let root = conn.setup().roots[index].root;
    let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
        return (vec![], false);
    };
    let mut win = hit.hwnd as u32;
    let mut frames = vec![];
    let at = (i32::from(x), i32::from(y));
    let mut clip = hit.frame;
    for _ in 0..24 {
        if !current() {
            break;
        }
        let Ok(request) = conn.translate_coordinates(root, win, x, y) else {
            break;
        };
        let Ok(next) = request.reply() else { break };
        if !next.same_screen || next.child == 0 || next.child == win || !current() {
            break;
        }
        win = next.child;
        let (Ok(origin), Ok(size)) = (
            conn.translate_coordinates(win, root, 0, 0),
            conn.get_geometry(win),
        ) else {
            break;
        };
        let (Ok(origin), Ok(size)) = (origin.reply(), size.reply()) else {
            break;
        };
        if !origin.same_screen || size.root != root || !current() {
            break;
        }
        let (l, t) = (i32::from(origin.dst_x), i32::from(origin.dst_y));
        let client = (l, t, l + i32::from(size.width), t + i32::from(size.height));
        let Some((frame, interior)) = child_bounds(clip, client, size.border_width, size.depth, at)
        else {
            break;
        };
        frames.push(frame);
        progress(&frames);
        clip = interior;
        if at.0 < clip.0 || at.0 >= clip.2 || at.1 < clip.1 || at.1 >= clip.3 {
            break;
        }
    }
    (frames, false)
}

#[test]
fn x11_child_bounds_respect_borders_parent_clipping_and_input_only_surfaces() {
    let parent = (-90, 8, 320, 220);
    let child = (-120, 10, 52, 52);
    assert_eq!(
        child_bounds(parent, child, 2, 24, (53, 30)),
        Some(((-90, 8, 54, 54), (-90, 10, 52, 52)))
    );
    assert_eq!(child_bounds(parent, child, 2, 24, (54, 30)), None);
    assert_eq!(child_bounds(parent, child, 2, 24, (-91, 30)), None);
    assert_eq!(child_bounds(parent, child, 0, 0, (-20, 30)), None);
}

pub(in crate::desktop) fn exclude_overlay(_id: usize) -> bool {
    // Core X11 has no per-window capture exclusion. Tell the compositor
    // path to cut a transparent aperture or use its static background.
    false
}

pub(in crate::desktop) fn cursor_image() -> Option<(i32, i32, RgbaImage)> {
    let (conn, _) = x11rb::connect(None).ok()?;
    conn.xfixes_query_version(2, 0).ok()?.reply().ok()?;
    let cursor = conn.xfixes_get_cursor_image().ok()?.reply().ok()?;
    let mut image = RgbaImage::new(cursor.width.into(), cursor.height.into());
    for (p, argb) in image.pixels_mut().zip(cursor.cursor_image) {
        let [a, r, g, b] = argb.to_be_bytes();
        let unpremultiply = |n: u8| {
            if a == 0 {
                0
            } else {
                (u32::from(n) * 255 / u32::from(a)).min(255) as u8
            }
        };
        *p = image::Rgba([unpremultiply(r), unpremultiply(g), unpremultiply(b), a]);
    }
    Some((
        i32::from(cursor.x) - i32::from(cursor.xhot),
        i32::from(cursor.y) - i32::from(cursor.yhot),
        image,
    ))
}

pub(super) struct Reader {
    conn: RustConnection,
    index: usize,
    rect: [i32; 4],
}

impl Reader {
    pub(super) fn new(rect: [i32; 4]) -> Result<Self> {
        let (conn, index) = x11rb::connect(None).context("无法连接 X11")?;
        Ok(Self { conn, index, rect })
    }

    pub(super) fn frame(&mut self) -> Result<RgbaImage> {
        let setup = self.conn.setup();
        let screen = &setup.roots[self.index];
        let [x, y, w, h] = self.rect;
        let [l, t, cw, ch] = intersect_rect(
            self.rect,
            [
                0,
                0,
                screen.width_in_pixels.into(),
                screen.height_in_pixels.into(),
            ],
        )
        .context("截图区域大小无效")?;
        let reply = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                screen.root,
                l.try_into()?,
                t.try_into()?,
                cw.try_into()?,
                ch.try_into()?,
                u32::MAX,
            )?
            .reply()?;
        let fmt = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == reply.depth)
            .context("截图格式无效")?;
        ensure!(
            matches!(fmt.bits_per_pixel, 16 | 24 | 32) && matches!(fmt.scanline_pad, 8 | 16 | 32),
            "截图格式无效"
        );
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.visual_id == screen.root_visual)
            .context("截图格式无效")?;
        let masks = [visual.red_mask, visual.green_mask, visual.blue_mask];
        ensure!(masks.iter().all(|&m| m != 0), "截图格式无效");
        let bpp = usize::from(fmt.bits_per_pixel) / 8;
        let alignment = usize::from(fmt.scanline_pad) / 8;
        let stride = (cw as usize * bpp).next_multiple_of(alignment);
        ensure!(reply.data.len() >= stride * ch as usize, "截图尺寸无效");
        let mut buf = RgbaImage::new(w as u32, h as u32);
        let little = setup.image_byte_order == ImageOrder::LSB_FIRST;
        for (row, src) in reply
            .data
            .chunks_exact(stride)
            .take(ch as usize)
            .enumerate()
        {
            let at = ((row + (t - y) as usize) * w as usize + (l - x) as usize) * 4;
            let target = &mut buf.as_mut()[at..at + cw as usize * 4];
            if bpp == 4 && little && masks == [0xff0000, 0xff00, 0xff] {
                for (p, bgra) in target.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    p.copy_from_slice(&[bgra[2], bgra[1], bgra[0], 255]);
                }
            } else {
                for (p, bytes) in target.chunks_exact_mut(4).zip(src.chunks_exact(bpp)) {
                    let value = if little {
                        bytes.iter().rev().fold(0u32, |v, &c| v << 8 | u32::from(c))
                    } else {
                        bytes.iter().fold(0u32, |v, &c| v << 8 | u32::from(c))
                    };
                    for (dst, m) in p.iter_mut().zip(masks) {
                        *dst = (u64::from(value & m) * 255 / u64::from(m)) as u8;
                    }
                    p[3] = 255;
                }
            }
        }
        Ok(buf)
    }
}
