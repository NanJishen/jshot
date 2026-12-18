//! Getting an image ready for Windows' own OCR, and combining the results of several of its
//! language engines.
//!
//! `Windows.Media.Ocr` drops characters in three common situations: small text (it reads best at
//! roughly 20 pixels tall), text that touches the edge of the image (a tight selection), and light
//! text on a dark background. It also knows one language per engine, so a Chinese engine misses
//! nothing on Chinese text but an English one misses all of it. `prepare` deals with the first
//! three, `merge` with the last.

use crate::livetext::{is_cjk, TextLine};

/// Blank margin added on every side, in pixels of the prepared image.
const PAD: usize = 12;
/// Text is enlarged by this factor when the result still fits the engine's size limit.
const UPSCALE: usize = 2;
/// Images whose average brightness is below this (0..1) are inverted.
const DARK: f32 = 0.38;

/// An image ready for the engine, and how to map its coordinates back to the original.
pub struct Prepared {
    pub pixels: Vec<u8>,
    pub width: usize,
    pub height: usize,
    scale: usize,
    pad: usize,
    original: (usize, usize),
}

/// Enlarge, pad and (if dark) invert a BGRA image so that every dimension stays within `limit`.
pub fn prepare(bgra: &[u8], width: usize, height: usize, limit: usize) -> Prepared {
    let fits = |scale: usize, pad: usize| {
        width * scale + 2 * pad <= limit && height * scale + 2 * pad <= limit
    };
    let (scale, pad) = [(UPSCALE, PAD), (1, PAD), (1, 0)]
        .into_iter()
        .find(|&(scale, pad)| fits(scale, pad))
        .unwrap_or((1, 0));
    let (out_width, out_height) = (width * scale + 2 * pad, height * scale + 2 * pad);

    let mut brightness = 0u64;
    for pixel in bgra.as_chunks::<4>().0 {
        brightness +=
            (u64::from(pixel[2]) * 299 + u64::from(pixel[1]) * 587 + u64::from(pixel[0]) * 114)
                / 1000;
    }
    let mean = brightness as f32 / (width * height).max(1) as f32 / 255.;
    let invert = mean < DARK;

    // Bilinear sampling with the source coordinate clamped, so the margin repeats the edge.
    let axis = |count: usize, out: usize| -> Vec<(usize, usize, f32)> {
        (0..out)
            .map(|i| {
                let source = ((i as f32 - pad as f32 + 0.5) / scale as f32 - 0.5)
                    .clamp(0., (count - 1) as f32);
                let low = source.floor() as usize;
                (low, (low + 1).min(count - 1), source - low as f32)
            })
            .collect()
    };
    let (columns, rows) = (axis(width, out_width), axis(height, out_height));
    let mut pixels = Vec::with_capacity(out_width * out_height * 4);
    for &(y0, y1, fy) in &rows {
        for &(x0, x1, fx) in &columns {
            let at =
                |x: usize, y: usize, channel: usize| f32::from(bgra[(y * width + x) * 4 + channel]);
            for channel in 0..3 {
                let top = at(x0, y0, channel) * (1. - fx) + at(x1, y0, channel) * fx;
                let bottom = at(x0, y1, channel) * (1. - fx) + at(x1, y1, channel) * fx;
                let value = (top * (1. - fy) + bottom * fy).round() as u8;
                pixels.push(if invert { 255 - value } else { value });
            }
            pixels.push(255);
        }
    }
    Prepared {
        pixels,
        width: out_width,
        height: out_height,
        scale,
        pad,
        original: (width, height),
    }
}

impl Prepared {
    /// Move a line found in the prepared image back into the coordinates of the original.
    pub fn restore(&self, mut line: TextLine) -> TextLine {
        let (width, height) = (self.original.0 as f32, self.original.1 as f32);
        let (scale, pad) = (self.scale as f32, self.pad as f32);
        let x = |value: f32| ((value - pad) / scale).clamp(0., width);
        let y = |value: f32| ((value - pad) / scale).clamp(0., height);
        line.rect = [
            x(line.rect[0]),
            y(line.rect[1]),
            x(line.rect[2]),
            y(line.rect[3]),
        ];
        for edge in &mut line.edges {
            *edge = x(*edge);
        }
        line
    }
}

/// How much real text a line holds (letters, digits and Chinese/Japanese characters).
fn score(line: &TextLine) -> usize {
    line.chars
        .iter()
        .filter(|&&c| c.is_alphanumeric() || is_cjk(c))
        .count()
}

fn area(rect: [f32; 4]) -> f32 {
    (rect[2] - rect[0]).max(0.) * (rect[3] - rect[1]).max(0.)
}

/// Whether two lines cover mostly the same place.
fn same_place(a: &TextLine, b: &TextLine) -> bool {
    let overlap = area([
        a.rect[0].max(b.rect[0]),
        a.rect[1].max(b.rect[1]),
        a.rect[2].min(b.rect[2]),
        a.rect[3].min(b.rect[3]),
    ]);
    overlap > 0.5 * area(a.rect).min(area(b.rect))
}

/// Combine what several engines read from the same image. Where two engines found text in the
/// same place the one that read more characters wins (the first on a tie), and the lines come out
/// in reading order: top to bottom, left to right within a row.
pub fn merge(results: Vec<Vec<TextLine>>) -> Vec<TextLine> {
    let mut accepted: Vec<TextLine> = Vec::new();
    for line in results.into_iter().flatten() {
        match accepted.iter().position(|known| same_place(known, &line)) {
            Some(index) if score(&line) > score(&accepted[index]) => accepted[index] = line,
            Some(_) => {}
            None => accepted.push(line),
        }
    }
    let middle = |line: &TextLine| (line.rect[1] + line.rect[3]) / 2.;
    accepted.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    // Lines whose middles are within half a line height of the row's first line share the row.
    let mut ordered: Vec<TextLine> = Vec::with_capacity(accepted.len());
    let mut start = 0;
    while start < accepted.len() {
        let (anchor, height) = (
            middle(&accepted[start]),
            (accepted[start].rect[3] - accepted[start].rect[1]).max(1.),
        );
        let mut end = start + 1;
        while end < accepted.len() && middle(&accepted[end]) - anchor < height / 2. {
            end += 1;
        }
        let mut row: Vec<TextLine> = accepted[start..end].to_vec();
        row.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
        ordered.extend(row);
        start = end;
    }
    for (index, line) in ordered.iter_mut().enumerate() {
        line.row = index;
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(width: usize, height: usize, bgr: [u8; 3]) -> Vec<u8> {
        std::iter::repeat_n([bgr[0], bgr[1], bgr[2], 255], width * height)
            .flatten()
            .collect()
    }

    fn line(rect: [f32; 4], text: &str, row: usize) -> TextLine {
        let chars: Vec<char> = text.chars().collect();
        let n = chars.len().max(1) as f32;
        let edges = (0..=chars.len())
            .map(|i| rect[0] + (rect[2] - rect[0]) * i as f32 / n)
            .collect();
        TextLine::finish(rect, chars, edges, row)
    }

    #[test]
    fn small_images_are_enlarged_and_padded_and_coordinates_come_back() {
        let image = solid(40, 20, [240, 240, 240]);
        let prepared = prepare(&image, 40, 20, 2600);
        assert_eq!(
            (prepared.width, prepared.height),
            (40 * 2 + 24, 20 * 2 + 24)
        );
        assert_eq!(prepared.pixels.len(), prepared.width * prepared.height * 4);
        // A word at x 20..60, y 10..30 of the prepared image is at 4..24, -1..9 → clamped.
        let restored = prepared.restore(line([20., 12., 60., 36.], "ab", 0));
        assert_eq!(restored.rect, [4., 0., 24., 12.]);
        assert_eq!(restored.edges.first(), Some(&4.));
        assert_eq!(restored.edges.last(), Some(&24.));
    }

    #[test]
    fn large_images_are_only_padded_and_huge_ones_left_alone() {
        let image = solid(1500, 100, [240, 240, 240]);
        let prepared = prepare(&image, 1500, 100, 2600);
        assert_eq!((prepared.width, prepared.height), (1500 + 24, 100 + 24));
        let image = solid(2595, 50, [240, 240, 240]);
        let prepared = prepare(&image, 2595, 50, 2600);
        assert_eq!((prepared.width, prepared.height), (2595, 50));
        let restored = prepared.restore(line([5., 5., 15., 15.], "x", 0));
        assert_eq!(restored.rect, [5., 5., 15., 15.]);
    }

    #[test]
    fn enlarging_blends_neighbours_and_the_margin_repeats_the_edge() {
        // Two columns, black then white, one row (average brightness: not dark).
        let image = [0, 0, 0, 255, 255, 255, 255, 255];
        let prepared = prepare(&image, 2, 1, 2600);
        let value = |x: usize, y: usize| prepared.pixels[(y * prepared.width + x) * 4];
        assert_eq!(value(0, 0), 0);
        assert_eq!(value(prepared.width - 1, prepared.height - 1), 255);
        let middle: Vec<u8> = (PAD..PAD + 4).map(|x| value(x, PAD)).collect();
        assert_eq!(middle, [0, 64, 191, 255]);
        assert_eq!(prepared.pixels[3], 255);
    }

    #[test]
    fn only_dark_images_are_inverted() {
        let dark = prepare(&solid(10, 10, [20, 20, 20]), 10, 10, 2600);
        assert_eq!(dark.pixels[0], 235);
        let light = prepare(&solid(10, 10, [220, 220, 220]), 10, 10, 2600);
        assert_eq!(light.pixels[0], 220);
    }

    #[test]
    fn the_engine_that_read_more_wins_where_they_overlap() {
        let chinese = vec![
            line([10., 10., 110., 30.], "你好世界 hello", 0),
            line([10., 50., 110., 70.], "第二行", 1),
        ];
        let english = vec![
            line([11., 11., 108., 29.], "hello", 0),
            line([10., 90., 90., 110.], "only english", 1),
        ];
        let merged = merge(vec![chinese.clone(), english.clone()]);
        let texts: Vec<String> = merged.iter().map(|l| l.chars.iter().collect()).collect();
        assert_eq!(texts, ["你好世界 hello", "第二行", "only english"]);
        assert_eq!(merged.iter().map(|l| l.row).collect::<Vec<_>>(), [0, 1, 2]);
        // The other way round, the fuller line still wins; a tie keeps the first engine's.
        let merged = merge(vec![english, chinese]);
        assert_eq!(merged[0].chars.iter().collect::<String>(), "你好世界 hello");
        let tie = merge(vec![
            vec![line([0., 0., 50., 20.], "abc", 0)],
            vec![line([0., 0., 50., 20.], "abd", 0)],
        ]);
        assert_eq!(tie[0].chars.iter().collect::<String>(), "abc");
    }

    #[test]
    fn lines_come_out_in_reading_order() {
        let merged = merge(vec![vec![
            line([200., 31., 260., 51.], "right", 0),
            line([10., 100., 80., 120.], "below", 1),
            line([10., 30., 80., 50.], "left", 2),
        ]]);
        let texts: Vec<String> = merged.iter().map(|l| l.chars.iter().collect()).collect();
        assert_eq!(texts, ["left", "right", "below"]);
        assert!(merge(Vec::new()).is_empty());
    }
}
