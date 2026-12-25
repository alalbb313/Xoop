//! Ctrl+V after the local container clipboard and text editors have declined it.
use super::*;
use crate::desktop::history::{self, Content};

fn images(files: Vec<String>) -> Vec<PathBuf> {
    use image::ImageFormat::{Bmp, Gif, Jpeg, Png, Tiff, WebP};
    files
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| {
            matches!(
                image::ImageFormat::from_path(path),
                Ok(Png | Jpeg | WebP | Tiff | Gif | Bmp)
            )
        })
        .collect()
}

impl Collage {
    pub(super) fn paste_image(&mut self, ui: &Ui<'_>, point: (f32, f32)) {
        let doc = self.document;
        let destination = if doc {
            None
        } else {
            self.view
                .divider
                .drop_target(&self.parts, self.design, Some(point), false)
        };
        let count = self.parts.len();
        let pixels = partition::source_pixels(&self.parts, None);
        let replaced = partition::source_pixels(&self.parts, destination);
        let label = tr("剪切板").to_owned();
        self.task(ui, move || {
            let item = history::pasted_picture();
            let paths = match item {
                Some(Content::Files(paths)) => images(paths),
                Some(Content::Image(image)) => {
                    let mut budget = if destination.is_some() {
                        Budget {
                            count: 0,
                            pixels: replaced,
                        }
                    } else {
                        Budget { count, pixels }
                    };
                    budget.add(&image)?;
                    return Ok(Outcome::Loaded(
                        vec![Part::new(label, image)],
                        false,
                        destination,
                    ));
                }
                _ => return Ok(Outcome::PasteMarks),
            };
            if paths.is_empty() {
                return Ok(Outcome::PasteMarks);
            }
            if paths.len() == 1 && destination.is_some() {
                return Ok(Outcome::Loaded(
                    load(
                        paths,
                        Budget {
                            count: 0,
                            pixels: replaced,
                        },
                    )?,
                    false,
                    destination,
                ));
            }
            let parts = load(paths, Budget { count, pixels })?;
            if !doc && count > 0 && parts.len() > 1 {
                Ok(Outcome::PasteMany(parts, point))
            } else {
                Ok(Outcome::Loaded(parts, false, None))
            }
        });
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn file_paste_keeps_image_paths_in_order() {
        let paths = super::images(
            ["a.PNG", "b.txt", "c.pdf", "d.jpg"]
                .map(String::from)
                .to_vec(),
        );
        assert_eq!(
            paths,
            [
                std::path::PathBuf::from("a.PNG"),
                std::path::PathBuf::from("d.jpg")
            ]
        );
    }
}
