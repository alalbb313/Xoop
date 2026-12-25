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

pub(super) fn element_frames(hit: WindowHit, (x, y): (i32, i32)) -> Vec<WindowFrame> {
    let Ok((conn, index)) = x11rb::connect(None) else {
        return Vec::new();
    };
    let root = conn.setup().roots[index].root;
    let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
        return vec![];
    };
    let mut win = hit.hwnd as u32;
    let mut frames = vec![];
    for _ in 0..24 {
        let Ok(request) = conn.translate_coordinates(root, win, x, y) else {
            break;
        };
        let Ok(next) = request.reply() else { break };
        if next.child == 0 || next.child == win {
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
        let (l, t) = (i32::from(origin.dst_x), i32::from(origin.dst_y));
        frames.push((l, t, l + i32::from(size.width), t + i32::from(size.height)));
    }
    frames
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
