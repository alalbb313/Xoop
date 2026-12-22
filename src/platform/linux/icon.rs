use super::*;
use raw_window_handle::HasWindowHandle;
use x11rb::{
    connection::RequestConnection, protocol::xproto::PropMode, wrapper::ConnectionExt as _,
};

const ICON_SIZES: [u32; 16] = [
    16, 20, 22, 24, 28, 32, 36, 40, 48, 56, 64, 72, 80, 96, 128, 256,
];

fn net_wm_icon(index: usize) -> Result<Vec<u32>> {
    let artwork = crate::icons::icon(index);
    let mut data = Vec::with_capacity(
        ICON_SIZES
            .iter()
            .map(|size| (2 + size * size) as usize)
            .sum(),
    );
    // EWMH stores consecutive width, height, ARGB CARDINALs for each size.
    for size in ICON_SIZES {
        let image = artwork.taskbar_rgba(size)?;
        data.extend([image.width(), image.height()]);
        data.extend(image.pixels().map(|pixel| {
            let [r, g, b, a] = pixel.0;
            u32::from_be_bytes([a, r, g, b])
        }));
    }
    Ok(data)
}

pub fn set_app_icon(window: &impl HasWindowHandle, index: usize) -> Result<()> {
    let win = xid(HasWindowHandle::window_handle(window)?.as_raw())?;
    let data = net_wm_icon(index)?;
    display(|x| {
        // The combined icon set exceeds the legacy 16-bit X request limit.
        // Send it in one request on BIG-REQUESTS servers and split otherwise.
        let limit = (x.conn.maximum_request_bytes() - 28) / 4;
        for (index, part) in data.chunks(limit).enumerate() {
            let mode = if index == 0 {
                PropMode::REPLACE
            } else {
                PropMode::APPEND
            };
            x.conn
                .change_property32(mode, win, x.atoms._NET_WM_ICON, AtomEnum::CARDINAL, part)?
                .check()?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_icons_keep_dimensions_alpha_and_user_selection() {
        let classic = net_wm_icon(0).unwrap();
        let white = net_wm_icon(5).unwrap();
        for icon in [&classic, &white] {
            let mut rest = icon.as_slice();
            for size in ICON_SIZES {
                assert_eq!(rest[..2], [size, size]);
                let (pixels, next) = rest[2..].split_at((size * size) as usize);
                assert!(pixels.iter().any(|pixel| pixel >> 24 == 0));
                assert!(pixels.iter().any(|pixel| pixel >> 24 == 255));
                rest = next;
            }
            assert!(rest.is_empty());
        }
        assert!(classic != white);
    }
}
