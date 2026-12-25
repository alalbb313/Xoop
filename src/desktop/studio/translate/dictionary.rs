//! Word lookup is opt-in. The selected word, never its sentence or
//! conversation history, is the complete lookup request.
use super::*;

pub(super) struct Lookup {
    pub row: usize,
    pub index: usize,
    word: String,
    stop: Arc<AtomicBool>,
    recv: Option<Receiver<Result<online::Dictionary>>>,
    entry: Option<online::Dictionary>,
    error: Option<&'static str>,
}

impl Drop for Lookup {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Lookup {
    pub fn new(row: usize, index: usize, word: String, wake: cpui::Waker) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let mut lookup = Self {
            row,
            index,
            word: word.clone(),
            stop: stop.clone(),
            recv: None,
            entry: None,
            error: None,
        };
        if online::missing_credentials(1) {
            lookup.error = Some("请先配置有道翻译");
            return lookup;
        }
        let (send, recv) = mpsc::channel();
        if thread::Builder::new()
            .name("Xoop dictionary".into())
            .spawn(move || {
                let result = online::dictionary(&word, &stop);
                if send.send(result).is_ok() {
                    wake.wake();
                }
            })
            .is_ok()
        {
            lookup.recv = Some(recv);
        } else {
            lookup.error = Some("翻译服务不可用");
        }
        lookup
    }
    pub fn poll(&mut self) {
        if let Some(rx) = &self.recv {
            match rx.try_recv() {
                Ok(Ok(entry)) => self.entry = Some(entry),
                Err(mpsc::TryRecvError::Empty) => return,
                _ => self.error = Some("暂无释义"),
            }
            self.recv = None;
        }
    }
    pub fn card(&self, ui: &mut Ui<'_>) -> bool {
        let mut close = false;
        ui.column()
            .w_fill()
            .p(10)
            .gap(4)
            .rounded(6)
            .bg_surface()
            .bordered()
            .children(|ui| {
                ui.row().w_fill().items_center().gap(4).children(|ui| {
                    let word = self
                        .entry
                        .as_ref()
                        .map_or(self.word.as_str(), |v| v.word.as_str());
                    ui.text(word).w_fill().truncate().text_size(16);
                    close = ui.button("×").ghost().small().tooltip(tr("关闭")).clicked();
                });
                if self.recv.is_some() {
                    ui.row().items_center().gap(6).children(|ui| {
                        ui.spinner().size(14);
                        ui.text(tr("正在查词…")).text_sm();
                    });
                }
                if let Some(error) = self.error {
                    ui.text(tr(error)).muted().text_sm();
                }
                let Some(v) = &self.entry else {
                    return;
                };
                let pronunciations = [("英", &v.uk), ("美", &v.us)]
                    .into_iter()
                    .filter(|(_, s)| !s.is_empty())
                    .map(|(dialect, ipa)| format!("{}  /{}/", tr(dialect), ipa.trim_matches('/')))
                    .collect::<Vec<_>>()
                    .join("    ");
                if !pronunciations.is_empty() {
                    ui.text(pronunciations).selectable().text_sm().muted();
                }
                if !v.tags.is_empty() {
                    ui.text(v.tags.join(" · ")).text_sm().muted();
                }
                for s in &v.meanings {
                    ui.text(s).selectable().text_size(13).line_height(19);
                }
                for s in &v.forms {
                    ui.text(s).selectable().text_sm().muted();
                }
                for (s, t) in &v.examples {
                    ui.column()
                        .w_fill()
                        .rounded(6)
                        .bg_muted()
                        .p(6)
                        .gap(2)
                        .children(|ui| {
                            ui.text(s).selectable().text_sm();
                            if !t.is_empty() {
                                ui.text(t).selectable().text_sm().muted();
                            }
                        });
                }
            });
        close
    }
}

fn spans<'a>(text: &'a str, mut emit: impl FnMut(usize, &'a str, bool)) {
    let is_word = |c: char| c.is_ascii_alphabetic() || matches!(c, '-' | '\'' | '’');
    let mut start = 0;
    let mut word = false;
    for (i, c) in text.char_indices() {
        if is_word(c) != word {
            if start < i {
                emit(start, &text[start..i], word);
            }
            word = !word;
            start = i;
        }
    }
    if start < text.len() {
        emit(start, &text[start..], word);
    }
}

pub(super) fn answer(
    ui: &mut Ui<'_>,
    text: &str,
    active: Option<usize>,
) -> Option<(usize, String)> {
    let theme = ui.theme();
    let mut words = Vec::new();
    let key = ui
        .rich_text(|t| {
            spans(text, |i, part, word| {
                if word && part.len() <= 96 && part.bytes().any(|b| b.is_ascii_alphabetic()) {
                    let run = t.link(part, i);
                    if Some(i) == active {
                        run.text_color(theme.accent_foreground).bg(theme.accent);
                    } else {
                        run.text_color(theme.foreground);
                    }
                    words.push((i, part));
                } else {
                    t.text(part);
                }
            });
        })
        .selectable()
        .text_size(13)
        .line_height(19)
        .clicked_key()?;
    words
        .into_iter()
        .find(|(i, _)| *i == key)
        .map(|(i, s)| (i, s.to_owned()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn word_ranges_preserve_whitespace_and_apostrophes() {
        let mut recovered = String::new();
        let mut selected = Vec::new();
        super::spans("看  don’t re-enter\n123", |i, t, word| {
            assert_eq!(i, recovered.len());
            recovered.push_str(t);
            if word {
                selected.push(t.to_owned());
            }
        });
        assert_eq!(selected, ["don’t", "re-enter"]);
        assert_eq!(recovered, "看  don’t re-enter\n123");
    }
}
