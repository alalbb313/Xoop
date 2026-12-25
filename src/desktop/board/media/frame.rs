//! Composite recorded pixels from the same scene as the editor. Never
//! sample the tool windows. The native worker only returns a bare desktop.
use super::*;

impl Board {
    pub(in crate::desktop::board) fn recording_frame(
        &mut self,
        desktop: Option<RgbaImage>,
    ) -> Option<RgbaImage> {
        // Selection changes can race the screen capture worker. Only accept
        // a result matching the active scene and the current desktop size.
        let video = self.primary == Tool::Record;
        let output = if video { self.selected? } else { self.full() };
        if (self.live || video) != desktop.is_some() {
            return None;
        }
        if let Some(frame) = desktop {
            let (w, h) = (output.w, output.h);
            if frame.dimensions() != (w, h) {
                return None;
            }
            #[cfg(target_os = "linux")]
            if self.mounted != 0 {
                // X11 captures the already composited desktop, including our
                // visible marks. Repainting them would double their opacity.
                let mut frame = frame;
                self.composite_system_pointer(&mut frame);
                return Some(frame);
            }
            let frame = Bitmap::from_rgba(w, h, frame.into_raw())?;
            if video {
                self.filters = Default::default();
                self.media.frame = Some((output, frame));
            } else {
                self.source = frame;
            }
        }
        // The selected snapshot already contains its original background.
        if !video && !self.media.snapshot_active() {
            self.compose_background();
        }
        // Existing text currently being edited is hidden by active_marks().
        // Swap in its draft only for this render, even at the undo limit.
        let replacing = self.text_index.take();
        if let (Some(i), Some(text)) = (replacing, &mut self.text)
            && let Some(Edit::Mark(saved)) = self.edits.get_mut(i)
        {
            std::mem::swap(saved, text);
        }
        let draft = match &self.drag {
            Some(Drag::Draw(mark, _)) => Some(mark),
            _ => self.text.as_ref().filter(|_| replacing.is_none()),
        };
        let draft = draft.filter(|_| self.edits.len() < MAX_EDITS).cloned();
        let appended = draft.is_some();
        if let Some(mark) = draft {
            self.edits.push(Edit::Mark(mark));
        }
        let mut pixels = self.render_content(output);
        if appended {
            self.edits.pop();
        }
        if let (Some(i), Some(text)) = (replacing, &mut self.text)
            && let Some(Edit::Mark(saved)) = self.edits.get_mut(i)
        {
            std::mem::swap(saved, text);
        }
        self.text_index = replacing;
        // Match the live overlay in both full-desktop and cropped recordings.
        self.composite_demo_fx(&mut pixels);
        Some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn solid(red: u8) -> RgbaImage {
        RgbaImage::from_pixel(256, 144, Rgba([red, 80, 40, 255]))
    }
    fn demo() -> Board {
        Board::new(
            Shot {
                x: 0,
                y: 0,
                rgba: solid(128),
            },
            Action::Demo,
            false,
        )
        .unwrap()
    }
    fn stroke() -> Mark {
        Mark {
            style: Default::default(),
            tool: Tool::Pen,
            type_style: Default::default(),
            highlight: Default::default(),
            angle: 0.,
            width: 6.,
            color: 0x11ee22,
            opacity: None,
            ticks: Vec::new(),
            seed: 0,
            points: vec![(20., 20.), (180., 20.)],
            label: String::new(),
        }
    }
    #[test]
    fn recording_tracks_desktop_and_stroke_before_and_after_pointer_release() {
        let mut b = demo();
        b.live = true;
        let fresh = b.recording_frame(Some(solid(17))).unwrap();
        assert_eq!(fresh, solid(17));
        b.drag = Some(Drag::Draw(stroke(), 16));
        let drawing = b.recording_frame(Some(solid(40))).unwrap();
        assert_eq!(drawing[(30, 90)], solid(40)[(30, 90)]);
        assert_ne!(drawing[(90, 20)], solid(40)[(90, 20)]);
        assert!(b.edits.is_empty());
        b.drag = None;
        b.record(Edit::Mark(stroke()));
        assert_eq!(drawing, b.recording_frame(Some(solid(40))).unwrap());
    }
    #[test]
    fn switching_snapshots_cannot_burn_a_live_frame_into_a_saved_page() {
        let mut b = demo();
        b.record(Edit::Mark(stroke()));
        let frozen = b.render_content(b.full());
        b.create_snapshot();
        b.live = true;
        b.edits.clear();
        b.select_snapshot(0);
        assert!(b.recording_frame(Some(solid(5))).is_none());
        assert_eq!(b.recording_frame(None).unwrap(), frozen);
        b.media_live();
        assert!(b.recording_frame(None).is_none());
        assert_eq!(b.recording_frame(Some(solid(77))).unwrap(), solid(77));
        b.select_snapshot(0);
        assert_eq!(b.recording_frame(None).unwrap(), frozen);
    }
    #[test]
    fn recording_does_not_hide_or_commit_an_existing_text_edit() {
        let mut b = demo();
        let mut original = stroke();
        original.tool = Tool::Text;
        original.label = "old".into();
        let mut draft = original.clone();
        draft.label = "updated".into();
        b.record(Edit::Mark(draft.clone()));
        let edited = b.render_content(b.full());
        b.edits[0] = Edit::Mark(original.clone());
        b.text = Some(draft.clone());
        b.text_index = Some(0);
        assert_eq!(b.recording_frame(None).unwrap(), edited);
        assert_eq!(b.text_index, Some(0));
        assert_eq!(b.text, Some(draft));
        assert!(matches!(&b.edits[0],Edit::Mark(m) if m==&original));
    }
}
