use super::*;
const GREEN: Color = Color::hex(0x34c759);
const DIM: Color = Color::hex(0).alpha(0.46);
fn overlaps_capture(area: Rect, control: Rect) -> bool {
    let overlap = area.intersect(control.inset(-2., -2.));
    overlap.w > 0. && overlap.h > 0.
}
fn layer(r: Rect) -> Style {
    Style::stack().absolute().left(r.x).top(r.y).size(r.w, r.h)
}
pub(in crate::desktop::board) fn hint(ui: &mut Ui<'_>, area: Rect, text: &str) {
    let (w, h) = ui.window_size();
    let font = Font::ui(13.);
    let label = tr(text);
    overlay(ui, Rect::new(0., 0., w, h), |p| {
        let width = p.measure(font, label) + 24.;
        let x = (area.right() - width).clamp(0., (w - width).max(0.));
        let y = if area.y >= 36. {
            area.y - 34.
        } else {
            area.y + 6.
        };
        p.rounded(
            Rect::new(x, y, width, 28.),
            5.,
            Color::hex(0x171719).alpha(0.9),
        );
        p.text(font, (x + 12., y + 6.), label, WHITE);
    });
}
fn shade_outside(p: &mut Painter<'_>, area: Rect, crop: Rect, dim: Color) {
    let a = crop.intersect(area);
    if a.w <= 0. || a.h <= 0. {
        p.rect(area, dim);
    } else {
        for r in [
            Rect::new(area.x, area.y, area.w, a.y - area.y),
            Rect::new(area.x, a.bottom(), area.w, area.bottom() - a.bottom()),
            Rect::new(area.x, a.y, a.x - area.x, a.h),
            Rect::new(a.right(), a.y, area.right() - a.right(), a.h),
        ] {
            if r.w > 0. && r.h > 0. {
                p.rect(r, dim);
            }
        }
    }
}
fn trims(
    p: &mut Painter<'_>,
    area: Rect,
    crop: Rect,
    trim: [u32; 4],
    side: bool,
    dpi: f32,
    color: Color,
) {
    shade_outside(p, area, crop, Color::hex(0).alpha(0.55));
    let [l, t, r, b] = trim;
    let d = dpi.min(area.w / 4.).min(area.h / 4.);
    let (cx, cy) = (area.x + area.w * 0.5, area.y + area.h * 0.5);
    for (y, n) in [(crop.y, t), (crop.bottom(), b)] {
        if !side && (n == 0 || y < area.y || y > area.bottom()) {
            continue;
        }
        let y = if side {
            y.clamp(area.y + 2. * d, area.bottom() - 2. * d)
        } else {
            y
        };
        p.line((area.x, y), (area.right(), y), 2. * d, color);
        if side {
            p.rounded(
                Rect::new(cx - 14. * d, y - 5. * d, 28. * d, 10. * d),
                5. * d,
                color,
            );
        }
    }
    for (x, n) in [(crop.x, l), (crop.right(), r)] {
        if !side && (n == 0 || x < area.x || x > area.right()) {
            continue;
        }
        let x = if side {
            x.clamp(area.x + 2. * d, area.right() - 2. * d)
        } else {
            x
        };
        p.line((x, area.y), (x, area.bottom()), 2. * d, color);
        if side {
            p.rounded(
                Rect::new(x - 5. * d, cy - 14. * d, 10. * d, 28. * d),
                5. * d,
                color,
            );
        }
    }
}

impl Board {
    // Use the same annotation and filter pipeline with a local origin for
    // both surfaces. A clip keeps the rest of a very tall bitmap off screen.
    fn scroll_surface(&mut self, ui: &mut Ui<'_>, clip: Rect, mut view: View, radius: f32) {
        view.bounds.x -= clip.x;
        view.bounds.y -= clip.y;
        ui.container(layer(clip).rounded(radius).overflow_hidden())
            .children(|ui| {
                let r = view.bounds;
                // Both images share physical document coordinates. The
                // thumbnail replaces only the pixels behind vector marks.
                let s = self.scroll.as_ref().unwrap();
                let full = s.extent(self.full());
                ui.container(layer(r)).children(|ui| {
                    let source = s.thumbnail.as_ref().map_or(&self.source, |t| &t.image);
                    ui.image(source).size(r.w, r.h);
                });
                if self.tool == Tool::Patina {
                    self.preview_patina(ui, view);
                } else {
                    self.watermark
                        .preview(ui, full, r, self.tool == Tool::Watermark);
                }
                let filtered = self.draw_filters(ui, view);
                overlay(ui, Rect::new(0., 0., clip.w, clip.h), |p| {
                    self.draw(p, view, filtered)
                });
                self.draw_preview(ui, view);
            });
    }
    fn trim_lens(&self, ui: &mut Ui<'_>, at: Point, view: View) {
        let (w, h) = ui.window_size();
        let pos = self.full().clamp(view.pixel(at));
        let x = (pos.0 as u32).min(self.full().w - 1);
        let y = (pos.1 as u32).min(self.full().h - 1);
        let px = if at.0 + 144. < w {
            at.0 + 16.
        } else {
            (at.0 - 144.).max(0.)
        };
        let py = (at.1 - 68.).clamp(0., (h - 148.).max(0.));
        let lens = Rect::new(px, py, 126., 146.);
        overlay(ui, lens, |p| {
            p.rounded(Rect::new(0., 0., 126., 146.), 6., Color::hex(0x19191b));
            for dy in -7i32..=7 {
                for dx in -7i32..=7 {
                    let u = x.saturating_add_signed(dx).min(self.full().w - 1);
                    let v = y.saturating_add_signed(dy).min(self.full().h - 1);
                    let i = ((v * self.full().w + u) * 4) as usize;
                    let b = &self.source.rgba()[i..];
                    p.rect(
                        Rect::new(59. + dx as f32 * 8., 59. + dy as f32 * 8., 8., 8.),
                        Color::hex(u32::from_be_bytes([0, b[0], b[1], b[2]])),
                    );
                }
            }
            outline(p, Rect::new(59., 59., 8., 8.), 2., GREEN);
            p.text(Font::ui(12.), (8., 126.), &format!("X {x}   Y {y}"), WHITE);
        });
    }
    fn sync_aperture(&mut self, bar: &Toolbar, geo: Layout, view: View) -> bool {
        let s = self.scroll.as_mut().unwrap();
        // Only page scrolling should pass input to the underlying window.
        // In offset mode the overlay owns the wheel across the entire screen.
        let open = (s.live.active() && !s.held).then_some(s.area);
        let controls = [bar.bounds(), geo.side];
        #[cfg(unix)]
        {
            // The Unix canvas is already transparent inside the aperture.
            // Keep the full input layer so wheel events reach Long::run.
            let _ = view;
        }
        // On X11 we suppress overlapping controls in paint_scroll_frame
        // while sampling. Reaching the edge of a display is not a failure.
        let safe = cfg!(target_os = "linux")
            || open.is_none()
            || s.excluded
            || controls.iter().all(|r| !overlaps_capture(geo.main, *r));
        #[cfg(windows)]
        let safe = safe
            && self
                .aperture
                .show(self.mounted, s.desktop, open, view.scale, &controls);
        if safe {
            return true;
        }
        s.live.suspend();
        #[cfg(windows)]
        self.aperture
            .show(self.mounted, s.desktop, None, view.scale, &[]);
        self.copy_error = Some(tr("操作失败").into());
        false
    }
    pub(in crate::desktop::board) fn paint_scroll_frame(
        &mut self,
        ui: &mut Ui<'_>,
    ) -> Option<Output> {
        let size @ (w, h) = ui.window_size();
        let bar = Toolbar::new(self, size);
        let geo = self.scroll_layout(size, &bar);
        let view = self.scroll.as_ref()?.desktop_view(size);
        let ptr = self.pointer(ui, view);
        let s = self.scroll.as_mut()?;
        s.held = ptr.is_some_and(|p| {
            if bar.contains(p) {
                cfg!(target_os = "linux")
                    && s.live.active()
                    && !s.excluded
                    && overlaps_capture(geo.main, bar.bounds())
            } else {
                geo.hit_side(p, s.editing)
            }
        }) || s.inspect.drag.is_some();
        let geo = {
            let active = s.active();
            if self.sync_aperture(&bar, geo, view) {
                let s = self.scroll.as_mut()?;
                s.live.tick(ui, s.held);
            }
            self.adopt_page(Some(ui));
            let next = self.scroll_layout(size, &bar);
            // A growing preview may overlap the crop on a full-screen page.
            // Keep its new bounds clickable in the very frame that paints it.
            if active != self.scroll.as_ref()?.active() || geo.side != next.side {
                if !self.sync_aperture(&bar, next, view) {
                    self.adopt_page(None);
                }
                ui.request_repaint();
            }
            next
        };
        let s = self.scroll.as_ref()?;
        let crop = s.inspect.crop(s.extent(self.full()));
        let visible = !s.active() || s.held;
        let offsetting = s.offset.is_some();
        let sampling_root = cfg!(target_os = "linux") && !visible && !s.excluded && !offsetting;
        let show_side = !sampling_root || !overlaps_capture(geo.main, geo.side);
        let show_bar = !sampling_root || !overlaps_capture(geo.main, bar.bounds());
        ui.container(Style::stack().fill()).children(|ui| {
            // DWM composites the actual scrolling application through the
            // translucent mask. Only inspection paints a main document view.
            overlay(ui, Rect::new(0., 0., w, h), |p| {
                shade_outside(p, Rect::new(0., 0., w, h), geo.main, DIM);
                if offsetting && !visible {
                    // Fully transparent pixels in a layered HWND are click-through.
                    p.rect(geo.main, Color::hex(0).alpha(1. / 255.));
                }
            });
            if visible {
                self.scroll_surface(ui, geo.main, geo.page, 0.);
            }
            if show_side {
                self.scroll_surface(ui, geo.side, geo.preview, 10. * geo.dpi);
            }
            let s = self.scroll.as_ref().unwrap();
            if visible && geo.max > 0. {
                let frame = geo.focus.intersect(geo.side);
                if frame.h > 1. {
                    ui.container(
                        layer(frame).rounded(10. * geo.dpi).border(
                            1.5 * geo.dpi,
                            self.capture_border
                                .alpha(if s.editing { 0.5 } else { 0.95 }),
                        ),
                    )
                    .children(|_| {});
                }
            }
            ui.container(layer(Rect::new(0., 0., w, h))).children(|ui| {
                let c = ui.canvas(w, h).track_pointer();
                let c = if self.tool == Tool::Text || self.watermark.focused() {
                    c.ime()
                } else {
                    c
                };
                c.paint(|p| {
                    let gap = if sampling_root { -2. } else { -1. };
                    if !offsetting || visible {
                        outline(p, geo.main.inset(gap, gap), 2., self.capture_border);
                    }
                    if visible {
                        trims(
                            p,
                            geo.main,
                            geo.page.rect(crop),
                            s.inspect.trim,
                            false,
                            geo.dpi,
                            self.capture_border,
                        );
                    }
                    if s.editing {
                        trims(
                            p,
                            geo.side,
                            geo.preview.rect(crop),
                            s.inspect.trim,
                            true,
                            geo.dpi,
                            self.capture_border,
                        );
                    }
                });
            });
            if let Some(DragView::Trim(_, _, false)) = s.inspect.drag
                && let Some(at) = ptr
            {
                self.trim_lens(ui, at, geo.page);
            } else if !sampling_root || geo.main.y >= 36. {
                if let Some(message) = &self.copy_error {
                    hint(ui, geo.main, message);
                } else if !s.editing && !s.held && !s.status().is_empty() {
                    hint(ui, geo.main, s.status());
                }
            }
            let badge = format!("{} × {}", crop.w, crop.h);
            let left = geo.side.x;
            let y = if geo.side.y >= 28. {
                geo.side.y - 27.
            } else if geo.side.bottom() + 28. <= h {
                geo.side.bottom() + 3.
            } else {
                geo.side.y + 8.
            };
            let badge_area = Rect::new(left, y, geo.side.w.max(160.), 25.);
            if show_side && (!sampling_root || !overlaps_capture(geo.main, badge_area)) {
                overlay(ui, Rect::new(left, y, geo.side.w, 25.), |p| {
                    p.rounded(
                        Rect::new(0., 0., p.measure(Font::ui(12.), &badge) + 18., 24.),
                        4.,
                        Color::hex(0x161618).alpha(0.92),
                    );
                    p.text(Font::ui(12.), (9., 5.), &badge, WHITE);
                });
            }
            if show_bar {
                bar.paint(ui, self, ptr, false);
            }
        });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_screen_controls_and_edge_shadows_intersect_the_sample() {
        let area = Rect::new(0., 0., 1920., 1080.);
        assert!(overlaps_capture(area, Rect::new(600., 1020., 510., 44.)));
        assert!(overlaps_capture(area, Rect::new(1921., 110., 132., 240.)));
        assert!(!overlaps_capture(area, Rect::new(1924., 110., 132., 240.)));
    }
}
