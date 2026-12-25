use super::*;
fn source() -> Part {
    Part::new(
        "source".into(),
        RgbaImage::from_fn(160, 120, |x, y| Rgba([x as u8, y as u8, 211, 137])),
    )
}

#[test]
fn cuts_cross_both_edges_and_handles_stay_on_their_original_sides() {
    let size = (160., 120.);
    for line in [
        Line((0., 60.), (200., 60.)),
        Line((-20., 60.), (159., 60.)),
        Line((-20., 0.), (180., 0.)),
        Line((30., 60.), (110., 110.)),
    ] {
        assert_eq!(line.crossing(size), None);
    }
    let line = Line((-20., 20.), (180., 100.)).crossing(size).unwrap();
    assert_eq!(line.0.0, 0.);
    assert_eq!(line.1.0, 1.);
    let adjusted = line.slide(Some(0), (0., 28.), (34., -52.), size);
    assert_eq!(adjusted.0, (0., 0.));
    assert_eq!(adjusted.1, line.1);
    let shifted = line.slide(None, (2., 5.), (50., 80.), size);
    assert_eq!(shifted.0.0, 0.);
    assert_eq!(shifted.1, (1., 1.));
    let diagonal = Line((0., 0.), (100., 85.)).snap();
    assert!((diagonal.1.0 - diagonal.1.1).abs() < 0.001);
}
#[test]
fn sloped_splits_partition_the_original_image_without_alpha_seams() -> Result<()> {
    let mut p = source();
    let design = Design {
        opacity: 0,
        ..Default::default()
    };
    let original = compose(std::slice::from_ref(&p), design, false)?;
    let size = (160., 120.);
    assert!(p.group.recut(
        vec![Line((0., 0.2), (1., 0.8)), Line((0.3, 0.), (0.7, 1.))],
        size,
        0.
    ));
    assert_eq!(p.group.cells(size, 0.).len(), 4);
    for preview in [true, false] {
        assert_eq!(
            compose(std::slice::from_ref(&p), design, preview)?,
            original
        );
    }
    let changed = compose(
        &[p],
        Design {
            gap: 10,
            radius: 12,
            ..design
        },
        false,
    )?;
    assert_eq!(changed[(79, 60)][3], 0);
    assert_eq!(changed[(0, 0)][3], 0);
    assert_eq!(changed[(15, 15)], original[(15, 15)]);
    Ok(())
}
#[test]
fn layout_seams_change_only_the_adjacent_cells_of_the_correct_band() {
    let mut grid = Grid::new(Kind::TopBottom, [2, 3]);
    let size = (310., 210.);
    let (cells, seams) = grid.layout(size, 10.);
    assert_eq!(cells.len(), 5);
    assert_eq!(cells[0], Rect::new(0., 0., 150., 100.));
    assert_eq!(seams.len(), 4);
    grid.change(seams[1], (50., 0.));
    let (after, _) = grid.layout(size, 10.);
    assert_eq!(after[0].w, 200.);
    assert_eq!(after[1].w, 100.);
    assert_eq!(after[2..], cells[2..]);
    grid.change(seams[0], (0., 500.));
    assert_eq!(grid.layout(size, 10.).0[0].h, 180.);
    let lr = Grid::new(Kind::LeftRight, [2, 1]);
    let (cells, seams) = lr.layout(size, 10.);
    assert_eq!(cells[2], Rect::new(160., 0., 150., 210.));
    assert!(!seams[1].vertical);
    assert_eq!(seams[1].line.1.0, 150.);
}
#[test]
fn local_photo_survives_drag_and_the_gap_uses_the_background() -> Result<()> {
    let mut p = source();
    let size = (160., 120.);
    let design = Design {
        gap: 4,
        opacity: 0,
        ..Default::default()
    };
    assert!(p.group.layout(Grid::new(Kind::Free, [1, 2]), size, 4.));
    assert!(!p.group.recut(vec![Line((0., 0.), (1., 1.))], size, 4.));
    let red = Rgba([255, 0, 0, 255]);
    assert!(p.group.replace(
        0,
        Arc::new(RgbaImage::from_pixel(100, 100, red)),
        false,
        size,
        4.
    ));
    let grid = p.group.grid.as_mut().unwrap();
    let seam = grid.layout(size, 4.).1[0];
    grid.change(seam, (-10., 0.));
    let img = compose(&[p], design, false)?;
    assert_eq!(img[(30, 40)], red);
    assert_eq!(img[(70, 40)][3], 0);
    assert_eq!(img[(109, 40)], Rgba([109, 40, 211, 137]));
    Ok(())
}

#[test]
fn free_placement_normalizes_negative_coordinates_and_composites_overlap() -> Result<()> {
    let d = Design {
        opacity: 0,
        border: 2,
        ..Default::default()
    };
    let red = Rgba([255, 0, 0, 255]);
    let blue = Rgba([0, 0, 255, 128]);
    let mut bottom = Part::new("base".into(), RgbaImage::from_pixel(100, 50, red));
    let mut top = Part::new("above".into(), RgbaImage::from_pixel(100, 50, blue));
    bottom.placement = Some(Placement::new(Rect::new(-40., 20., 100., 50.), &bottom, d));
    top.placement = Some(Placement::new(Rect::new(0., -5., 100., 50.), &top, d));
    let parts = [bottom, top];
    let plan = d.plan(&parts)?;
    assert_eq!(plan.size, (144, 79));
    assert_eq!(plan.tiles, [(2, 27, 100, 50), (42, 2, 100, 50)]);
    let result = compose(&parts, d, false)?;
    assert_eq!(result[(2, 28)], red);
    assert_eq!(result[(44, 30)], over(blue, red));
    assert_eq!(result[(135, 15)], blue);
    assert_eq!(result[(1, 60)][3], 0);
    assert_eq!(compose(&parts, d, true)?, result);
    Ok(())
}

#[test]
fn group_transform_rotates_seams_and_replacements_with_their_source() -> Result<()> {
    let mut p = source();
    let design = Design {
        gap: 4,
        opacity: 0,
        ..Default::default()
    };
    let size = (160., 120.);
    p.group.layout(Grid::new(Kind::TopBottom, [2, 1]), size, 4.);
    let fill = RgbaImage::from_fn(20, 40, |x, y| Rgba([255, x as u8, y as u8, 255]));
    p.group.replace(0, Arc::new(fill), true, size, 4.);
    let normal = compose(std::slice::from_ref(&p), design, false)?;
    p.transform(0, size, 4.);
    assert_eq!(p.group.grid.as_ref().unwrap().kind, Kind::LeftRight);
    let rotated = compose(std::slice::from_ref(&p), design, false)?;
    assert_eq!(rotated.dimensions(), (120, 160));
    for (x, y) in [(7, 9), (139, 37), (51, 111)] {
        assert_eq!(rotated[(119 - y, x)], normal[(x, y)]);
    }
    p.transform(2, (120., 160.), 4.);
    let mirrored = compose(&[p], design, false)?;
    for (x, y) in [(7, 9), (139, 37), (51, 111)] {
        assert_eq!(mirrored[(y, x)], normal[(x, y)]);
    }
    Ok(())
}
