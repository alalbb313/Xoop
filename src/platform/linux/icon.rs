use super::*;
use gpui::{Image, ImageFormat, SvgRenderer};
use raw_window_handle::HasWindowHandle;
use std::sync::Arc;
use x11rb::{
    connection::RequestConnection, protocol::xproto::PropMode, wrapper::ConnectionExt as _,
};

fn net_wm_icon(png: &[u8]) -> Result<Vec<u32>> {
    let image = Image::from_bytes(ImageFormat::Png, png.to_vec())
        .to_image_data(SvgRenderer::new(Arc::new(())))?;
    let size = image.size(0);
    let pixels = image.as_bytes(0).context("图标中没有图像数据")?;
    let mut data = Vec::with_capacity(2 + pixels.len() / 4);
    data.extend([u32::from(size.width), u32::from(size.height)]);
    // GPUI decodes PNG into BGRA bytes. EWMH specifies ARGB CARDINALs.
    data.extend(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes),
    );
    Ok(data)
}

pub fn set_app_icon(window: &gpui::Window, png: &[u8]) -> Result<()> {
    let win = xid(HasWindowHandle::window_handle(window)?.as_raw())?;
    let data = net_wm_icon(png)?;
    display(|x| {
        // The 256px image just exceeds the legacy 16-bit X request limit.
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
        let classic = net_wm_icon(include_bytes!("../../../assets/icons/Classic.png")).unwrap();
        let white = net_wm_icon(include_bytes!("../../../assets/icons/White.png")).unwrap();
        for icon in [&classic, &white] {
            assert_eq!(icon[..2], [256, 256]);
            assert_eq!(icon.len(), 2 + 256 * 256);
            assert!(icon[2..].iter().any(|pixel| pixel >> 24 == 0));
            assert!(icon[2..].iter().any(|pixel| pixel >> 24 == 255));
        }
        assert_ne!(classic, white);
    }
}
