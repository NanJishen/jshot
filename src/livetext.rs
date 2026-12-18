//! "Live text": recognized lines laid over the image they came from, so words can be selected
//! and copied right where they appear. This module is the geometry and the selection logic; it
//! knows nothing about windows or drawing.

/// How a character is grouped when a word is selected by double-clicking.
#[derive(PartialEq, Eq)]
enum Class {
    Word,
    Cjk,
    Other,
}

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x2FFF | 0x3000..=0x303F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
}

fn class(c: char) -> Class {
    if is_cjk(c) {
        Class::Cjk
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Other
    }
}

/// One recognized line, in the coordinates of the image it was read from.
#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    /// Left, top, right, bottom.
    pub rect: [f32; 4],
    pub chars: Vec<char>,
    /// `chars.len() + 1` increasing x positions: the edge in front of each character, then the end.
    pub edges: Vec<f32>,
    /// Lines that share a `row` sit on one visual row (a line the detector split in pieces).
    pub row: usize,
}

impl TextLine {
    /// Build a line from its text and the x position of each character's middle.
    pub fn from_centers(rect: [f32; 4], text: &str, centers: &[f32], row: usize) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let mut edges = Vec::with_capacity(chars.len() + 1);
        edges.push(rect[0]);
        for pair in centers.windows(2).take(chars.len().saturating_sub(1)) {
            edges.push((pair[0] + pair[1]) / 2.);
        }
        edges.push(rect[2]);
        Self::finish(rect, chars, edges, row)
    }

    /// Make the edges non-decreasing and inside the box, and the right length.
    pub fn finish(rect: [f32; 4], chars: Vec<char>, mut edges: Vec<f32>, row: usize) -> Self {
        edges.resize(chars.len() + 1, rect[2]);
        let mut previous = rect[0];
        for edge in &mut edges {
            *edge = edge.clamp(rect[0], rect[2]).max(previous);
            previous = *edge;
        }
        Self {
            rect,
            chars,
            edges,
            row,
        }
    }

    fn height(&self) -> f32 {
        self.rect[3] - self.rect[1]
    }
}

/// A position between two characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Caret {
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    lines: Vec<TextLine>,
}

impl Layer {
    pub fn new(lines: Vec<TextLine>) -> Self {
        Self { lines }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The recognized lines, in reading order.
    pub fn lines(&self) -> &[TextLine] {
        &self.lines
    }

    /// Move everything, e.g. from the coordinates of a cropped image to those of the screen.
    pub fn shift(&mut self, dx: f32, dy: f32) {
        for line in &mut self.lines {
            line.rect = [
                line.rect[0] + dx,
                line.rect[1] + dy,
                line.rect[2] + dx,
                line.rect[3] + dy,
            ];
            for edge in &mut line.edges {
                *edge += dx;
            }
        }
    }

    /// The boxes of all lines.
    pub fn boxes(&self) -> Vec<[f32; 4]> {
        self.lines.iter().map(|line| line.rect).collect()
    }

    /// Whether `(x, y)` is on a line, allowing `margin` pixels around it.
    pub fn is_over_text(&self, x: f32, y: f32, margin: f32) -> bool {
        self.lines.iter().any(|line| {
            x >= line.rect[0] - margin
                && x <= line.rect[2] + margin
                && y >= line.rect[1] - margin
                && y <= line.rect[3] + margin
        })
    }

    /// The caret nearest to `(x, y)`: the closest line (one containing `y` first), then the
    /// closest gap between characters.
    pub fn caret_at(&self, x: f32, y: f32) -> Option<Caret> {
        let distance = |value: f32, low: f32, high: f32| {
            if value < low {
                low - value
            } else if value > high {
                value - high
            } else {
                0.
            }
        };
        let (line, _) = self.lines.iter().enumerate().min_by(|(_, a), (_, b)| {
            let key = |l: &TextLine| {
                (
                    distance(y, l.rect[1], l.rect[3]),
                    distance(x, l.rect[0], l.rect[2]),
                )
            };
            let (ka, kb) = (key(a), key(b));
            ka.0.total_cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
        })?;
        let edges = &self.lines[line].edges;
        let column = (0..edges.len())
            .min_by(|&a, &b| (edges[a] - x).abs().total_cmp(&(edges[b] - x).abs()))
            .unwrap_or(0);
        Some(Caret { line, column })
    }

    /// The word around `(x, y)`: a run of letters and digits, a run of Chinese/Japanese
    /// characters, or a single other character.
    pub fn word_at(&self, x: f32, y: f32) -> Option<(Caret, Caret)> {
        let caret = self.caret_at(x, y)?;
        let line = &self.lines[caret.line];
        if line.chars.is_empty() {
            return None;
        }
        // The caret sits between characters; pick the character under the pointer.
        let index = (0..line.chars.len())
            .find(|&i| x >= line.edges[i] && x < line.edges[i + 1])
            .unwrap_or_else(|| caret.column.min(line.chars.len() - 1));
        let kind = class(line.chars[index]);
        let (mut start, mut end) = (index, index + 1);
        if kind != Class::Other {
            while start > 0 && class(line.chars[start - 1]) == kind {
                start -= 1;
            }
            while end < line.chars.len() && class(line.chars[end]) == kind {
                end += 1;
            }
        }
        Some((
            Caret {
                line: caret.line,
                column: start,
            },
            Caret {
                line: caret.line,
                column: end,
            },
        ))
    }

    /// The span covering all the text.
    pub fn everything(&self) -> Option<(Caret, Caret)> {
        let last = self.lines.len().checked_sub(1)?;
        Some((
            Caret { line: 0, column: 0 },
            Caret {
                line: last,
                column: self.lines[last].chars.len(),
            },
        ))
    }

    /// The text between two carets (in either order). Lines come out on separate rows of text
    /// unless they share a visual row, in which case a wide gap becomes a space.
    pub fn text(&self, a: Caret, b: Caret) -> String {
        let (from, to) = if a <= b { (a, b) } else { (b, a) };
        let mut out = String::new();
        for index in from.line..=to.line.min(self.lines.len().saturating_sub(1)) {
            let line = &self.lines[index];
            let start = if index == from.line { from.column } else { 0 };
            let end = if index == to.line {
                to.column
            } else {
                line.chars.len()
            };
            if index > from.line {
                let before = &self.lines[index - 1];
                if before.row == line.row {
                    let gap = line.rect[0] - before.rect[2];
                    if gap > 0.5 * before.height().max(line.height()) {
                        out.push(' ');
                    }
                } else {
                    out.push('\n');
                }
            }
            out.extend(line.chars[start.min(line.chars.len())..end.min(line.chars.len())].iter());
        }
        out
    }

    pub fn all_text(&self) -> String {
        self.everything()
            .map(|(a, b)| self.text(a, b))
            .unwrap_or_default()
    }

    /// One highlight box per line touched by the span.
    pub fn highlights(&self, a: Caret, b: Caret) -> Vec<[f32; 4]> {
        let (from, to) = if a <= b { (a, b) } else { (b, a) };
        let mut boxes = Vec::new();
        for (index, line) in self
            .lines
            .iter()
            .enumerate()
            .skip(from.line)
            .take(to.line + 1 - from.line)
        {
            let start = if index == from.line { from.column } else { 0 };
            let end = if index == to.line {
                to.column
            } else {
                line.chars.len()
            };
            if start < end && end <= line.chars.len() {
                boxes.push([
                    line.edges[start],
                    line.rect[1],
                    line.edges[end],
                    line.rect[3],
                ]);
            }
        }
        boxes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // "Hello world" in one 10-px-per-character line, then "你好 世界" on a second row.
    fn sample() -> Layer {
        let line = |x0: f32, y0: f32, text: &str, row: usize| {
            let chars: Vec<char> = text.chars().collect();
            let centers: Vec<f32> = (0..chars.len()).map(|i| x0 + 10. * i as f32 + 5.).collect();
            TextLine::from_centers(
                [x0, y0, x0 + 10. * chars.len() as f32, y0 + 20.],
                text,
                &centers,
                row,
            )
        };
        Layer::new(vec![
            line(10., 10., "Hello world", 0),
            line(10., 50., "你好 世界", 1),
        ])
    }

    #[test]
    fn edges_follow_the_character_centers() {
        let layer = sample();
        let first = &layer.lines[0];
        assert_eq!(first.edges.len(), first.chars.len() + 1);
        assert_eq!(first.edges[0], 10.);
        assert_eq!(first.edges[1], 20.);
        assert_eq!(*first.edges.last().unwrap(), 120.);
    }

    #[test]
    fn dragging_selects_text_across_lines() {
        let layer = sample();
        let start = layer.caret_at(32., 18.).unwrap();
        assert_eq!(start, Caret { line: 0, column: 2 });
        let end = layer.caret_at(34., 58.).unwrap();
        assert_eq!(end, Caret { line: 1, column: 2 });
        assert_eq!(layer.text(start, end), "llo world\n你好");
        // Order does not matter.
        assert_eq!(layer.text(end, start), "llo world\n你好");
        assert_eq!(layer.text(start, start), "");
    }

    #[test]
    fn a_point_beyond_the_text_snaps_to_the_nearest_line_and_end() {
        let layer = sample();
        assert_eq!(
            layer.caret_at(500., 15.),
            Some(Caret {
                line: 0,
                column: 11
            })
        );
        assert_eq!(layer.caret_at(0., 200.), Some(Caret { line: 1, column: 0 }));
        assert!(Layer::default().caret_at(1., 1.).is_none());
    }

    #[test]
    fn double_click_selects_a_word_a_run_of_chinese_or_a_single_mark() {
        let layer = sample();
        let (a, b) = layer.word_at(75., 18.).unwrap();
        assert_eq!(layer.text(a, b), "world");
        let (a, b) = layer.word_at(13., 18.).unwrap();
        assert_eq!(layer.text(a, b), "Hello");
        let (a, b) = layer.word_at(25., 58.).unwrap();
        assert_eq!(layer.text(a, b), "你好");
        let (a, b) = layer.word_at(35., 58.).unwrap();
        assert_eq!(layer.text(a, b), " ");
    }

    #[test]
    fn select_all_and_highlights_cover_each_line() {
        let layer = sample();
        assert_eq!(layer.all_text(), "Hello world\n你好 世界");
        let (a, b) = layer.everything().unwrap();
        let boxes = layer.highlights(a, b);
        assert_eq!(boxes, vec![[10., 10., 120., 30.], [10., 50., 60., 70.]]);
        let partial = layer.highlights(
            Caret { line: 0, column: 6 },
            Caret {
                line: 0,
                column: 11,
            },
        );
        assert_eq!(partial, vec![[70., 10., 120., 30.]]);
    }

    #[test]
    fn pieces_of_one_row_join_with_a_space_only_across_a_wide_gap() {
        let piece = |x0: f32, x1: f32, text: &str| {
            let n = text.chars().count();
            let centers: Vec<f32> = (0..n)
                .map(|i| x0 + (x1 - x0) * (i as f32 + 0.5) / n as f32)
                .collect();
            TextLine::from_centers([x0, 10., x1, 30.], text, &centers, 0)
        };
        let layer = Layer::new(vec![
            piece(10., 60., "Hello"),
            piece(80., 130., "there"),
            piece(132., 160., "你好"),
        ]);
        assert_eq!(layer.all_text(), "Hello there你好");
    }

    #[test]
    fn shifting_moves_boxes_and_edges_together() {
        let mut layer = sample();
        layer.shift(100., 5.);
        assert_eq!(layer.lines[0].rect, [110., 15., 220., 35.]);
        assert_eq!(layer.lines[0].edges[1], 120.);
        assert!(layer.is_over_text(150., 20., 0.));
        assert!(!layer.is_over_text(150., 100., 4.));
    }
}
