//! An OOXML presentation with a shared blank layout and one embedded JPEG
//! per slide. Images have no file-system links, and all part names are fixed.
use super::{Part, document::Settings};
use anyhow::Result;
use std::io::{Seek, Write};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const NS: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;

fn entry() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
}
fn xml<W: Write + Seek>(zip: &mut ZipWriter<W>, name: &str, text: &str) -> Result<()> {
    zip.start_file(name, entry())?;
    write!(
        zip,
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{text}"#
    )?;
    Ok(())
}
fn rels(items: &[(&str, &str)]) -> String {
    let mut list = String::from(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (i, (kind, target)) in items.iter().enumerate() {
        list.push_str(&format!(r#"<Relationship Id="rId{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/>"#,i+1));
    }
    list.push_str("</Relationships>");
    list
}
fn types(count: usize) -> String {
    let mut types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="jpeg" ContentType="image/jpeg"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#,
    );
    let mut add = |path: &str, kind: &str| {
        types.push_str(&format!(r#"<Override PartName="/ppt/{path}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.{kind}+xml"/>"#))
    };
    add("presentation", "presentation.main");
    add("slideMasters/slideMaster1", "slideMaster");
    add("slideLayouts/slideLayout1", "slideLayout");
    for i in 1..=count {
        add(&format!("slides/slide{i}"), "slide");
    }
    types.push_str("</Types>");
    types
}

fn theme() -> String {
    let mut colors = String::new();
    for (name, value) in [
        ("dk1", "000000"),
        ("lt1", "FFFFFF"),
        ("dk2", "243049"),
        ("lt2", "E7EAF1"),
        ("accent1", "3268DD"),
        ("accent2", "139F84"),
        ("accent3", "7A53BD"),
        ("accent4", "D47B32"),
        ("accent5", "339ACC"),
        ("accent6", "E34163"),
        ("hlink", "0000FF"),
        ("folHlink", "800080"),
    ] {
        colors.push_str(&format!(
            r#"<a:{name}><a:srgbClr val="{value}"/></a:{name}>"#
        ));
    }
    let solid = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let fills = solid.repeat(3);
    let lines = format!(r#"<a:ln w="9525">{solid}<a:prstDash val="solid"/></a:ln>"#).repeat(3);
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let fonts = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    format!(
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Xoop"><a:themeElements><a:clrScheme name="Xoop">{colors}</a:clrScheme><a:fontScheme name="Xoop"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme><a:fmtScheme name="Xoop"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#
    )
}

fn slide_size((w, h): (u32, u32)) -> (u32, u32) {
    // PowerPoint accepts 1–56 inches per side. Preserve the first page's
    // aspect ratio wherever possible, letterboxing extreme panoramas.
    let scale = (9525_f64)
        .max(914400. / w.min(h) as f64)
        .min(51206400. / w.max(h) as f64);
    let emu = |v: u32| (v as f64 * scale).round().clamp(914400., 51206400.) as u32;
    (emu(w), emu(h))
}
fn slide((w, h): (u32, u32), (iw, ih): (u32, u32), dark: bool) -> String {
    let fit = (w as f64 / iw as f64).min(h as f64 / ih as f64);
    let (dw, dh) = (
        (iw as f64 * fit).round() as u32,
        (ih as f64 * fit).round() as u32,
    );
    let (x, y) = ((w - dw) / 2, (h - dh) / 2);
    let bg = if dark { "000000" } else { "FFFFFF" };
    format!(
        r#"<p:sld {NS}><p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="{bg}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree>{GROUP}<p:pic><p:nvPicPr><p:cNvPr id="2" name="Page"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{dw}" cy="{dh}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#
    )
}

pub(super) fn write<W: Write + Seek>(out: &mut W, parts: &[Part], options: Settings) -> Result<()> {
    let mut zip = ZipWriter::new(out);
    xml(&mut zip, "[Content_Types].xml", &types(parts.len()))?;
    xml(
        &mut zip,
        "_rels/.rels",
        &rels(&[("officeDocument", "ppt/presentation.xml")]),
    )?;
    xml(&mut zip, "ppt/theme/theme1.xml", &theme())?;
    xml(
        &mut zip,
        "ppt/slideMasters/slideMaster1.xml",
        &format!(
            r#"<p:sldMaster {NS}><p:cSld><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle/><p:bodyStyle/><p:otherStyle/></p:txStyles></p:sldMaster>"#
        ),
    )?;
    xml(
        &mut zip,
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        &rels(&[
            ("slideLayout", "../slideLayouts/slideLayout1.xml"),
            ("theme", "../theme/theme1.xml"),
        ]),
    )?;
    xml(
        &mut zip,
        "ppt/slideLayouts/slideLayout1.xml",
        &format!(
            r#"<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="Blank"><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
        ),
    )?;
    xml(
        &mut zip,
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        &rels(&[("slideMaster", "../slideMasters/slideMaster1.xml")]),
    )?;
    let size @ (w, h) = slide_size(options.dimensions(&parts[0]));
    let mut ids = String::new();
    let mut targets = vec![("slideMaster", "slideMasters/slideMaster1.xml".to_owned())];
    for (index, part) in parts.iter().enumerate() {
        let n = index + 1;
        ids.push_str(&format!(
            r#"<p:sldId id="{}" r:id="rId{}"/>"#,
            255 + n,
            n + 1
        ));
        targets.push(("slide", format!("slides/slide{n}.xml")));
        xml(
            &mut zip,
            &format!("ppt/slides/slide{n}.xml"),
            &slide(size, options.dimensions(part), options.dark),
        )?;
        xml(
            &mut zip,
            &format!("ppt/slides/_rels/slide{n}.xml.rels"),
            &rels(&[
                ("slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("image", &format!("../media/image{n}.jpeg")),
            ]),
        )?;
        zip.start_file(format!("ppt/media/image{n}.jpeg"), entry())?;
        options.jpeg(part, &mut zip)?;
    }
    let links: Vec<_> = targets
        .iter()
        .map(|(kind, path)| (*kind, path.as_str()))
        .collect();
    xml(&mut zip, "ppt/_rels/presentation.xml.rels", &rels(&links))?;
    xml(
        &mut zip,
        "ppt/presentation.xml",
        &format!(
            r#"<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{w}" cy="{h}" type="custom"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#
        ),
    )?;
    zip.finish()?;
    Ok(())
}
