//! High-precision text recognition with PaddleOCR's PP-OCRv6 models (text detection followed by
//! recognition) run through ONNX Runtime. The runtime and the models are downloaded on demand and
//! the runtime is loaded dynamically, so none of it is part of the application itself.
//!
//! Everything except the actual network inference is plain data processing and is unit tested.

use crate::livetext::{is_cjk, TextLine};
use ort::{environment::Environment, session::Session, value::Tensor};
use std::{path::Path, sync::OnceLock};

/// A BGRA image (the screenshot's pixel order), `width * height * 4` bytes.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub pixels: &'a [u8],
    pub width: usize,
    pub height: usize,
}

/// A text region in source-image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextBox {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl TextBox {
    fn height(&self) -> f32 {
        self.y1 - self.y0
    }
    fn center_y(&self) -> f32 {
        (self.y0 + self.y1) / 2.
    }
}

// Detection settings (PP-OCRv6 defaults).
const DET_MIN_SIDE: f32 = 736.;
const DET_MAX_SIDE: f32 = 2560.;
const DET_THRESHOLD: f32 = 0.3;
const DET_BOX_SCORE: f32 = 0.5;
const DET_UNCLIP_RATIO: f32 = 1.6;
const DET_MIN_SIZE: usize = 3;
const DET_MEAN: [f32; 3] = [0.5; 3];
const DET_STD: [f32; 3] = [0.5; 3];
const MAX_BOXES: usize = 600;
// Recognition settings.
const REC_HEIGHT: usize = 48;
const REC_MIN_WIDTH: usize = 320;
const REC_MAX_WIDTH: usize = 3200;
const REC_MIN_CONFIDENCE: f32 = 0.4;
/// A blank stretch this wide (relative to the text's height) counts as a gap between words.
const WORD_GAP_RATIO: f32 = 0.2;

/// Resample the rectangle `[x0, x1) x [y0, y1)` of `frame` to `dw` x `dh` (bilinear) into a
/// `3 x dh x canvas_width` tensor, channels in the frame's own B, G, R order. The part of the
/// canvas to the right of `dw` stays 0.
fn resample(
    frame: Frame,
    rect: (usize, usize, usize, usize),
    (dw, dh): (usize, usize),
    canvas_width: usize,
    mean: [f32; 3],
    std: [f32; 3],
) -> Vec<f32> {
    let (x0, y0, x1, y1) = rect;
    let (sw, sh) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let mut out = vec![0.0f32; 3 * dh * canvas_width];
    let max_x = (frame.width - 1) as f32;
    let max_y = (frame.height - 1) as f32;
    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * sh / dh as f32 - 0.5 + y0 as f32).clamp(y0 as f32, max_y);
        let (iy, fy) = (sy.floor() as usize, sy.fract());
        let iy1 = (iy + 1).min(y1 - 1).min(frame.height - 1);
        for dx in 0..dw {
            let sx = ((dx as f32 + 0.5) * sw / dw as f32 - 0.5 + x0 as f32).clamp(x0 as f32, max_x);
            let (ix, fx) = (sx.floor() as usize, sx.fract());
            let ix1 = (ix + 1).min(x1 - 1).min(frame.width - 1);
            for c in 0..3 {
                let at =
                    |x: usize, y: usize| f32::from(frame.pixels[(y * frame.width + x) * 4 + c]);
                let top = at(ix, iy) * (1. - fx) + at(ix1, iy) * fx;
                let bottom = at(ix, iy1) * (1. - fx) + at(ix1, iy1) * fx;
                let value = (top * (1. - fy) + bottom * fy) / 255.;
                out[(c * dh + dy) * canvas_width + dx] = (value - mean[c]) / std[c];
            }
        }
    }
    out
}

/// Turn the detector's probability map into text boxes (in source-image pixels): threshold it,
/// thicken the result slightly, take the connected regions, keep those that score well, and grow
/// them back to full size.
pub fn db_boxes(prob: &[f32], w: usize, h: usize, src_w: usize, src_h: usize) -> Vec<TextBox> {
    let on = |x: usize, y: usize| prob[y * w + x] > DET_THRESHOLD;
    // A 2x2 dilation (each pixel also takes its left, upper and upper-left neighbours' state).
    let mask: Vec<bool> = (0..w * h)
        .map(|index| {
            let (x, y) = (index % w, index / w);
            on(x, y)
                || (x > 0 && on(x - 1, y))
                || (y > 0 && on(x, y - 1))
                || (x > 0 && y > 0 && on(x - 1, y - 1))
        })
        .collect();
    let mut boxes = Vec::new();
    let mut seen = vec![false; w * h];
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..w * h {
        if seen[start] || !mask[start] {
            continue;
        }
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (usize::MAX, 0, usize::MAX, 0);
        seen[start] = true;
        stack.push(start);
        while let Some(index) = stack.pop() {
            let (x, y) = (index % w, index / w);
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let next = ny * w + nx;
                    if !seen[next] && mask[next] {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        let (bw, bh) = ((max_x - min_x + 1) as f32, (max_y - min_y + 1) as f32);
        if bw < DET_MIN_SIZE as f32 || bh < DET_MIN_SIZE as f32 {
            continue;
        }
        // The score is the mean probability over the region's rectangle.
        let mut sum = 0.0f32;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                sum += prob[y * w + x];
            }
        }
        if sum / (bw * bh) < DET_BOX_SCORE {
            continue;
        }
        // The network predicts a shrunken core of each text region; grow it back.
        let grow = bw * bh * DET_UNCLIP_RATIO / (2. * (bw + bh));
        let (sx, sy) = (src_w as f32 / w as f32, src_h as f32 / h as f32);
        let text_box = TextBox {
            x0: ((min_x as f32 - grow) * sx).clamp(0., src_w as f32),
            y0: ((min_y as f32 - grow) * sy).clamp(0., src_h as f32),
            x1: ((max_x as f32 + 1. + grow) * sx).clamp(0., src_w as f32),
            y1: ((max_y as f32 + 1. + grow) * sy).clamp(0., src_h as f32),
        };
        if text_box.x1 - text_box.x0 >= 4. && text_box.y1 - text_box.y0 >= 4. {
            boxes.push(text_box);
        }
    }
    boxes
}

/// Greedy CTC decoding of `steps` x `classes` scores. Class 0 is the blank, classes `1..=keys.len()`
/// are the dictionary entries and the class after them is the space. Returns the text, the mean
/// score of the characters kept, and the time step at which each character was emitted (one
/// entry per `char` of the text).
pub fn ctc_decode(
    scores: &[f32],
    steps: usize,
    classes: usize,
    keys: &[String],
) -> (String, f32, Vec<usize>) {
    let mut positions = Vec::new();
    let (mut text, mut total, mut kept) = (String::new(), 0.0f32, 0usize);
    let mut previous = 0usize;
    for step in 0..steps {
        let row = &scores[step * classes..(step + 1) * classes];
        let (index, best) =
            row.iter().enumerate().fold(
                (0, f32::MIN),
                |acc, (i, &v)| if v > acc.1 { (i, v) } else { acc },
            );
        if index != 0 && index != previous {
            if index <= keys.len() {
                text.push_str(&keys[index - 1]);
                positions.extend(keys[index - 1].chars().map(|_| step));
            } else if index == keys.len() + 1 {
                text.push(' ');
                positions.push(step);
            } else {
                previous = index;
                continue;
            }
            total += best;
            kept += 1;
        }
        previous = index;
    }
    (
        text,
        if kept == 0 { 0. } else { total / kept as f32 },
        positions,
    )
}

/// Put recognized pieces into reading order (rows top to bottom, pieces left to right) and turn
/// each into a line with character positions. `centers` holds the middle of every character.
pub fn assemble_lines(mut items: Vec<(TextBox, String, Vec<f32>)>) -> Vec<TextLine> {
    items.sort_by(|a, b| a.0.center_y().total_cmp(&b.0.center_y()));
    let mut rows: Vec<Vec<(TextBox, String, Vec<f32>)>> = Vec::new();
    for item in items {
        let joins = rows.last().is_some_and(|row| {
            let average = row.iter().map(|(b, _, _)| b.center_y()).sum::<f32>() / row.len() as f32;
            let height = row.iter().map(|(b, _, _)| b.height()).sum::<f32>() / row.len() as f32;
            (item.0.center_y() - average).abs() < 0.5 * height.min(item.0.height())
        });
        if joins {
            rows.last_mut().expect("a row exists").push(item);
        } else {
            rows.push(vec![item]);
        }
    }
    let mut lines = Vec::new();
    for (row, mut pieces) in rows.into_iter().enumerate() {
        pieces.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
        for (text_box, text, centers) in pieces {
            lines.push(TextLine::from_centers(
                [text_box.x0, text_box.y0, text_box.x1, text_box.y1],
                &text,
                &centers,
                row,
            ));
        }
    }
    lines
}

/// Blank stretches (start and end column, in source pixels) inside a text line that are wide
/// enough to be word gaps. The recognition model often drops the spaces between words, but the
/// picture still shows them.
pub fn word_gaps(frame: Frame, rect: (usize, usize, usize, usize)) -> Vec<(f32, f32)> {
    let (x0, y0, x1, y1) = rect;
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return Vec::new();
    }
    let gray = |x: usize, y: usize| {
        let i = (y * frame.width + x) * 4;
        0.114 * f32::from(frame.pixels[i])
            + 0.587 * f32::from(frame.pixels[i + 1])
            + 0.299 * f32::from(frame.pixels[i + 2])
    };
    // The background is what the top and bottom rows of the box mostly show.
    let mut edge: Vec<f32> = (x0..x1)
        .flat_map(|x| [gray(x, y0), gray(x, y1 - 1)])
        .collect();
    edge.sort_by(f32::total_cmp);
    let background = edge[edge.len() / 2];
    let is_ink = |x: usize, y: usize| (gray(x, y) - background).abs() > 40.;
    let columns: Vec<bool> = (x0..x1).map(|x| (y0..y1).any(|y| is_ink(x, y))).collect();
    let rows: Vec<usize> = (y0..y1)
        .filter(|&y| (x0..x1).any(|x| is_ink(x, y)))
        .collect();
    let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else {
        return Vec::new();
    };
    let ink_height = (bottom - top + 1) as f32;
    let min_gap = (WORD_GAP_RATIO * ink_height).max(2.);
    let (Some(first), Some(last)) = (
        columns.iter().position(|&c| c),
        columns.iter().rposition(|&c| c),
    ) else {
        return Vec::new();
    };
    let mut gaps = Vec::new();
    let mut start = None;
    for (offset, &ink) in columns.iter().enumerate().take(last + 1).skip(first) {
        match (ink, start) {
            (false, None) => start = Some(offset),
            (true, Some(from)) => {
                if (offset - from) as f32 >= min_gap {
                    gaps.push(((x0 + from) as f32, (x0 + offset) as f32));
                }
                start = None;
            }
            _ => {}
        }
    }
    gaps
}

/// Insert a space wherever a word gap lies between two neighbouring characters (at least one of
/// which is not Chinese/Japanese, which is written without spaces). Also returns the middle of
/// every character of the result, a space sitting in the middle of its gap.
pub fn insert_word_spaces(
    text: &str,
    steps: &[usize],
    gaps: &[(f32, f32)],
    to_source: impl Fn(usize) -> f32,
) -> (String, Vec<f32>) {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() != steps.len() || gaps.is_empty() {
        let centers = steps.iter().map(|&step| to_source(step)).collect();
        return (text.to_string(), centers);
    }
    let mut used = vec![false; gaps.len()];
    let mut centers = Vec::with_capacity(chars.len() + 4);
    let mut out = String::with_capacity(text.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c != ' ' && chars[i - 1] != ' ' && !(is_cjk(c) && is_cjk(chars[i - 1])) {
            let (before, after) = (to_source(steps[i - 1]), to_source(steps[i]));
            let found = gaps.iter().enumerate().position(|(g, &(start, end))| {
                let center = (start + end) / 2.;
                !used[g] && center >= before && center < after
            });
            if let Some(g) = found {
                used[g] = true;
                out.push(' ');
                centers.push((gaps[g].0 + gaps[g].1) / 2.);
            }
        }
        out.push(c);
        centers.push(to_source(steps[i]));
    }
    (out, centers)
}

static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();

fn environment(runtime: &Path) -> Result<&'static Environment, String> {
    ENVIRONMENT
        .get_or_init(|| {
            ort::init_from(runtime)
                .map_err(|e| format!("无法加载 ONNX Runtime：{e}"))?
                .build()
                .map_err(|e| format!("无法初始化 ONNX Runtime：{e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The detection and recognition networks plus the character dictionary.
pub struct Recognizer {
    det: Session,
    rec: Session,
    keys: Vec<String>,
}

impl Recognizer {
    /// Load the runtime library and the models. The character dictionary is stored inside the
    /// recognition model, one character per line.
    pub fn load(runtime: &Path, det: &Path, rec: &Path) -> Result<Self, String> {
        let environment = environment(runtime)?;
        let open = |path: &Path| {
            Session::builder(environment)
                .and_then(|mut builder| builder.commit_from_file(path))
                .map_err(|e| format!("无法加载模型 {}：{e}", path.display()))
        };
        let rec = open(rec)?;
        let keys = rec
            .metadata()
            .ok()
            .and_then(|metadata| metadata.custom("character"))
            .map(|text| text.lines().map(str::to_string).collect::<Vec<_>>())
            .filter(|keys| !keys.is_empty())
            .ok_or("识别模型里没有字符字典，模型文件可能已损坏")?;
        Ok(Self {
            det: open(det)?,
            rec,
            keys,
        })
    }

    fn detect(&mut self, frame: Frame) -> Result<Vec<TextBox>, String> {
        let (w, h) = (frame.width as f32, frame.height as f32);
        let mut ratio = if w.min(h) < DET_MIN_SIDE {
            DET_MIN_SIDE / w.min(h)
        } else {
            1.
        };
        if w.max(h) * ratio > DET_MAX_SIDE {
            ratio = DET_MAX_SIDE / w.max(h);
        }
        let round32 = |side: f32| ((side * ratio / 32.).round().max(1.) as usize) * 32;
        let (dw, dh) = (round32(w), round32(h));
        let input = resample(
            frame,
            (0, 0, frame.width, frame.height),
            (dw, dh),
            dw,
            DET_MEAN,
            DET_STD,
        );
        let tensor = Tensor::from_array(([1_i64, 3, dh as i64, dw as i64], input))
            .map_err(|e| e.to_string())?;
        let name = self.det.inputs()[0].name().to_string();
        let outputs = self
            .det
            .run(ort::inputs![name => tensor])
            .map_err(|e| format!("文字检测失败：{e}"))?;
        let (_, prob) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        if prob.len() < dw * dh {
            return Err("文字检测模型的输出尺寸不符".to_string());
        }
        Ok(db_boxes(prob, dw, dh, frame.width, frame.height))
    }

    fn read(
        &mut self,
        frame: Frame,
        text_box: &TextBox,
    ) -> Result<(String, f32, Vec<f32>), String> {
        let (x0, y0) = (text_box.x0.floor() as usize, text_box.y0.floor() as usize);
        let x1 = (text_box.x1.ceil() as usize).min(frame.width);
        let y1 = (text_box.y1.ceil() as usize).min(frame.height);
        if x1 <= x0 || y1 <= y0 {
            return Ok((String::new(), 0., Vec::new()));
        }
        let ratio = (x1 - x0) as f32 / (y1 - y0) as f32;
        let scaled = ((REC_HEIGHT as f32 * ratio).ceil() as usize).clamp(1, REC_MAX_WIDTH);
        let canvas = scaled.max(REC_MIN_WIDTH);
        let input = resample(
            frame,
            (x0, y0, x1, y1),
            (scaled, REC_HEIGHT),
            canvas,
            [0.5; 3],
            [0.5; 3],
        );
        let tensor = Tensor::from_array(([1_i64, 3, REC_HEIGHT as i64, canvas as i64], input))
            .map_err(|e| e.to_string())?;
        let name = self.rec.inputs()[0].name().to_string();
        let outputs = self
            .rec
            .run(ort::inputs![name => tensor])
            .map_err(|e| format!("文字识别失败：{e}"))?;
        let (shape, scores) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let dims: Vec<i64> = shape.iter().copied().collect();
        let (steps, classes) = match dims.as_slice() {
            [_, steps, classes] => (*steps as usize, *classes as usize),
            _ => return Err("文字识别模型的输出形状不符".to_string()),
        };
        if classes != self.keys.len() + 2 {
            return Err(format!(
                "字典与识别模型不匹配（字典 {} 个字符，模型 {} 类）",
                self.keys.len(),
                classes
            ));
        }
        let (text, confidence, positions) = ctc_decode(scores, steps, classes, &self.keys);
        // Map a time step back to a column of the source image.
        let to_source = |step: usize| {
            x0 as f32
                + (step as f32 + 0.5) * (canvas as f32 / steps as f32) * (x1 - x0) as f32
                    / scaled as f32
        };
        let gaps = word_gaps(frame, (x0, y0, x1, y1));
        let (text, centers) = insert_word_spaces(&text, &positions, &gaps, to_source);
        Ok((text, confidence, centers))
    }

    /// Recognize all the text in `frame`, as lines in reading order.
    pub fn recognize(&mut self, frame: Frame) -> Result<Vec<TextLine>, String> {
        if frame.width < 8 || frame.height < 8 {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        for text_box in self.detect(frame)?.into_iter().take(MAX_BOXES) {
            let (text, confidence, centers) = self.read(frame, &text_box)?;
            if confidence >= REC_MIN_CONFIDENCE && !text.trim().is_empty() {
                items.push((text_box, text, centers));
            }
        }
        Ok(assemble_lines(items))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_table() -> Vec<String> {
        "你好世界abc".chars().map(String::from).collect()
    }

    #[test]
    fn ctc_collapses_repeats_and_blanks() {
        let keys = key_table();
        let classes = keys.len() + 2;
        // blank, 你, 你, blank, 好, 好, blank, space, a
        let sequence = [0, 1, 1, 0, 2, 2, 0, keys.len() + 1, 5];
        let mut scores = vec![0.0f32; sequence.len() * classes];
        for (step, &class) in sequence.iter().enumerate() {
            scores[step * classes + class] = 0.9;
        }
        let (text, confidence, steps) = ctc_decode(&scores, sequence.len(), classes, &keys);
        assert_eq!(steps, vec![1, 4, 7, 8]);
        assert_eq!(text, "你好 a");
        assert!((confidence - 0.9).abs() < 1e-6);
        // The same character on either side of a blank is kept twice.
        let doubled = [1, 0, 1];
        let mut scores = vec![0.0f32; doubled.len() * classes];
        for (step, &class) in doubled.iter().enumerate() {
            scores[step * classes + class] = 1.0;
        }
        assert_eq!(ctc_decode(&scores, 3, classes, &keys).0, "你你");
    }

    #[test]
    fn db_boxes_finds_and_grows_separate_regions() {
        let (w, h) = (96, 64);
        let mut prob = vec![0.0f32; w * h];
        for y in 10..18 {
            for x in 8..60 {
                prob[y * w + x] = 0.9;
            }
        }
        for y in 40..46 {
            for x in 20..40 {
                prob[y * w + x] = 0.8;
            }
        }
        // A weak blob and a speck are ignored.
        for y in 30..34 {
            for x in 70..80 {
                prob[y * w + x] = 0.4;
            }
        }
        prob[5 * w + 90] = 0.95;
        let boxes = db_boxes(&prob, w, h, w * 2, h * 2);
        assert_eq!(boxes.len(), 2);
        let first = boxes.iter().find(|b| b.y0 < 40.).expect("upper box");
        // The region 8..60 x 10..18 grows outward and is scaled by two.
        assert!(first.x0 < 16. && first.x1 > 120. && first.y0 < 20. && first.y1 > 36.);
    }

    #[test]
    fn assemble_orders_lines_and_spaces_wide_gaps() {
        let piece = |x0: f32, y0: f32, x1: f32, text: &str| {
            let n = text.chars().count();
            let centers = (0..n)
                .map(|i| x0 + (x1 - x0) * (i as f32 + 0.5) / n as f32)
                .collect();
            (
                TextBox {
                    x0,
                    y0,
                    x1,
                    y1: y0 + 20.,
                },
                text.to_string(),
                centers,
            )
        };
        let items = vec![
            piece(120., 52., 200., "world"),
            piece(10., 10., 60., "Hello"),
            piece(10., 50., 100., "second"),
            piece(75., 11., 140., "there"),
            piece(142., 12., 190., "你好"),
        ];
        let layer = crate::livetext::Layer::new(assemble_lines(items));
        assert_eq!(layer.all_text(), "Hello there你好\nsecond world");
    }

    #[test]
    fn spaces_are_inserted_only_where_a_gap_lies_between_characters() {
        // Characters at columns 0, 20, 40, 60 with a word gap around column 30.
        let at = |step: usize| step as f32 * 10.;
        assert_eq!(
            insert_word_spaces("abcd", &[0, 2, 4, 6], &[(25., 35.)], at),
            ("ab cd".to_string(), vec![0., 20., 30., 40., 60.])
        );
        // Chinese characters are never separated; a Chinese/Latin boundary may be.
        assert_eq!(
            insert_word_spaces("你好ab", &[0, 2, 4, 6], &[(5., 15.), (25., 35.)], at).0,
            "你好 ab"
        );
        // Each gap is used once, and nothing changes when the model already printed a space.
        assert_eq!(
            insert_word_spaces("a b", &[0, 2, 4], &[(5., 15.), (25., 35.)], at).0,
            "a b"
        );
        assert_eq!(insert_word_spaces("abcd", &[0, 2, 4, 6], &[], at).0, "abcd");
    }

    #[test]
    fn word_gaps_come_from_blank_columns_between_ink() {
        let (width, height) = (60usize, 24usize);
        let mut pixels = vec![255u8; width * height * 4];
        let mut ink = |x0: usize, x1: usize| {
            for y in 6..18 {
                for x in x0..x1 {
                    let i = (y * width + x) * 4;
                    pixels[i..i + 3].copy_from_slice(&[0, 0, 0]);
                }
            }
        };
        // Two blocks 15 columns apart, then one only a single column away from the second.
        ink(6, 16);
        ink(31, 41);
        ink(42, 52);
        let frame = Frame {
            pixels: &pixels,
            width,
            height,
        };
        assert_eq!(word_gaps(frame, (0, 0, width, height)), vec![(16., 31.)]);
    }

    // Runs the real models when JSHOT_OCR_TEST_DIR holds libonnxruntime (or onnxruntime.dll),
    // det.onnx, rec.onnx and images named `<w>x<h>.bgra` (with an optional `.txt` holding the
    // expected text); otherwise it passes
    // without doing anything, so ordinary test runs need no downloads.
    #[test]
    fn recognizes_a_rendered_image_when_models_are_available() {
        let Some(dir) = std::env::var_os("JSHOT_OCR_TEST_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        let runtime = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("libonnxruntime.so") || n == "onnxruntime.dll")
            })
            .expect("runtime library");
        let mut recognizer =
            Recognizer::load(&runtime, &dir.join("det.onnx"), &dir.join("rec.onnx"))
                .expect("models load");
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(size) = name.strip_suffix(".bgra") else {
                continue;
            };
            let (w, h) = size.split_once('x').expect("<w>x<h>.bgra");
            let (width, height): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
            let pixels = std::fs::read(entry.path()).unwrap();
            let started = std::time::Instant::now();
            let text = crate::livetext::Layer::new(
                recognizer
                    .recognize(Frame {
                        pixels: &pixels,
                        width,
                        height,
                    })
                    .expect("recognizes"),
            )
            .all_text();
            eprintln!("--- {name} ({:?}) ---\n{text}\n---", started.elapsed());
            if let Ok(expected) = std::fs::read_to_string(entry.path().with_extension("txt")) {
                assert_eq!(text.trim(), expected.trim(), "{name}");
            }
        }
    }
}
