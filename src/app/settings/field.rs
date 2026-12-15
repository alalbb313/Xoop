//! Single-line editor shared by the picker and action sheets. Offsets in the
//! model are UTF-8 bytes. Native text services exchange UTF-16 ranges.
use super::*;
use std::ops::Range;

#[derive(Default)]
pub(super) struct TextField {
    pub(super) text: String,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    layout: Option<(ShapedLine, Point<Pixels>)>,
    dragging: bool,
}

impl TextField {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn from_units(text: &str, units: usize) -> usize {
        let mut read = 0;
        for (byte, ch) in text.char_indices() {
            read += ch.len_utf16();
            if read > units {
                return byte;
            }
        }
        text.len()
    }

    fn bytes(&self, range: Range<usize>) -> Range<usize> {
        Self::from_units(&self.text, range.start)
            ..Self::from_units(&self.text, range.end.max(range.start))
    }

    fn units(&self, range: Range<usize>) -> Range<usize> {
        self.text[..range.start].encode_utf16().count()
            ..self.text[..range.end].encode_utf16().count()
    }

    fn next(&self, forward: bool) -> usize {
        if forward {
            self.text[self.caret..]
                .chars()
                .next()
                .map_or(self.caret, |ch| self.caret + ch.len_utf8())
        } else {
            self.text[..self.caret]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }

    fn position(&self, x: Pixels) -> usize {
        self.layout
            .as_ref()
            .filter(|(line, _)| line.text.as_ref() == self.text)
            .map_or(self.text.len(), |(line, origin)| {
                line.closest_index_for_x(x - origin.x)
            })
    }

    fn replace(
        &mut self,
        range: Option<Range<usize>>,
        insertion: &str,
        mark: bool,
        selection: Option<Range<usize>>,
    ) {
        let range = range
            .map(|r| self.bytes(r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.range());
        let start = range.start;
        let insertion = insertion.replace(['\n', '\r'], "");
        let end = start + insertion.len();
        self.text.replace_range(range, &insertion);
        self.marked = (mark && end > start).then_some(start..end);
        if let Some(selected) = selection {
            self.anchor = start + Self::from_units(&insertion, selected.start);
            self.caret = start + Self::from_units(&insertion, selected.end);
        } else {
            self.anchor = end;
            self.caret = end;
        }
    }
}

impl Settings {
    pub(super) fn begin_field(&mut self, content: String) {
        self.ui.field = TextField {
            anchor: content.len(),
            caret: content.len(),
            text: content,
            ..Default::default()
        };
    }

    fn field_changed(&mut self, w: &mut Window, cx: &mut Cx) {
        w.notify_text_input_changed(&self.focus);
        if let Some(picker) = &mut self.ui.picker {
            picker.cursor = None;
            picker.scroll.set_offset(Point::default());
        } else if self.ui.editing_cycle_name && self.ui.field.marked.is_none() {
            self.cycle_name_changed(cx);
        } else if self.ui.sheet == Some(Sheet::Custom) && self.custom_name_focused() {
            self.custom_name_changed(cx);
        }
        cx.notify();
    }

    pub(super) fn field_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Cx) -> bool {
        let key = e.keystroke.key.as_str();
        let mods = e.keystroke.modifiers;
        let command = mods.platform || (mods.control && !cfg!(target_os = "macos"));
        let field = &mut self.ui.field;
        if field.marked.is_some() {
            return true;
        }
        match key {
            "enter" | "escape" | "up" | "down" | "tab" => return false,
            "a" if command => {
                field.anchor = 0;
                field.caret = field.text.len();
            }
            "c" | "x" if command => {
                if !field.range().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        field.text[field.range()].to_owned(),
                    ));
                    if key == "x" {
                        field.replace(None, "", false, None);
                        self.field_changed(w, cx);
                    }
                }
            }
            "v" if command => {
                if let Some(content) = cx.read_from_clipboard().and_then(|v| v.text()) {
                    field.replace(None, &content, false, None);
                    self.field_changed(w, cx);
                }
            }
            "left" | "right" | "home" | "end" => {
                let forward = matches!(key, "right" | "end");
                let selection = field.range();
                field.caret = if command || matches!(key, "home" | "end") {
                    if forward { field.text.len() } else { 0 }
                } else if !mods.shift && !selection.is_empty() {
                    if forward {
                        selection.end
                    } else {
                        selection.start
                    }
                } else {
                    field.next(forward)
                };
                if !mods.shift {
                    field.anchor = field.caret;
                }
            }
            "backspace" | "delete" => {
                if field.range().is_empty() {
                    field.anchor = if command {
                        0
                    } else {
                        field.next(key == "delete")
                    };
                }
                field.replace(None, "", false, None);
                self.field_changed(w, cx);
            }
            // Printable keys and IME composition are delivered to EntityInputHandler.
            _ => return true,
        }
        cx.stop_propagation();
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
        true
    }

    pub(super) fn field_view(&self, placeholder: &'static str, cx: &mut Cx) -> Div {
        let owner = cx.entity();
        let focus = self.focus.clone();
        let field = &self.ui.field;
        let text: SharedString = field.text.clone().into();
        let hint = self.muted();
        let accent = self.accent();
        let selected = field.range();
        let caret = field.caret;
        let marked = field.marked.clone();
        let input = canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                w.handle_input(&focus, ElementInputHandler::new(bounds, owner.clone()), cx);
                let style = w.text_style();
                let display = if text.is_empty() {
                    placeholder.into()
                } else {
                    text.clone()
                };
                let run = TextRun {
                    len: display.len(),
                    font: style.font(),
                    color: if text.is_empty() {
                        hint.into()
                    } else {
                        style.color
                    },
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = w.text_system().shape_line(display, px(13.), &[run], None);
                let x = line.x_for_index(caret);
                let origin = point(
                    bounds.left() - (x - bounds.size.width + px(2.)).max(px(0.)),
                    bounds.top(),
                );
                let segment = |range: Range<usize>, top: Pixels, height: Pixels| {
                    let start = line.x_for_index(range.start);
                    let width = line.x_for_index(range.end) - start;
                    Bounds::new(point(origin.x + start, top), size(width, height))
                };
                if !selected.is_empty() {
                    w.paint_quad(fill(
                        segment(selected.clone(), origin.y, px(16.)),
                        accent.alpha(0.45),
                    ));
                }
                let _ = line.paint(origin, px(16.), TextAlign::Left, None, w, cx);
                if let Some(mark) = &marked {
                    w.paint_quad(fill(
                        segment(mark.clone(), origin.y + px(15.), px(1.)),
                        accent,
                    ));
                }
                if selected.is_empty() && focus.is_focused(w) {
                    w.paint_quad(fill(
                        Bounds::new(point(origin.x + x, origin.y), size(px(1.5), px(16.))),
                        accent,
                    ));
                }
                owner.update(cx, |s, _| s.ui.field.layout = Some((line, origin)));
            },
        )
        .size_full();
        div()
            .flex_1()
            .min_w_0()
            .h(px(16.))
            .overflow_hidden()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    let f = &mut s.ui.field;
                    f.dragging = true;
                    f.caret = f.position(e.position.x);
                    if e.click_count >= 2 {
                        f.anchor = 0;
                        f.caret = f.text.len();
                    } else if !e.modifiers.shift {
                        f.anchor = f.caret;
                    }
                    w.notify_text_selection_changed(&s.focus);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| {
                let f = &mut s.ui.field;
                if f.dragging && e.pressed_button == Some(MouseButton::Left) {
                    f.caret = f.position(e.position.x);
                    w.notify_text_selection_changed(&s.focus);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.ui.field.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, _| s.ui.field.dragging = false),
            )
            .child(input)
    }
}

impl EntityInputHandler for Settings {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<String> {
        let f = &self.ui.field;
        let bytes = f.bytes(range);
        *actual = Some(f.units(bytes.clone()));
        Some(f.text[bytes].to_owned())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<UTF16Selection> {
        let f = &self.ui.field;
        Some(UTF16Selection {
            range: f.units(f.range()),
            reversed: f.caret < f.anchor,
        })
    }
    fn set_selected_text_range(&mut self, range: Range<usize>, w: &mut Window, cx: &mut Cx) {
        let f = &mut self.ui.field;
        let bytes = f.bytes(range);
        f.anchor = bytes.start;
        f.caret = bytes.end;
        w.notify_text_selection_changed(&self.focus);
        cx.notify();
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Cx) -> Option<usize> {
        Some(self.ui.field.text.encode_utf16().count())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Cx) -> Option<Range<usize>> {
        let f = &self.ui.field;
        f.marked.clone().map(|r| f.units(r))
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Cx) {
        self.ui.field.marked = None;
        self.field_changed(w, cx);
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.ui.field.replace(range, text, false, None);
        self.field_changed(w, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.ui.field.replace(range, text, true, selection);
        self.field_changed(w, cx);
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<Bounds<Pixels>> {
        let f = &self.ui.field;
        let (line, origin) = f.layout.as_ref()?;
        let range = f.bytes(range);
        Some(Bounds::from_corners(
            point(origin.x + line.x_for_index(range.start), bounds.top()),
            point(origin.x + line.x_for_index(range.end), bounds.bottom()),
        ))
    }
    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Cx,
    ) -> Option<usize> {
        let f = &self.ui.field;
        let i = f.position(point.x);
        Some(f.units(i..i).start)
    }
}

#[cfg(test)]
mod tests {
    use super::TextField;
    #[test]
    fn marked_input_replaces_the_composition_and_respects_utf16() {
        let mut f = TextField::default();
        f.replace(None, "🚀最大化", false, None);
        f.replace(Some(2..4), "ju", true, Some(2..2));
        assert_eq!(f.text, "🚀ju化");
        f.replace(None, "居中", false, None);
        assert_eq!(f.text, "🚀居中化");
        assert_eq!(f.units(f.range()), 4..4);
        f.anchor = f.next(false);
        f.replace(None, "", false, None);
        assert_eq!(f.text, "🚀居化");
    }
}
