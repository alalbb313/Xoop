//! F3 backgrounds are local to the presentation. Decode only the requested
//! page on a worker and never replace the displayed one on a load error.
use super::*;
use cpui::{FileDialog, FileDialogOutcome};
use std::{path::PathBuf, sync::mpsc};

mod panel;
mod whiteboard;
pub(super) use whiteboard::Layout;
#[cfg_attr(unix, path = "background/presentation_unix.rs")]
mod presentation;
const DECKS: &[&str] = &["ppt", "pptx", "pptm", "pps", "ppsx", "dps", "dpt"];

fn deck(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| DECKS.iter().any(|name| name.eq_ignore_ascii_case(ext)))
}

pub(in crate::desktop) fn load_image(path: &std::path::Path) -> Result<RgbaImage> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(24000);
    limits.max_image_height = Some(32000);
    limits.max_alloc = Some(128 << 20);
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(limits);
    let image = reader.decode()?;
    ensure!(
        image.width() as u64 * image.height() as u64 <= 32_000_000,
        "图片超过 3200 万像素"
    );
    Ok(image.into_rgba8())
}

#[derive(Default)]
pub(super) struct Slides {
    pub pick: bool,
    pub open: bool,
    restore_laser: bool,
    state: whiteboard::State,
    panel: panel::Panel,
    dialog: bool,
    original: Option<(Bitmap, bool)>,
    paths: Vec<PathBuf>,
    page: usize,
    pending: Option<Loading>,
    presentation: presentation::Presentation,
}

struct Loading {
    index: usize,
    new_paths: Option<Vec<PathBuf>>,
    result: mpsc::Receiver<Result<Bitmap>>,
}

impl Board {
    pub(super) fn reset_backdrop(&mut self) {
        self.media_live();
        self.close_whiteboard_panel();
        let generation = self.backdrop.state.generation.wrapping_add(1);
        self.stop_presentation();
        if let Some((original, live)) = self.backdrop.original.take() {
            self.source = original;
            self.live = live;
        }
        self.backdrop = Slides::default();
        self.backdrop.state.generation = generation;
    }

    fn load_slide(&mut self, ui: &Ui<'_>, page: usize, new_paths: Option<Vec<PathBuf>>) {
        let paths = new_paths.as_ref().unwrap_or(&self.backdrop.paths);
        let Some(path) = paths.get(page).cloned() else {
            return;
        };
        let wake = ui.waker();
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("Xoop slide".into())
            .spawn(move || {
                let frame = load_image(&path).and_then(|image| {
                    let (w, h) = image.dimensions();
                    Bitmap::from_rgba(w, h, image.into_raw()).context("图片尺寸无效")
                });
                if tx.send(frame).is_ok() {
                    wake.wake();
                }
            })
            .is_ok()
        {
            self.backdrop.pending = Some(Loading {
                index: page,
                new_paths,
                result: rx,
            });
        } else {
            self.copy_error = Some(tr("操作失败").into());
        }
    }

    pub(super) fn background_ui(&mut self, ui: &mut Ui<'_>) -> bool {
        const DIALOG: &str = "presentation-background";
        // A frozen snapshot owns the canvas and its keyboard until explicitly
        // deselected. Leave pending image results in their channel rather than
        // switching back to the live scene when a worker finishes.
        if self.media.blocks_through() || self.drag.is_some() {
            return false;
        }
        // In particular, never replace an image halfway through resizing it.
        if self.backdrop.state.dragging() || self.backdrop.panel.tracking() {
            return self.whiteboard_input(ui);
        }
        self.poll_presentation(ui);
        if let Some(load) = &self.backdrop.pending {
            let result = match load.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return self.whiteboard_input(ui),
                Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!("操作失败")),
            };
            let loading = self.backdrop.pending.take().unwrap();
            match result {
                Ok(bitmap) => {
                    self.stop_presentation();
                    if let Some(paths) = loading.new_paths {
                        self.backdrop.paths = paths;
                        self.backdrop.state.new_deck(self.backdrop.paths.len());
                    }
                    self.backdrop.page = loading.index;
                    self.backdrop
                        .state
                        .set_image(loading.index, bitmap, self.source.size());
                    self.copy_error = None;
                }
                Err(e) => {
                    if let Some(mut paths) = loading.new_paths
                        && paths.len() > 1
                    {
                        paths.remove(0);
                        self.load_slide(ui, 0, Some(paths));
                    } else {
                        self.copy_error = Some(tr(&e.to_string()).into());
                    }
                }
            }
        }
        if self.backdrop.dialog {
            if let Some(outcome) = ui.file_dialog_outcome(DIALOG) {
                self.backdrop.dialog = false;
                match outcome {
                    FileDialogOutcome::Chosen(paths) if !paths.is_empty() => {
                        if paths.iter().any(|path| deck(path)) {
                            if paths.len() == 1 {
                                self.open_presentation(ui, paths[0].to_owned());
                            } else {
                                self.copy_error = Some(tr("只可选择一份本机演示文稿").into());
                            }
                            return true;
                        }
                        self.load_slide(ui, 0, Some(paths.to_vec()));
                    }
                    FileDialogOutcome::Unavailable => self.copy_error = Some(tr("操作失败").into()),
                    _ => {}
                }
            }
            return true;
        }
        if self.drag.is_some()
            || self.text.is_some()
            || self.watermark.focused()
            || self.number.is_some()
        {
            return false;
        }
        if ui.shortcut_pressed(cpui::Shortcut::command('o').shift()) {
            self.attach_presentation(ui);
            return true;
        }
        if std::mem::take(&mut self.backdrop.pick)
            || ui.shortcut_pressed(cpui::Shortcut::command('o'))
        {
            self.backdrop.dialog = true;
            let dialog = FileDialog::open_files().filter(
                tr("图片"),
                &["png", "jpg", "jpeg", "bmp", "webp", "gif", "tiff", "tif"],
            );
            let dialog = dialog.filter(tr("演示文稿"), DECKS);
            ui.show_file_dialog(DIALOG, dialog);
            return true;
        }
        let next = ui.key_pressed(Key::PageDown);
        if (ui.key_pressed(Key::PageUp) || next) && self.turn_presentation(ui, next) {
            return true;
        }
        let count = self.backdrop.paths.len();
        if count > 1 && (ui.key_pressed(Key::PageDown) || ui.key_pressed(Key::PageUp)) {
            let next = if ui.key_pressed(Key::PageDown) {
                1
            } else {
                count - 1
            };
            self.load_slide(ui, (self.backdrop.page + next) % count, None);
            return true;
        }
        self.whiteboard_input(ui)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presentation_filter_checks_the_final_extension_only() {
        for path in ["A.PPTX", "报告.dps", "Report.ppsx", "p.Pptm", "doc.Dpt"] {
            assert!(deck(std::path::Path::new(path)));
        }
        for path in [
            "demo.ppt.exe",
            "deck.pptx.lnk",
            "notes.doc",
            "a.pptm ",
            "ppt",
            "demo.png",
        ] {
            assert!(!deck(std::path::Path::new(path)));
        }
    }
}
