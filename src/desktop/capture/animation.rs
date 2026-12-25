//! Streaming animation containers. Only the current compressed frame and
//! encoder state are kept in memory, even over a ten-minute capture.
use anyhow::{Result, ensure};
use image::{
    Delay, ExtendedColorType, Frame, RgbaImage,
    codecs::{
        gif::{GifEncoder, Repeat},
        webp::WebPEncoder,
    },
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

pub(in crate::desktop) enum Encoder<'a> {
    Gif(GifEncoder<&'a mut dyn Write>),
    Apng {
        writer: Box<png::Writer<&'a mut dyn Write>>,
        frames: u32,
    },
    Webp {
        writer: &'a mut dyn Write,
        scratch: Vec<u8>,
    },
}

impl<'a> Encoder<'a> {
    pub(in crate::desktop) fn new(
        writer: &'a mut dyn Write,
        path: &Path,
        (w, h): (u32, u32),
    ) -> Result<Self> {
        ensure!(w > 0 && h > 0 && w.max(h) <= 16_384, "截图区域大小无效");
        Ok(match path.extension().and_then(|ext| ext.to_str()) {
            Some("png") => {
                let mut png = png::Encoder::new(writer, w, h);
                png.set_color(png::ColorType::Rgba);
                png.set_depth(png::BitDepth::Eight);
                png.set_compression(png::Compression::Fast);
                // The exact count is unknown until stop, since idle frames
                // are coalesced. Keep fcTL enabled throughout the stream.
                png.set_animated(u32::MAX, 0)?;
                Self::Apng {
                    writer: Box::new(png.write_header()?),
                    frames: 0,
                }
            }
            Some("webp") => {
                // RIFF size is patched on stop. VP8X declares RGBA animation,
                // ANIM specifies a transparent background and infinite looping.
                writer.write_all(b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0")?;
                write_dimensions(writer, w, h)?;
                writer.write_all(b"ANIM\x06\0\0\0\0\0\0\0\0\0")?;
                Self::Webp {
                    writer,
                    scratch: Vec::new(),
                }
            }
            Some("gif") => {
                let mut gif = GifEncoder::new_with_speed(writer, 30);
                gif.set_repeat(Repeat::Infinite)?;
                Self::Gif(gif)
            }
            _ => anyhow::bail!("录屏启动失败"),
        })
    }

    pub(in crate::desktop) fn frame(&mut self, frame: RgbaImage, ms: u32) -> Result<()> {
        match self {
            Self::Gif(gif) => {
                let delay = Delay::from_numer_denom_ms(ms, 1);
                gif.encode_frame(Frame::from_parts(frame, 0, 0, delay))?;
            }
            Self::Apng { writer, frames } => {
                // APNG uses two 16-bit integers for a delay in seconds.
                let (num, den) = if let Ok(ms) = u16::try_from(ms) {
                    (ms, 1000)
                } else {
                    (u16::try_from((ms + 5) / 10)?, 100)
                };
                writer.set_frame_delay(num, den)?;
                writer.write_image_data(frame.as_raw())?;
                *frames += 1;
            }
            Self::Webp { writer, scratch } => {
                let (w, h) = frame.dimensions();
                scratch.clear();
                WebPEncoder::new_lossless(&mut *scratch).encode(
                    frame.as_raw(),
                    w,
                    h,
                    ExtendedColorType::Rgba8,
                )?;
                // image-webp emits one padded VP8L chunk for a lossless image
                // without metadata. Keep it intact inside a full-canvas ANMF.
                ensure!(scratch.get(12..16) == Some(b"VP8L"), "录屏启动失败");
                let payload = &scratch[12..];
                writer.write_all(b"ANMF")?;
                writer.write_all(&u32::try_from(16 + payload.len())?.to_le_bytes())?;
                writer.write_all(&[0; 6])?;
                write_dimensions(*writer, w, h)?;
                writer.write_all(&ms.to_le_bytes()[..3])?;
                writer.write_all(&[2])?; // overwrite, no alpha blending
                writer.write_all(payload)?;
            }
        }
        Ok(())
    }

    // The writer targets this temporary file. Flush all buffered frame data
    // before seeking back to complete the container and publishing the file.
    pub(in crate::desktop) fn finish(self, mut file: &File) -> Result<()> {
        match self {
            Self::Gif(gif) => drop(gif),
            Self::Apng { writer, frames } => {
                writer.finish()?;
                // No metadata precedes acTL after the signature and IHDR.
                // Guard the layout and let png recompute the chunk's CRC.
                let offset = 8 + 12 + 13;
                file.seek(SeekFrom::Start(offset))?;
                let mut header = [0; 8];
                file.read_exact(&mut header)?;
                ensure!(&header == b"\0\0\0\x08acTL", "录屏启动失败");
                file.seek(SeekFrom::Start(offset))?;
                png::AnimationControl {
                    num_frames: frames,
                    num_plays: 0,
                }
                .encode(&mut file)?;
            }
            Self::Webp { writer, .. } => {
                writer.flush()?;
                let size = u32::try_from(file.metadata()?.len() - 8)?;
                file.seek(SeekFrom::Start(4))?;
                file.write_all(&size.to_le_bytes())?;
            }
        }
        Ok(())
    }
}

// Both VP8X and ANMF encode dimensions minus one as 24-bit little-endian values.
fn write_dimensions(writer: &mut dyn Write, width: u32, height: u32) -> std::io::Result<()> {
    writer.write_all(&(width - 1).to_le_bytes()[..3])?;
    writer.write_all(&(height - 1).to_le_bytes()[..3])
}
