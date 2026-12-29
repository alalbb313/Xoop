//! Recover visual lines and soft wraps for translation only. The OCR editor
//! and its original region order stay untouched. All distances are physical.
use cpui::Rect;
use std::ops::Range;

struct Row {
    source: Range<usize>,
    area: Option<Rect>,
    text: String,
    ink: f32,
}

struct Paragraph {
    rows: Vec<Range<usize>>,
    text: String,
}

pub struct Flow(Vec<Paragraph>);

pub struct Placement<'a> {
    pub rows: Vec<Range<usize>>,
    pub text: &'a str,
}

fn cjk(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af | 0xff00..=0xffef | 0x20000..=0x323af)
}

fn append(dst: &mut String, next: &str) {
    if let (Some(a), Some(b)) = (dst.chars().next_back(), next.chars().next()) {
        if a == '-'
            && b.is_ascii_lowercase()
            && dst
                .chars()
                .rev()
                .nth(1)
                .is_some_and(|c| c.is_ascii_lowercase())
        {
            dst.pop();
        } else if !cjk(a) && !cjk(b) {
            dst.push(' ');
        }
    }
    dst.push_str(next);
}

pub(in crate::desktop::studio) fn item(text: &str) -> bool {
    if text.starts_with(['•', '·', '●', '○', '▪', '◦', '※', '◆', '◇', '■', '□'])
        || text.starts_with("- ")
        || text.starts_with("* ")
    {
        return true;
    }
    let digits = text.strip_prefix(['(', '（']).unwrap_or(text);
    let len = digits.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&len) {
        return false;
    }
    let mut tail = digits[len..].chars();
    let Some(c) = tail.next() else { return false };
    if digits.len() != text.len() {
        return matches!(c, ')' | '）');
    }
    c == '、' || (")）.．:：".contains(c) && tail.next().is_none_or(char::is_whitespace))
}

fn closes(text: &str) -> bool {
    text.trim_end_matches(|c: char| c.is_whitespace() || "\"')]}”’）】》".contains(c))
        .ends_with(['.', '!', '?', ';', ':', '。', '！', '？', '；', '：'])
}

fn label(row: &Row, r: Rect) -> bool {
    r.w <= 6. * r.h
        && row.text.encode_utf16().count() <= 12
        && !row.text.contains(char::is_whitespace)
        && !closes(&row.text)
}

impl Row {
    fn merge(&mut self, next: &Self) -> bool {
        let (Some(a), Some(b)) = (self.area, next.area) else {
            return false;
        };
        let h = a.h.min(b.h);
        let gap = b.x - a.right();
        if self.text.is_empty()
            || next.text.is_empty()
            || a.h > 1.8 * a.w
            || b.h > 1.8 * b.w
            || a.bottom().min(b.bottom()) - a.y.max(b.y) < 0.5 * h
            || gap < -0.3 * h
            || gap > (0.4 * h).max(2.5)
            || item(&next.text)
        {
            return false;
        }
        let top = a.y.min(b.y);
        self.area = Some(Rect::new(
            a.x,
            top,
            b.right().max(a.right()) - a.x,
            a.bottom().max(b.bottom()) - top,
        ));
        self.source.end = next.source.end;
        self.ink = self.ink.max(next.ink);
        append(&mut self.text, &next.text);
        true
    }

    fn continues(&self, first: &Self, prev: &Self, column: f32, step: f32) -> bool {
        let (Some(head), Some(a), Some(b)) = (first.area, prev.area, self.area) else {
            return false;
        };
        let h = a.h.min(b.h).max(1.);
        let gap = b.y - a.bottom();
        let list = item(&first.text);
        let paragraph_gap = (0.75 * h).max(step.min(0.4 * h) + 0.5 * h);
        let overlap = a.right().min(b.right()) - a.x.max(b.x);
        if prev.text.is_empty()
            || self.text.is_empty()
            || item(&self.text)
            || a.h > 1.8 * a.w
            || b.h > 1.8 * b.w
            || gap < -0.25 * h
            || gap > 1.2 * h
            || (head.x - b.x).abs() > h * if list { 3. } else { 1. }
            || b.x < a.x - h
            || overlap <= 0.
            || a.h.max(b.h) > h * 1.35 && (gap > paragraph_gap || a.w <= b.w * 0.6)
        {
            return false;
        }
        let capital = self
            .text
            .trim_start_matches(['"', '\'', '(', '[', '{', '“', '‘', ' ', '\t'])
            .starts_with(|c: char| c.is_ascii_uppercase());
        if list {
            return b.x >= a.x + 0.4 * h || (!capital && !closes(&prev.text));
        }
        if label(prev, a) || label(self, b) {
            return false;
        }
        let offset = b.x - column;
        let indented = (0.6 * h..=2.4 * h).contains(&offset);
        let aligned = offset.abs() <= 0.85 * h || indented;
        let short = a.w <= b.w * 0.8;
        let shared = overlap / a.w.min(b.w).max(1.);
        // Typeset paragraphs often wrap on a full-width sentence ending.
        // Start afresh only for a short last line, a new indent, or a
        // separate language block (e.g. a bilingual instruction card).
        if short && a.x <= column + 0.5 * h && indented && shared >= 0.4
            || closes(&prev.text)
                && (short || indented || prev.text.chars().any(cjk) != self.text.chars().any(cjk))
        {
            return false;
        }
        gap <= paragraph_gap
            || !(capital && aligned || short && b.x <= a.x + 0.4 * h && shared >= 0.45)
    }
}

// Use tight gaps as the normal line spacing. Widely spaced paragraphs and
// adjacent columns must not inflate the threshold for detecting a new one.
fn line_step(lines: &[Row]) -> f32 {
    let (mut tight, mut gaps) = (Vec::new(), Vec::new());
    for pair in lines.windows(2) {
        let (Some(a), Some(b)) = (pair[0].area, pair[1].area) else {
            continue;
        };
        let h = a.h.min(b.h).max(1.);
        if a.bottom().min(b.bottom()) - a.y.max(b.y) > 0.25 * h {
            continue;
        }
        let gap = (b.y - a.bottom()).max(0.);
        gaps.push(gap);
        if gap <= 0.65 * h {
            tight.push(gap);
        }
    }
    if tight.is_empty() {
        gaps.sort_unstable_by(f32::total_cmp);
        gaps.get(gaps.len() / 4).copied().unwrap_or(0.)
    } else {
        let mid = tight.len() / 2;
        *tight.select_nth_unstable_by(mid, f32::total_cmp).1
    }
}

impl Paragraph {
    fn from_lines(lines: &[Row]) -> Self {
        let mut text = String::new();
        let mut rows = Vec::with_capacity(lines.len());
        for line in lines {
            append(&mut text, &line.text);
            rows.push(line.source.clone());
        }
        Self { rows, text }
    }
}

impl Flow {
    #[cfg(test)]
    pub fn new<'a>(input: impl IntoIterator<Item = (&'a str, Option<Rect>)>) -> Self {
        Self::with_ink(input.into_iter().map(|(text, area)| (text, area, 0.)))
    }

    pub fn with_ink<'a>(data: impl IntoIterator<Item = (&'a str, Option<Rect>, f32)>) -> Self {
        let mut lines: Vec<Row> = Vec::new();
        for (i, (text, area, ink)) in data.into_iter().enumerate() {
            let row = Row {
                source: i..i + 1,
                area,
                text: text.trim().to_owned(),
                ink,
            };
            if !lines.last_mut().is_some_and(|line| line.merge(&row)) {
                lines.push(row);
            }
        }
        let step = line_step(&lines);
        let mut inks = Vec::new();
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        for row in &lines {
            if let Some(r) = row.area {
                left = left.min(r.x);
                right = right.max(r.right());
                inks.push(row.ink);
            }
        }
        let quartile = inks.len() / 4;
        let body = if inks.is_empty() {
            0.
        } else {
            *inks.select_nth_unstable_by(quartile, f32::total_cmp).1
        };
        let mut paragraphs = Vec::new();
        let mut start = 0;
        let mut columns = Vec::<f32>::new();
        while start < lines.len() {
            let first = &lines[start];
            let mut end = start + 1;
            columns.clear();
            let mut column = first.area.map_or(0., |r| r.x);
            while end < lines.len() && lines[end].continues(first, &lines[end - 1], column, step) {
                if let Some(r) = lines[end].area {
                    let i = columns.partition_point(|x| *x <= r.x);
                    columns.insert(i, r.x);
                    column = columns[columns.len() / 2];
                }
                end += 1;
            }
            // Only the original paragraph head can be a heading. Re-testing
            // the newly exposed line would split a long paragraph repeatedly.
            if end > start + 1
                && body >= 3.
                && first.ink >= 1.35 * body
                && first
                    .area
                    .is_some_and(|r| r.w <= 0.7 * (right - left).max(1.))
            {
                paragraphs.push(Paragraph::from_lines(&lines[start..start + 1]));
                start += 1;
            }
            paragraphs.push(Paragraph::from_lines(&lines[start..end]));
            start = end;
        }
        Self(paragraphs)
    }

    pub fn source_ranges(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.0
            .iter()
            .filter_map(|p| Some(p.rows.first()?.start..p.rows.last()?.end))
    }

    pub fn input(&self) -> String {
        self.0
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    // The renderer needs every original row together with the complete
    // translated paragraph to choose a single size and fit by glyph widths.
    pub fn paragraphs<'a>(&self, translated: &'a str) -> Option<Vec<Placement<'a>>> {
        let mut parts = translated.split('\n');
        let mut placements = Vec::with_capacity(self.0.len());
        for p in &self.0 {
            // Preserve leading/trailing whitespace when rejoining wrapped
            // fragments for Copy. Strip only the CR of a CRLF separator.
            let line = parts.next()?;
            let text = line.strip_suffix('\r').unwrap_or(line);
            if text.trim().is_empty() && !p.text.is_empty() {
                return None;
            }
            placements.push(Placement {
                rows: p.rows.clone(),
                text,
            });
        }
        parts.next().is_none().then_some(placements)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(lines: &[(&str, f32, f32, f32)]) -> Flow {
        Flow::new(
            lines
                .iter()
                .map(|&(s, x, y, w)| (s, Some(Rect::new(x, y, w, 20.)))),
        )
    }

    #[test]
    fn merge_fragments_and_hyphenated_soft_wraps_before_translation() {
        let flow = layout(&[
            ("Read this", 0., 0., 94.),
            ("informa-", 100., 1., 95.),
            ("tion carefully.", 0., 28., 170.),
            ("请先仔细阅读", 0., 56., 145.),
            ("使用说明。", 0., 85., 108.),
        ]);
        assert_eq!(
            flow.input(),
            "Read this information carefully.\n请先仔细阅读使用说明。"
        );
        let paragraphs = flow
            .paragraphs("请仔细阅读这些信息。\nRead the instructions carefully.")
            .unwrap();
        assert_eq!(paragraphs.len(), 2);
        assert_eq!(paragraphs[0].rows, [0..2, 2..3]);
        assert_eq!(paragraphs[1].rows, [3..4, 4..5]);
        assert_eq!(paragraphs[0].text, "请仔细阅读这些信息。");
        assert_eq!(paragraphs[1].text, "Read the instructions carefully.");
    }

    #[test]
    fn a_sentence_ending_at_the_column_edge_does_not_split_a_continuation() {
        let flow = layout(&[
            ("这里是第一行内容。", 0., 0., 200.),
            ("这里是同一段的下一句。", 0., 26., 195.),
            ("下一段另起一行。", 16., 52., 190.),
        ]);
        assert_eq!(
            flow.input(),
            "这里是第一行内容。这里是同一段的下一句。\n下一段另起一行。"
        );
    }

    #[test]
    fn paragraph_placement_preserves_spaces_and_rejects_empty_results() {
        let flow = layout(&[("Read", 0., 0., 80.)]);
        assert_eq!(flow.paragraphs("  文字  \r").unwrap()[0].text, "  文字  ");
        assert!(flow.paragraphs("   ").is_none());
    }

    #[test]
    fn headings_controls_columns_and_list_boundaries_stay_distinct() {
        let lines = [
            ("Project updates", 0., 0., 160.),
            ("The release will be available", 0., 30., 300.),
            ("this Friday.", 0., 59., 116.),
            ("1) Read the full announcement", 0., 85., 300.),
            ("and confirm.", 28., 115., 134.),
            ("2) Install", 0., 141., 98.),
            ("Enter choice:", 0., 167., 130.),
            ("Settings", 0., 220., 80.),
            ("F1", 205., 220., 30.),
            ("OK", 205., 246., 34.),
        ];
        let flow = Flow::with_ink(lines.into_iter().map(|(s, x, y, w)| {
            (
                s,
                Some(Rect::new(x, y, w, 20.)),
                if y == 0. { 18. } else { 12. },
            )
        }));
        assert_eq!(
            flow.input(),
            "Project updates\nThe release will be available this Friday.\n1) Read the full announcement and confirm.\n2) Install\nEnter choice:\nSettings\nF1\nOK"
        );
        assert!(!item("12:30"));
        assert!(item("（2）第二条"));
    }

    #[test]
    fn only_a_short_original_paragraph_head_can_split_by_ink() {
        let flow = Flow::with_ink([
            ("Release notes", Some(Rect::new(0., 0., 162., 22.)), 20.),
            (
                "Important changes",
                Some(Rect::new(0., 26., 165., 22.)),
                19.,
            ),
            (
                "are described in detail here.",
                Some(Rect::new(0., 52., 300., 22.)),
                13.,
            ),
        ]);
        assert_eq!(
            flow.input(),
            "Release notes\nImportant changes are described in detail here."
        );
        let output = flow.paragraphs("发行说明\n详见表格   2。").unwrap();
        assert_eq!(output[1].rows, [1..2, 2..3]);
        assert_eq!(output[1].text, "详见表格   2。");
    }

    #[test]
    fn paragraph_break_uses_the_documents_normal_line_spacing() {
        // A 16 px gap is ordinary in the first sample, but distinct from
        // the closely spaced lines in the second.
        let group = |gap: f32| {
            layout(&[
                ("A sentence spanning", 0., 0., 240.),
                ("a pair of lines", 0., 20. + gap, 240.),
                ("Another line.", 0., 56. + gap, 240.),
            ])
        };
        assert_eq!(
            group(11.).input(),
            "A sentence spanning a pair of lines Another line."
        );
        assert_eq!(
            group(3.).input(),
            "A sentence spanning a pair of lines\nAnother line."
        );
    }

    #[test]
    fn no_layout_means_no_guessing_or_partial_results() {
        let flow = Flow::new([("An unfinished phrase", None), ("separate cell", None)].into_iter());
        assert_eq!(flow.input(), "An unfinished phrase\nseparate cell");
        assert!(flow.paragraphs("one").is_none());
        assert!(flow.paragraphs("one\ntwo\nthree").is_none());
        assert!(flow.paragraphs("one\n").is_none());
    }
}
