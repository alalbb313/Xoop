use super::*;

/// The presented rectangles as `(x, y, width, height)`; `None` for the whole buffer.
fn presented(painted: Option<&[IRect]>) -> Option<Vec<(u32, u32, u32, u32)>> {
    let painted = painted.map(|rects| {
        let mut region = Region::EMPTY;
        rects.iter().for_each(|&rect| region.add(rect));
        region
    });
    let mut out = [UNSET; region::MAX];
    let rects = damage(painted, (800, 600), &mut out)?;
    Some(rects.iter().map(|r| (r.x, r.y, r.width.get(), r.height.get())).collect())
}

#[test]
fn only_the_painted_area_is_presented() {
    let caret = IRect::new(10, 20, 2, 16);
    assert_eq!(presented(Some(&[caret])), Some(vec![(10, 20, 2, 16)]));
}

#[test]
fn distant_changes_are_presented_apart() {
    let (caret, spinner) = (IRect::new(10, 20, 2, 16), IRect::new(700, 500, 24, 24));
    let rects = presented(Some(&[caret, spinner])).unwrap();
    assert_eq!(rects.len(), 2);
    assert!(rects.contains(&(10, 20, 2, 16)) && rects.contains(&(700, 500, 24, 24)));
}

#[test]
fn the_presented_area_stays_inside_the_buffer() {
    let painted = IRect::new(790, -5, 30, 15);
    assert_eq!(presented(Some(&[painted])), Some(vec![(790, 0, 10, 10)]));
}

#[test]
fn a_whole_or_empty_paint_presents_everything() {
    // A whole repaint, a frame the system asked for, and an area outside the buffer.
    for painted in [None, Some(&[][..]), Some(&[IRect::new(900, 0, 10, 10)][..])] {
        assert_eq!(presented(painted), None);
    }
}

#[cfg(windows)]
#[test]
fn hidden_windows_release_frames_once_and_quick_reopens_cancel() {
    use winit::event_loop::EventLoop;
    use winit::platform::windows::EventLoopBuilderExtWindows;

    let events = EventLoop::builder().with_any_thread(true).build().unwrap();
    let attrs = Window::default_attributes()
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false);
    // This test uses one hidden HWND without running the event loop.
    #[allow(deprecated)]
    let window = Arc::new(events.create_window(attrs).unwrap());
    let mut presenter = Presenter::new(&window).unwrap();
    assert!(presenter.surface.is_none());
    assert!(presenter.purgeable_at().is_none());
    let draw = |canvas: Canvas<'_>, age: Option<u32>| {
        assert_eq!(age, None);
        canvas.px.fill(0xff00_ff00);
        None
    };

    // A layered window has no opaque present timestamp.
    assert!(presenter.set_transparent(true));
    presenter.frame(draw);
    assert!(presenter.retains(true));
    assert!(presenter.purgeable_at().is_none());
    presenter.set_occluded(true);
    let deadline = presenter.purgeable_at().unwrap();
    presenter.set_occluded(true);
    assert_eq!(presenter.purgeable_at(), Some(deadline));
    presenter.set_occluded(false);
    assert!(presenter.purgeable_at().is_none());
    assert!(presenter.retains(true));
    presenter.set_occluded(true);
    presenter.release_hidden_at = Some(Instant::now());
    presenter.make_idle_purgeable();
    assert!(presenter.purgeable_at().is_none());
    assert!(!presenter.retains(true));
    presenter.set_occluded(false);
    presenter.frame(draw);
    assert!(presenter.retains(true));

    // Force the software fallback. Its DIB should exist only while needed.
    assert!(!presenter.set_transparent(false));
    presenter.dxgi_failed = true;
    assert!(presenter.surface.is_none());
    presenter.frame(draw);
    assert!(presenter.surface.is_some());
    presenter.set_occluded(true);
    presenter.release_hidden_at = Some(Instant::now());
    presenter.make_idle_purgeable();
    assert!(presenter.surface.is_none());
    assert!(presenter.purgeable_at().is_none());
    presenter.set_occluded(false);
    presenter.frame(draw);
    assert!(presenter.surface.is_some());
}
