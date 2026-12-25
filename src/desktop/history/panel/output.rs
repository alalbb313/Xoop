//! A click snapshots immutable clipboard entries. Preparing mixed HTML never
//! touches Windows or reads a referenced file. Only the active panel can
//! deliver the result, after another focus and clipboard-generation check.
use super::delivery::{self, Target};
use super::*;

const LINE_BREAK: &str = if cfg!(windows) { "\r\n" } else { "\n" };

#[derive(Clone)]
pub(super) struct Part {
    pub format: u16,
    pub data: Arc<[u8]>,
    rich: Option<Arc<rich::Document>>,
}

impl Part {
    pub fn entry(item: &Item) -> Self {
        Self {
            format: item.format,
            data: item.data.clone(),
            rich: item.rich.clone(),
        }
    }

    pub fn text(text: &str) -> Self {
        Self {
            format: CF_UNICODETEXT,
            data: wide(text).into(),
            rich: None,
        }
    }

    fn string(&self) -> Result<String> {
        if self.format == CF_HDROP {
            return Ok(decode_files(&self.data).context("files")?.join(LINE_BREAK));
        }
        ensure!(self.format == CF_UNICODETEXT);
        let mut units = words(&self.data);
        ensure!(units.pop() == Some(0) && !units.contains(&0));
        Ok(String::from_utf16(&units)?)
    }
}

pub(super) struct Batch {
    pub parts: Vec<Part>,
    pub html: Option<Vec<u8>>,
}

#[cfg(unix)]
pub(super) enum Payload<'a> {
    Native(Content),
    Html(&'a str, Option<String>),
}

impl Batch {
    fn one(part: Part) -> Self {
        let html = part.rich.as_ref().map(|doc| html_block(&doc.fragment));
        Self {
            parts: vec![part],
            html,
        }
    }

    #[cfg(unix)]
    pub(super) fn payload(&self) -> Result<Payload<'_>> {
        let part = self.parts.first().context("clipboard data")?;
        // A merged image-only batch keeps just its first bitmap for Windows'
        // DIB fallback. Only the HTML contains every image, including when
        // pasting a previously merged entry from history.
        if let Some(html) = &self.html
            && matches!(part.format, CF_UNICODETEXT | CF_DIBV5)
        {
            let fragment = rich::fragment(html).context("clipboard HTML")?;
            let text = (part.format == CF_UNICODETEXT)
                .then(|| part.string())
                .transpose()?;
            return Ok(Payload::Html(fragment, text));
        }
        let raw = match part.format {
            CF_UNICODETEXT => Raw::Text(part.data.to_vec()),
            CF_DIBV5 => Raw::Dib(part.data.to_vec()),
            CF_HDROP => Raw::Files(part.data.to_vec()),
            _ => anyhow::bail!("clipboard data"),
        };
        Ok(Payload::Native(
            Content::decode(raw).context("clipboard data")?,
        ))
    }
}

// CF_HTML offsets count UTF-8 bytes from the start of the header.
pub(in crate::desktop::history) fn html_block(fragment: &str) -> Vec<u8> {
    const START: &str = "<html><body><!--StartFragment-->";
    const END: &str = "<!--EndFragment--></body></html>";
    let header = |start: usize| {
        let a = start + START.len();
        let b = a + fragment.len();
        let end = b + END.len();
        format!(
            "Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{a:010}\r\nEndFragment:{b:010}\r\n"
        )
    };
    let mut out = header(header(0).len());
    out.push_str(START);
    out.push_str(fragment);
    out.push_str(END);
    out.push('\0');
    out.into_bytes()
}

pub(in crate::desktop::history) fn image_tag(html: &mut String, png: &[u8]) {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    html.push_str("<img src=\"data:image/png;base64,");
    html.reserve(png.len().div_ceil(3) * 4);
    for chunk in png.chunks(3) {
        let value = u32::from_be_bytes([
            0,
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ]);
        for i in 0..4 {
            html.push(if i > chunk.len() {
                '='
            } else {
                ALPHABET[((value >> (18 - i * 6)) & 63) as usize] as char
            });
        }
    }
    html.push_str("\">");
}

fn merge(parts: Vec<Part>) -> Result<Batch> {
    const MAX_RICH: usize = 48 << 20;
    ensure!(!parts.is_empty());
    if parts.iter().all(|p| p.format == CF_HDROP) {
        let mut files = Vec::new();
        for p in parts {
            files.extend(decode_files(&p.data).context("files")?);
            ensure!(files.len() <= 256);
        }
        return Ok(Batch::one(Part {
            format: CF_HDROP,
            data: encode_files(&files).into(),
            rich: None,
        }));
    }
    let rich = parts
        .iter()
        .any(|p| p.format == CF_DIBV5 || p.rich.is_some());
    let mut text = String::new();
    let mut html = String::new();
    let mut first_image = None;
    for mut part in parts {
        if let Some(doc) = part.rich.take() {
            ensure!(html.len() + doc.fragment.len() <= MAX_RICH);
            html.push_str(&doc.fragment);
            if part.format == CF_UNICODETEXT {
                if !text.is_empty() {
                    text.push_str(LINE_BREAK);
                }
                text.push_str(&part.string()?);
                ensure!(text.len() <= 4 << 20);
            } else if part.format == CF_DIBV5 {
                first_image.get_or_insert(part);
            }
        } else if part.format == CF_DIBV5 {
            let image = decode_dib(&part.data).context("bitmap")?;
            let png = png_bytes(image.width(), image.height(), image.as_raw())?;
            ensure!(html.len() + png.len().div_ceil(3) * 4 + 64 <= MAX_RICH);
            html.push_str("<div>");
            image_tag(&mut html, &png);
            html.push_str("</div>");
            first_image.get_or_insert(part);
        } else {
            let value = part.string()?;
            if !text.is_empty() {
                text.push_str(LINE_BREAK);
            }
            text.push_str(&value);
            ensure!(text.len() <= 4 << 20);
            if rich {
                html.push_str("<div style=\"white-space:pre-wrap\">");
                for c in value.chars() {
                    match c {
                        '&' => html.push_str("&amp;"),
                        '<' => html.push_str("&lt;"),
                        '>' => html.push_str("&gt;"),
                        _ => html.push(c),
                    }
                }
                html.push_str("</div>");
                ensure!(html.len() <= MAX_RICH);
            }
        }
    }
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(Part::text(&text));
    }
    parts.extend(first_image);
    ensure!(!parts.is_empty());
    Ok(Batch {
        parts,
        html: rich.then(|| html_block(&html)),
    })
}

enum Stage {
    Preparing(Receiver<Result<Batch>>),
    Refocus,
    Waiting(Instant),
    Next(Instant),
}

pub(super) struct Job {
    stage: Stage,
    owner: usize,
    target: Target,
    sequence: u32,
    started: Instant,
    steps: VecDeque<Batch>,
}

impl Job {
    pub fn start(owner: usize, target: Target, parts: Vec<Part>, merged: bool) -> Result<Self> {
        ensure!(!parts.is_empty() && target.ready(owner));
        let sequence = delivery::sequence();
        ensure!(sequence != 0);
        let mut steps = VecDeque::new();
        let stage = if merged && parts.len() > 1 {
            let (tx, rx) = mpsc::sync_channel(1);
            thread::Builder::new()
                .name("Xoop clipboard merge".into())
                .spawn(move || {
                    let _ = tx.send(merge(parts));
                })?;
            Stage::Preparing(rx)
        } else {
            steps.extend(parts.into_iter().map(Batch::one));
            Stage::Refocus
        };
        Ok(Self {
            stage,
            owner,
            target,
            sequence,
            steps,
            started: Instant::now(),
        })
    }

    // Some(delay) asks CPUI for another frame. No timers outlive the window.
    pub fn tick(&mut self, now: Instant) -> Result<Option<Duration>> {
        ensure!(self.sequence == delivery::sequence());
        if let Stage::Preparing(rx) = &self.stage {
            ensure!(
                self.started.elapsed() < Duration::from_secs(3) && self.target.ready(self.owner)
            );
            match rx.try_recv() {
                Ok(batch) => self.steps.push_back(batch?),
                Err(mpsc::TryRecvError::Empty) => return Ok(Some(Duration::from_millis(16))),
                Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("merge cancelled"),
            }
            self.stage = Stage::Refocus;
        }
        if matches!(self.stage, Stage::Refocus) {
            ensure!(self.target.refocus(self.owner));
            let wait = Duration::from_millis(80);
            self.stage = Stage::Waiting(now + wait);
            return Ok(Some(wait));
        }
        let (Stage::Waiting(due) | Stage::Next(due)) = self.stage else {
            unreachable!()
        };
        // A suspended app must not paste a delayed command when it resumes.
        ensure!(now.saturating_duration_since(due) < Duration::from_millis(400));
        if matches!(self.stage, Stage::Waiting(_)) {
            // CPUI can receive a focus-loss frame before the other UI
            // thread has finished restoring its previous child control.
            if now < due {
                return Ok(Some(due - now));
            }
            if self.target.restoring(self.owner) {
                return Ok(Some(Duration::from_millis(16)));
            }
        }
        ensure!(self.target.focused());
        if now < due {
            return Ok(Some(due - now));
        }
        let batch = self.steps.front().context("missing selection")?;
        let Some(written) = self.target.send(self.owner, self.sequence, batch)? else {
            // A clipboard reader can briefly overlap the click. Keep the
            // original batch and recheck focus and sequence on the next frame.
            ensure!(now.saturating_duration_since(due) < Duration::from_millis(100));
            return Ok(Some(Duration::from_millis(12)));
        };
        self.sequence = written;
        self.steps.pop_front();
        if self.steps.is_empty() {
            return Ok(None);
        }
        let wait = Duration::from_millis(100);
        self.stage = Stage::Next(Instant::now() + wait);
        Ok(Some(wait))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(name: &str) -> Part {
        Part {
            format: CF_HDROP,
            data: encode_files(&[name.to_owned()]).into(),
            rich: None,
        }
    }
    #[test]
    fn merged_text_and_files_preserve_selection_order() {
        let out = merge(vec![
            Part::text("先"),
            Part::text("第二"),
            Part::text("last"),
        ])
        .unwrap();
        assert_eq!(out.parts.len(), 1);
        assert!(out.html.is_none());
        assert_eq!(
            out.parts[0].string().unwrap(),
            if cfg!(windows) {
                "先\r\n第二\r\nlast"
            } else {
                "先\n第二\nlast"
            }
        );
        let out = merge(vec![file("C:\\b"), file("D:\\a")]).unwrap();
        assert_eq!(out.parts[0].format, CF_HDROP);
        assert_eq!(
            decode_files(&out.parts[0].data).unwrap(),
            ["C:\\b", "D:\\a"]
        );
        assert!(merge(vec![file("x"); 257]).is_err());
    }
    #[test]
    fn mixed_html_uses_utf8_offsets_and_escaped_inert_text() {
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
        let item = Item::from_content(1, &Content::Image(image));
        let out = merge(vec![
            Part::text("一<test>&"),
            Part::entry(&item),
            Part::text("二"),
        ])
        .unwrap();
        assert_eq!(
            out.parts[0].string().unwrap(),
            if cfg!(windows) {
                "一<test>&\r\n二"
            } else {
                "一<test>&\n二"
            }
        );
        assert_eq!(out.parts[1].data, item.data);
        let html = String::from_utf8(out.html.unwrap()).unwrap();
        let offsets: Vec<usize> = html
            .lines()
            .skip(1)
            .take(4)
            .map(|s| s.split_once(':').unwrap().1.parse().unwrap())
            .collect();
        let fragment = &html[offsets[2]..offsets[3]];
        assert!(fragment.starts_with("<div") && fragment.ends_with("</div>"));
        let img = fragment.find("data:image/png;base64,iVBOR").unwrap();
        assert!(fragment.find("一&lt;test&gt;&amp;").unwrap() < img);
        assert!(fragment.find("二").unwrap() > img);
        assert_eq!(offsets[1] + 1, html.len());
    }

    #[cfg(unix)]
    #[test]
    fn image_only_merge_delivers_all_images_but_single_paste_stays_native() {
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]));
        let item = Item::from_content(1, &Content::Image(image));
        let part = Part::entry(&item);
        assert!(matches!(
            Batch::one(part.clone()).payload().unwrap(),
            Payload::Native(Content::Image(_))
        ));
        let out = merge(vec![part.clone(), part]).unwrap();
        let Payload::Html(html, None) = out.payload().unwrap() else {
            panic!("expected all images in one rich selection")
        };
        assert_eq!(html.matches("data:image/png;base64,").count(), 2);
    }
}
