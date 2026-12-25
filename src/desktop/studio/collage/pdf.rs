//! PDF 1.4 with one JPEG XObject per page, as in PdfWriter.
//! Indirect stream lengths avoid buffering a second full-size image.
use super::{Part, document::Settings};
use anyhow::Result;
use std::io::{Seek, Write};

pub(super) fn write<W: Write + Seek>(out: &mut W, parts: &[Part], options: Settings) -> Result<()> {
    let mut offsets = vec![];
    let mut begin = |out: &mut W| -> Result<()> {
        offsets.push(out.stream_position()?);
        writeln!(out, "{} 0 obj", offsets.len())?;
        Ok(())
    };
    out.write_all(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
    begin(out)?;
    writeln!(out, "<< /Type /Catalog /Pages 2 0 R >>\nendobj")?;
    begin(out)?;
    write!(out, "<< /Type /Pages /Count {} /Kids [", parts.len())?;
    for i in 0..parts.len() {
        write!(out, "{} 0 R ", 3 + 4 * i)?;
    }
    writeln!(out, "] >>\nendobj")?;
    for (i, p) in parts.iter().enumerate() {
        let id = 3 + 4 * i;
        let (w, h) = options.dimensions(p);
        let (pw, ph) = (w as f64 * 0.75, h as f64 * 0.75);
        begin(out)?;
        writeln!(
            out,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>\nendobj",
            id + 2,
            id + 1
        )?;
        begin(out)?;
        let commands = format!("q\n{pw} 0 0 {ph} 0 0 cm\n/Im0 Do\nQ\n");
        writeln!(
            out,
            "<< /Length {} >>\nstream\n{commands}endstream\nendobj",
            commands.len()
        )?;
        begin(out)?;
        writeln!(
            out,
            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} 0 R >>\nstream",
            id + 3
        )?;
        let start = out.stream_position()?;
        options.jpeg(p, out)?;
        let length = out.stream_position()? - start;
        writeln!(out, "\nendstream\nendobj")?;
        begin(out)?;
        writeln!(out, "{length}\nendobj")?;
    }
    let xref = out.stream_position()?;
    let count = offsets.len() + 1;
    writeln!(out, "xref\n0 {count}\n0000000000 65535 f ")?;
    for offset in offsets {
        writeln!(out, "{offset:010} 00000 n ")?;
    }
    writeln!(
        out,
        "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
    )?;
    Ok(())
}
