use super::*;
use taffy::geometry::Size as Measure;
use taffy::{AvailableSpace, NodeId, Overflow, TaffyTree};

struct Label {
    text: String,
    style: TextStyle,
}

impl Label {
    fn measure(
        &self,
        p: &cpui::Painter<'_>,
        known: Measure<Option<f32>>,
        space: Measure<AvailableSpace>,
    ) -> Measure<f32> {
        let font = self.style.font();
        let width = |s: &str| {
            #[cfg(target_os = "macos")]
            if let Some(width) = mac_text::measure(self.style, s) {
                return width.ceil();
            }
            p.measure(font, s).ceil()
        };
        let cap = known.width.unwrap_or(match space.width {
            AvailableSpace::Definite(v) => v,
            AvailableSpace::MinContent if self.style.truncate => 0.,
            _ => f32::INFINITY,
        });
        let mut lines = 0usize;
        let mut max = 0f32;
        for paragraph in self.text.split('\n') {
            let ideal = width(paragraph);
            max = max.max(ideal);
            lines += 1;
            if ideal <= cap || self.style.truncate || cap < font.size {
                continue;
            }
            #[cfg(target_os = "macos")]
            if let Some(parts) = mac_text::wrap(self.style, paragraph, cap) {
                lines += parts.len().saturating_sub(1);
                continue;
            }
            // Wrap on spaces when practical. CJK labels also break between
            // glyphs. CPUI shapes the actual lines with the same window font.
            let mut used = 0.;
            for word in paragraph.split_inclusive(char::is_whitespace) {
                let advance = width(word);
                if advance > cap {
                    for ch in word.chars() {
                        let w = width(ch.encode_utf8(&mut [0; 4]));
                        if used > 0. && used + w > cap {
                            used = 0.;
                            lines += 1;
                        }
                        used += w;
                    }
                } else {
                    if used > 0. && used + advance > cap {
                        used = 0.;
                        lines += 1;
                    }
                    used += advance;
                }
            }
        }
        Measure {
            width: known.width.unwrap_or(max.min(cap)),
            height: known.height.unwrap_or(lines as f32 * self.style.height()),
        }
    }
}

impl Div {
    fn register(&mut self, tree: &mut TaffyTree<Label>, parent: TextStyle) -> NodeId {
        self.text.inherit(parent);
        let style = std::mem::take(&mut self.layout);
        let id = if let Content::Text(value) = &self.content {
            tree.new_leaf_with_context(
                style,
                Label {
                    text: value.clone(),
                    style: self.text,
                },
            )
        } else if self.children.is_empty() {
            tree.new_leaf(style)
        } else {
            let children: Vec<_> = self
                .children
                .iter_mut()
                .map(|c| c.register(tree, self.text))
                .collect();
            tree.new_with_children(style, &children)
        }
        .expect("settings tree only references children of this frame");
        self.node = Some(id);
        id
    }

    pub(super) fn layout(
        &mut self,
        p: &cpui::Painter<'_>,
        viewport: Bounds,
        scrolls: &mut HashMap<ElementId, ScrollHandle>,
        scale: f32,
    ) {
        let mut tree = TaffyTree::new();
        tree.disable_rounding();
        let id = self.register(&mut tree, TextStyle::default());
        let available = Measure {
            width: AvailableSpace::Definite(viewport.size.width),
            height: AvailableSpace::Definite(viewport.size.height),
        };
        tree.compute_layout_with_measure(id, available, |input, _, label, style| {
            taffy::compute_leaf_layout(
                input,
                style,
                |_, _| 0.,
                |known, space| label.map_or(Measure::ZERO, |value| value.measure(p, known, space)),
            )
        })
        .expect("root node was just registered");
        let mut popups = Vec::new();
        self.position(
            &tree,
            viewport.origin,
            viewport,
            viewport,
            scrolls,
            &mut popups,
        );
        popups.sort_by_key(|d| d.priority);
        self.children.extend(popups);
        self.snap_bounds(scale);
    }

    // Round absolute edges only after every child has its unrounded origin.
    // Rounding relative offsets at each level accumulates errors in nested
    // controls. At half a physical pixel the old client rounded toward zero.
    fn snap_bounds(&mut self, scale: f32) {
        let snap = |p: f32| ((p * scale).abs() - 0.5).ceil().copysign(p) / scale;
        for b in [&mut self.bounds, &mut self.clip] {
            let (x, y) = (snap(b.left()), snap(b.top()));
            *b = Bounds::new(point(x, y), size(snap(b.right()) - x, snap(b.bottom()) - y));
        }
        for child in &mut self.children {
            child.snap_bounds(scale);
        }
    }

    fn bounds_at(&self, tree: &TaffyTree<Label>, parent: Point) -> Bounds {
        let l = tree.layout(self.node.unwrap()).unwrap();
        Bounds::new(
            point(parent.x + l.location.x, parent.y + l.location.y),
            size(l.size.width, l.size.height),
        )
    }

    fn position(
        &mut self,
        tree: &TaffyTree<Label>,
        parent: Point,
        mut clip: Bounds,
        window: Bounds,
        scrolls: &mut HashMap<ElementId, ScrollHandle>,
        popups: &mut Vec<Div>,
    ) {
        let id = self.node.unwrap();
        self.bounds = self.bounds_at(tree, parent);
        if self.priority > 0 {
            clip = window;
            // The color editor and language list are lifted out of their
            // scroll area. Fit before positioning their children so painting
            // and hit testing use the same coordinates, including when a
            // compact window leaves more space above the anchor than below.
            let top = window.top() + 8.;
            let bottom = (window.bottom() - self.bounds.size.height - 8.).max(top);
            let above = parent.y - self.bounds.size.height - 2.;
            self.bounds.origin.y = if self.bounds.top() > bottom && above >= top {
                above
            } else {
                self.bounds.top().clamp(top, bottom)
            };
        }
        self.clip = clip;
        if self.visual.clip {
            clip = clip.intersect(self.bounds);
        }
        let mut origin = self.bounds.origin;
        if tree.style(id).unwrap().overflow.y == Overflow::Scroll {
            let scroll = self.scroll.get_or_insert_with(|| {
                scrolls
                    .entry(self.id.clone().unwrap_or(ElementId::Index(usize::from(id))))
                    .or_default()
                    .clone()
            });
            let rows = self
                .children
                .iter()
                .map(|c| c.bounds_at(tree, origin))
                .collect();
            let l = tree.layout(id).unwrap();
            origin.y += scroll.layout(self.bounds, rows, l.size.height + l.scroll_height());
        }
        for child in &mut self.children {
            child.position(tree, origin, clip, window, scrolls, popups);
        }
        // Detached menus inherit the anchor's position, not its clipping
        // rectangle. They also need the same front-to-back order for input.
        popups.extend(self.children.extract_if(.., |child| child.priority > 0));
    }

    fn apply_hover(&mut self, hover: Hover) {
        if let Some(bg) = hover.bg {
            self.bg = Some(bg.into());
        }
        if let Some(border) = hover.border {
            self.border = Some(border);
        }
        if let Some(opacity) = hover.opacity {
            self.visual.opacity = opacity;
        }
    }

    pub(super) fn present(
        mut self,
        ui: &mut cpui::Ui<'_>,
        parent: Point,
        mut group: Option<&str>,
        dragging: bool,
    ) {
        if self.hot.get() {
            if let Some(cursor) = self.cursor {
                ui.set_cursor(cursor);
            }
            if let Some(name) = self.group {
                group = Some(name);
            }
            if let Some(h) = self.hover {
                self.apply_hover(h);
            }
            if dragging && let Some(color) = self.events.drag_bg {
                self.bg = Some(color.into());
            }
        }
        if let Some((name, h)) = self.group_hover
            && Some(name) == group
        {
            self.apply_hover(h);
        }
        let b = self.bounds;
        let visible = b.intersect(self.clip).size;
        if self.visual.opacity <= 0.
            || ((visible.width <= 0. || visible.height <= 0.)
                && (self.visual.clip || self.children.is_empty()))
        {
            return;
        }
        let mut style = self
            .visual
            .absolute()
            .size(b.size.width, b.size.height)
            .left(b.left() - parent.x)
            .top(b.top() - parent.y);
        // A CPUI clip also clips the container's outer shadow. Paint it as a
        // sibling so scrollable sheets keep their rounded, soft edges.
        if style.clip && style.shadow.is_some() {
            ui.container(cpui::Style {
                clip: false,
                ..style
            })
            .children(|_| {});
            style.shadow = None;
        }
        if let Some(bg) = self.bg {
            style = match bg {
                Background::Solid(c) => style.bg(c),
                Background::Gradient(g) => style.bg_gradient(g),
            };
        }
        let edges = self.edges;
        let uniform =
            edges.top == edges.bottom && edges.top == edges.right && edges.top == edges.left;
        if uniform
            && let Some(color) = self.border
            && edges.top > 0.
        {
            style = style.border(edges.top, color);
        }
        ui.container(style).children(|ui| {
            if !uniform && let Some(color) = self.border {
                let line = cpui::Style::row().absolute().bg(color);
                if edges.right > 0. {
                    ui.container(line.w(edges.right).h_fill().right(0.).top(0.))
                        .children(|_| {});
                }
                if edges.top > 0. {
                    ui.container(line.h(edges.top).w_fill().left(0.).top(0.))
                        .children(|_| {});
                }
                if edges.bottom > 0. {
                    ui.container(line.h(edges.bottom).w_fill().left(0.).bottom(0.))
                        .children(|_| {});
                }
            }
            match self.content {
                Content::Empty => (),
                Content::Text(value) => {
                    #[cfg(target_os = "macos")]
                    if mac_text::present(ui, self.text, &value, b) {
                        return;
                    }
                    let font = self.text.font();
                    // text_right is physical, while CPUI resolves Start/End in reading order.
                    let alignment = match self.text.align {
                        Some(cpui::Align::End) if cpui::TextDirection::of(&value).is_rtl() => {
                            cpui::Align::Start
                        }
                        other => other.unwrap_or(cpui::Align::Start),
                    };
                    let text = ui
                        .text(value)
                        .font(font.kind)
                        .text_size(font.size)
                        .font_weight(font.weight)
                        .line_height(self.text.height())
                        .text_color(self.text.color.unwrap_or_else(black))
                        .text_align(alignment)
                        .w_fill();
                    if self.text.truncate {
                        text.truncate();
                    }
                }
                Content::Image(image) => {
                    if let Some(bitmap) = &image.0 {
                        ui.image(bitmap).size(b.size.width, b.size.height);
                    }
                }
                Content::Widget(draw) => draw(ui, b),
            }
            for child in self.children {
                child.present(ui, b.origin, group, dragging);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_edges_meet_at_fractional_dpi_without_half_pixel_drift() {
        for dpi in [1., 1.25, 1.5, 2., 3.] {
            let mut root = div();
            root.bounds = Bounds::new(point(-0.5 / dpi, 0.), size(30. / dpi, 10. / dpi));
            for x in [0.5, 10.5] {
                let mut child = div();
                child.bounds = Bounds::new(point(x / dpi, 0.), size(10. / dpi, 10. / dpi));
                child.clip = child.bounds;
                root.children.push(child);
            }
            root.snap_bounds(dpi);
            let a = &root.children[0];
            let b = &root.children[1];
            assert_eq!(root.bounds.left(), 0.);
            assert_eq!(a.bounds.left(), 0.);
            assert_eq!(a.bounds.right(), b.bounds.left());
            assert_eq!(a.bounds, a.clip);
            assert_eq!(b.bounds, b.clip);
        }
    }
}
