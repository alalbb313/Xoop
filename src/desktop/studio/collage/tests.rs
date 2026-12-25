use super::*;
use std::io::{Cursor, Read};

#[test]
fn collage_image_dialog_keeps_the_format_selected_when_it_opened() {
    let mut collage = Collage::default();
    let mut options = crate::desktop::ToolsConfig::default();
    for format in crate::desktop::StillFormat::ALL {
        options.still = format;
        collage.configure_ink(&options);
        let target = SaveAs::Image(collage.still);
        collage.configure_ink(&Default::default());
        assert_eq!(
            target.dialog(),
            ("collage-image", format.label(), format.extension())
        );
    }
}

fn part(w: u32, h: u32, rgba: [u8; 4]) -> Part {
    Part::new(
        "non-embedded source name".into(),
        RgbaImage::from_pixel(w, h, Rgba(rgba)),
    )
}

#[test]
fn collage_preserves_source_order_alpha_and_gaps() {
    let parts = [
        part(4, 2, [1, 0, 0, 127]),
        part(2, 2, [2, 0, 0, 127]),
        part(2, 4, [3, 0, 0, 127]),
    ];
    let design = |layout| Design {
        layout,
        opacity: 0,
        ..Default::default()
    };
    assert!(compose(&[], Design::default(), false).is_err());
    let row = compose(&parts, design(Layout::Horizontal), false).unwrap();
    assert_eq!(row.dimensions(), (8, 4));
    assert_eq!(row[(4, 1)].0, [2, 0, 0, 127]);
    let col = compose(&parts, design(Layout::Vertical), false).unwrap();
    assert_eq!(col.dimensions(), (4, 8));
    let grid = compose(&parts, design(Layout::Grid), false).unwrap();
    assert_eq!(grid.dimensions(), (6, 6));
    assert_eq!(grid[(1, 4)].0, [3, 0, 0, 127]);
    assert_eq!(grid[(5, 5)].0, [0; 4]);
    assert_eq!(grid, compose(&parts, design(Layout::Grid), true).unwrap());
    let spaced = compose(
        &parts,
        Design {
            gap: 4,
            ..design(Layout::Grid)
        },
        false,
    )
    .unwrap();
    assert_eq!(spaced.dimensions(), (10, 10));
    assert_eq!(spaced[(5, 0)].0, [0; 4]);
}

#[test]
fn border_is_outside_the_grid_and_background_blends_under_each_cell() -> Result<()> {
    let parts = [part(4, 2, [255, 0, 0, 128]), part(2, 2, [10, 20, 30, 255])];
    let mut d = Design {
        border: 2,
        gap: 3,
        ..Default::default()
    };
    assert_eq!(d.dimensions(&parts)?, (13, 6));
    let opaque = compose(&parts, d, false)?;
    assert_eq!(opaque.dimensions(), d.dimensions(&parts)?);
    assert_eq!(opaque[(1, 2)].0, [255; 4]);
    assert_eq!(opaque[(2, 2)].0, [255, 127, 127, 255]);
    d.background = 0x0000ff;
    d.opacity = 50;
    let mixed = compose(&parts, d, false)?;
    for pos in [(0, 0), (6, 2), (8, 3), (12, 5)] {
        assert_eq!(mixed[pos].0, [0, 0, 255, 128]);
    }
    assert_eq!(mixed[(2, 2)].0, [170, 0, 85, 192]);
    assert_eq!(mixed[(9, 2)].0, [10, 20, 30, 255]);
    d.layout = Layout::Vertical;
    assert_eq!(d.dimensions(&parts)?, (8, 11));
    Ok(())
}

#[test]
fn rounded_mask_clips_each_tile_and_retains_antialiasing() -> Result<()> {
    let parts = [part(8, 8, [20, 40, 60, 255])];
    let d = Design {
        radius: 100,
        opacity: 0,
        ..Default::default()
    };
    let rounded = compose(&parts, d, false)?;
    for pos in [(0, 0), (7, 0), (7, 7), (0, 7)] {
        assert_eq!(rounded[pos].0, [0; 4]);
    }
    assert!((1..255).contains(&rounded[(0, 1)][3]));
    assert_eq!(rounded[(0, 1)], rounded[(7, 6)]);
    assert_eq!(rounded[(4, 4)].0, [20, 40, 60, 255]);
    assert_eq!(compose(&parts, d, true)?, rounded);
    Ok(())
}

#[test]
fn preview_resamples_premultiplied_color_and_rotates_without_full_size_copy() -> Result<()> {
    let mut p = Part::new(
        "gradient".into(),
        RgbaImage::from_fn(2400, 4, |x, y| {
            if x % 2 == 0 {
                Rgba([255, 0, 0, 0])
            } else {
                Rgba([0, (y * 30 + 10) as u8, 255, 255])
            }
        }),
    );
    let d = Design {
        opacity: 0,
        ..Default::default()
    };
    let render = |p: &Part| compose(std::slice::from_ref(p), d, true);
    let preview = render(&p)?;
    assert_eq!(preview.dimensions(), (1200, 2));
    assert_eq!(preview[(0, 0)].0, [0, 25, 255, 128]);
    p.turns = 2;
    assert_eq!(render(&p)?, image::imageops::rotate180(&preview));
    p.turns = 1;
    let upright = render(&p)?;
    assert_eq!(upright.dimensions(), (2, 900));
    p.turns = 3;
    assert_eq!(render(&p)?, image::imageops::rotate180(&upright));
    Ok(())
}

#[test]
fn page_rotation_and_bounded_size_are_applied_before_export() {
    let mut p = Part::new(
        String::new(),
        RgbaImage::from_fn(3, 2, |x, y| Rgba([(x + y * 3 + 1) as u8, 0, 0, 255])),
    );
    p.turns = 1;
    let rotated = Settings::default().preview(&p);
    assert_eq!(rotated.dimensions(), (2, 3));
    assert_eq!(
        rotated.pixels().map(|p| p[0]).collect::<Vec<_>>(),
        [4, 1, 5, 2, 6, 3]
    );
    assert_eq!(compose(&[p], Design::default(), false).unwrap(), rotated);
    assert!(
        Budget {
            count: 16,
            pixels: 0
        }
        .check(1, 0)
        .is_err()
    );
    assert!(
        Budget {
            count: 0,
            pixels: MAX_PIXELS
        }
        .check(1, 1)
        .is_err()
    );
    let p = part(800, 320, [40, 0, 0, 0]);
    assert_eq!(Settings::default().preview(&p)[(0, 0)].0, [255; 4]);
    let wide = Settings {
        paper: Paper::Wide,
        dark: true,
        margin: 20,
        ..Default::default()
    };
    assert_eq!(wide.dimensions(&p), (1920, 1080));
    assert_eq!(wide.preview(&p)[(0, 0)].0, [0, 0, 0, 255]);
}

fn pages() -> [Part; 2] {
    [
        part(160, 96, [240, 0, 0, 255]),
        part(96, 160, [0, 0, 240, 255]),
    ]
}

#[test]
fn pdf_xref_and_image_lengths_are_byte_offsets() -> Result<()> {
    let mut out = Cursor::new(Vec::new());
    pdf::write(&mut out, &pages(), Settings::default())?;
    let data = out.into_inner();
    let xref = data.windows(5).position(|w| w == b"xref\n").unwrap();
    let suffix = std::str::from_utf8(&data[xref..])?;
    assert!(suffix.ends_with(&format!("startxref\n{xref}\n%%EOF\n")));
    assert!(suffix.starts_with("xref\n0 11\n"));
    let offsets: Vec<_> = suffix
        .lines()
        .skip(3)
        .take(10)
        .map(|s| s[..10].parse::<usize>().unwrap())
        .collect();
    for (i, &offset) in offsets.iter().enumerate() {
        assert!(data[offset..].starts_with(format!("{} 0 obj\n", i + 1).as_bytes()));
    }
    for (i, dimensions) in [(160, 96), (96, 160)].into_iter().enumerate() {
        let start = offsets[4 + 4 * i];
        let length = offsets[5 + 4 * i];
        let raw = &data[start..length];
        let pos = raw.windows(7).position(|s| s == b"stream\n").unwrap() + 7;
        let n = std::str::from_utf8(&data[length..length + 16])?
            .lines()
            .nth(1)
            .unwrap()
            .parse::<usize>()?;
        let image = image::load_from_memory(&raw[pos..pos + n])?.into_rgb8();
        assert_eq!(image.dimensions(), dimensions);
        assert!(image[(40, 40)][2 * i] > 200);
    }
    Ok(())
}

#[test]
fn presentation_embeds_one_local_jpeg_per_slide_and_declares_its_parts() -> Result<()> {
    let mut out = Cursor::new(Vec::new());
    pptx::write(&mut out, &pages(), Settings::default())?;
    out.set_position(0);
    let mut zip = zip::ZipArchive::new(out)?;
    for item in [
        "[Content_Types].xml",
        "_rels/.rels",
        "ppt/theme/theme1.xml",
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/presentation.xml",
        "ppt/_rels/presentation.xml.rels",
    ] {
        assert!(zip.by_name(item)?.size() > 0);
    }
    for n in 1..=2 {
        let mut slide = String::new();
        zip.by_name(&format!("ppt/slides/slide{n}.xml"))?
            .read_to_string(&mut slide)?;
        assert!(slide.contains(r#"r:embed="rId2""#));
        assert!(!slide.contains("non-embedded source name"));
        let mut rels = String::new();
        zip.by_name(&format!("ppt/slides/_rels/slide{n}.xml.rels"))?
            .read_to_string(&mut rels)?;
        assert!(rels.contains(&format!("../media/image{n}.jpeg")));
        let mut bytes = Vec::new();
        zip.by_name(&format!("ppt/media/image{n}.jpeg"))?
            .read_to_end(&mut bytes)?;
        assert_eq!(
            image::load_from_memory(&bytes)?.into_rgb8().dimensions(),
            pages()[n - 1].size()
        );
    }
    Ok(())
}

#[test]
fn automatic_extension_never_overwrites_an_unconfirmed_sibling() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = dir.path().join("chosen");
    let sibling = path.with_extension("pdf");
    std::fs::write(&sibling, b"keep")?;
    assert!(Settings::default().save(&pages(), &path).is_err());
    assert_eq!(std::fs::read(sibling)?, b"keep");
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn native_pdf_round_trip_preserves_two_independent_pages() -> Result<()> {
    let dir = tempfile::tempdir_in(".")?;
    let path = Settings::default().save(&pages(), &dir.path().join("pages.pdf"))?;
    let loaded = load(vec![path], Budget::default())?;
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].size(), (160, 96));
    assert_eq!(loaded[1].size(), (96, 160));
    assert!(loaded[0].image[(48, 48)][0] > 200);
    assert!(loaded[1].image[(48, 48)][2] > 200);
    Ok(())
}
