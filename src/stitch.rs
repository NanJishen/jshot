//! Aligns successive frames of a scrolling region so they can be stitched into one tall image.
//! Frames are top-down BGRA; everything here is plain data processing.

/// Each row is fingerprinted in this many vertical bands, so that a part of the region that does
/// not scroll (a sidebar, a scrollbar) does not stop the rest from being aligned.
const BANDS: usize = 16;

/// Fingerprint of one pixel row.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Row {
    bands: [u64; BANDS],
    /// Bit `b` is set when band `b` is not a single flat color (a flat band carries no
    /// alignment information).
    textured: u16,
}

/// Fingerprint every row of a frame that is `width` pixels wide.
pub fn rows(pixels: &[u8], width: usize) -> Vec<Row> {
    // A band needs at least two pixels to show any texture.
    let bands = (width / 2).clamp(1, BANDS);
    pixels
        .chunks_exact(width * 4)
        .map(|row| {
            let mut out = Row {
                bands: [0; BANDS],
                textured: 0,
            };
            for band in 0..bands {
                let (from, to) = (band * width / bands, (band + 1) * width / bands);
                let pixels = &row[from * 4..to * 4];
                // Only the color channels count: the alpha byte of a screen grab is not reliable
                // (translucent or GPU-composited windows).
                let first = &pixels[..3];
                let mut hash = 0xcbf2_9ce4_8422_2325_u64;
                let mut textured = false;
                for pixel in pixels.as_chunks::<4>().0 {
                    textured |= &pixel[..3] != first;
                    for &byte in &pixel[..3] {
                        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                    }
                }
                out.bands[band] = hash;
                out.textured |= u16::from(textured) << band;
            }
            out
        })
        .collect()
}

/// An overlap must keep at least this many textured rows to be trusted.
const MIN_TEXTURED_ROWS: usize = 6;
/// Share of textured overlap rows (in percent) that must agree.
const MIN_AGREEMENT_PERCENT: usize = 80;
/// A row agrees when this share (in percent) of its textured bands match: a scrollbar thumb or a
/// hover highlight may differ without spoiling the row.
const MIN_BAND_PERCENT: u32 = 60;
/// For every row, the bands whose content is distinctive: textured and seen in at most two rows
/// of the frame.
fn rare_bands(rows: &[Row]) -> Vec<u16> {
    use std::collections::HashMap;
    let mut counts: Vec<HashMap<u64, u32>> = vec![HashMap::new(); BANDS];
    for row in rows {
        for band in 0..BANDS {
            if row.textured >> band & 1 == 1 {
                *counts[band].entry(row.bands[band]).or_insert(0) += 1;
            }
        }
    }
    rows.iter()
        .map(|row| {
            (0..BANDS)
                .filter(|&band| {
                    row.textured >> band & 1 == 1 && counts[band][&row.bands[band]] <= 2
                })
                .fold(0u16, |mask, band| mask | 1 << band)
        })
        .collect()
}

/// The bands behind a voted shift must hold at least this share (in percent) of all textured
/// band-rows.
const VOTE_COVERAGE_PERCENT: usize = 40;
/// In the band-voting fallback the runner-up shift may score at most this share (in percent) of
/// the winner.
const VOTE_MARGIN_PERCENT: usize = 70;
/// A band that stays identical in this share (in percent) of its textured rows does not scroll.
const STATIC_BAND_PERCENT: usize = 60;

/// The bands that move with the content: those that are not identical in both frames.
fn moving_bands(prev: &[Row], next: &[Row]) -> u16 {
    let height = prev.len();
    // Leave out exact sticky headers and footers so they cannot outweigh sparse moving content.
    let top = prev
        .iter()
        .zip(next)
        .take_while(|(a, b)| a == b)
        .count()
        .min(height / 2);
    let bottom = prev[top..]
        .iter()
        .zip(&next[top..])
        .rev()
        .take_while(|(a, b)| a == b)
        .count()
        .min(height / 2);
    let span = top..height - bottom;
    let mut moving = 0u16;
    for band in 0..BANDS {
        let (mut textured, mut same) = (0, 0);
        for (a, b) in prev[span.clone()].iter().zip(&next[span.clone()]) {
            if (a.textured | b.textured) >> band & 1 == 1 {
                textured += 1;
                same += usize::from(a.bands[band] == b.bands[band]);
            }
        }
        let fixed = textured >= MIN_TEXTURED_ROWS && same * 100 > textured * STATIC_BAND_PERCENT;
        if textured > 0 && !fixed {
            moving |= 1 << band;
        }
    }
    moving
}

/// Rows at the top (and bottom) that are the same in both frames: a sticky header or footer.
fn fixed_edges(prev: &[Row], next: &[Row], moving: u16) -> (usize, usize) {
    let same = |a: &Row, b: &Row| {
        (0..BANDS).all(|band| moving >> band & 1 == 0 || a.bands[band] == b.bands[band])
    };
    let height = prev.len();
    let top = prev
        .iter()
        .zip(next)
        .take_while(|(a, b)| same(a, b))
        .count();
    let bottom = prev
        .iter()
        .zip(next)
        .rev()
        .take_while(|(a, b)| same(a, b))
        .count();
    (top.min(height / 2), bottom.min(height / 2))
}

/// How many rows `next` has scrolled down relative to `prev` (same-sized frames), if the two can
/// be aligned with at least a fifth of the frame overlapping. Parts that stay put while the
/// content moves (sidebars, sticky headers and footers) are ignored.
#[cfg(test)]
pub fn scroll_offset(prev: &[Row], next: &[Row]) -> Option<usize> {
    scroll_alignment(prev, next).map(|(shift, _, _)| shift)
}

/// Returns `(shift, top_fixed, bottom_fixed)` when `next` has scrolled down relative to `prev`.
fn scroll_alignment(prev: &[Row], next: &[Row]) -> Option<(usize, usize, usize)> {
    let height = prev.len();
    if height < 2 || next.len() != height {
        return None;
    }
    let moving = moving_bands(prev, next);
    if moving == 0 {
        return None;
    }
    let (top, bottom) = fixed_edges(prev, next, moving);
    let min_overlap = (height / 5).max(1);
    let mut best: Option<(usize, usize)> = None;
    // Fallback: when parts of the screen scroll on their own (a sidebar with its own scrolling,
    // a second pane, a video), no shift suits every row. The shift most bands agree on wins.
    let mut votes: Vec<(usize, usize)> = Vec::new();
    let needed_bands = (moving.count_ones() as usize / 4).max(3);
    let rare = rare_bands(prev);
    for shift in 1..=height - min_overlap {
        // Rows `i` of `next` against rows `i + shift` of `prev`, leaving out the fixed edges.
        let end = (height - bottom).saturating_sub(shift);
        let (mut textured, mut matches) = (0, 0);
        let mut band_textured = [0usize; BANDS];
        let mut band_matches = [0usize; BANDS];
        let mut band_rare = [0usize; BANDS];
        for i in top..end {
            let (a, b) = (&prev[i + shift], &next[i]);
            let present = (a.textured | b.textured) & moving;
            if present == 0 {
                continue;
            }
            textured += 1;
            let mut agreeing = 0u32;
            for band in 0..BANDS {
                if present >> band & 1 == 1 {
                    band_textured[band] += 1;
                    if a.bands[band] == b.bands[band] {
                        band_matches[band] += 1;
                        band_rare[band] += usize::from(rare[i + shift] >> band & 1);
                        agreeing += 1;
                    }
                }
            }
            matches += usize::from(agreeing * 100 >= present.count_ones() * MIN_BAND_PERCENT);
        }
        if textured >= MIN_TEXTURED_ROWS && matches * 100 >= textured * MIN_AGREEMENT_PERCENT {
            let score = matches.saturating_sub((textured - matches) * 3);
            if best.is_none_or(|(most, _)| score > most) {
                best = Some((score, shift));
            }
        }
        let (mut supporters, mut vote, mut supported_rows) = (0, 0usize, 0usize);
        for band in 0..BANDS {
            let (seen, same) = (band_textured[band], band_matches[band]);
            // Rows that look alike (the same icons and labels in every list entry) say nothing
            // about the shift: a band only counts with enough distinctive rows agreeing.
            if band_rare[band] >= MIN_TEXTURED_ROWS && same * 100 >= seen * MIN_AGREEMENT_PERCENT {
                supporters += 1;
                supported_rows += seen;
                vote += band_rare[band].saturating_sub((seen - same) * 3);
            }
        }
        // The shift must also explain most of what is on screen, not just a few quiet bands.
        let all_rows: usize = band_textured.iter().sum();
        if supporters >= needed_bands && supported_rows * 100 >= all_rows * VOTE_COVERAGE_PERCENT {
            votes.push((vote, shift));
        }
    }
    if best.is_none() {
        // Lists of look-alike rows (same icons and labels in every row) make many shifts agree
        // in a few bands: the winner must clearly stand out from all the others.
        votes.sort_unstable_by(|a, b| b.cmp(a));
        if let Some(&(most, shift)) = votes.first() {
            let runner_up = votes.get(1).map_or(0, |vote| vote.0);
            if runner_up * 100 <= most * VOTE_MARGIN_PERCENT {
                best = Some((most, shift));
            }
        }
    }
    best.map(|(_, shift)| (shift, top, bottom))
}

/// How many rows to trim from the bottom of `prev` at the seam so sticky footers, 1px bottom
/// borders, or localized bottom-edge overlays (such as a browser's link-hover URL bar) are
/// replaced by `next`'s interior rather than baked into the stitched image.
fn bottom_seam_trim(prev: &[Row], next: &[Row], shift: usize, bottom: usize) -> usize {
    let height = prev.len();
    let overlap = height.saturating_sub(shift);
    if overlap <= 1 {
        return 0;
    }
    let min_trim = bottom.max(4.min(overlap / 2));
    let max_row = height.saturating_sub(min_trim);
    for r in (shift..max_row).rev() {
        if prev[r] == next[r - shift] {
            return height - 1 - r;
        }
    }
    bottom.min(overlap - 1)
}

/// Rows at the start of `rows` that are one flat color across the whole width.
fn leading_blank(rows: &[Row]) -> usize {
    rows.iter().take_while(|row| row.textured == 0).count()
}

/// Rows at the end of `rows` that are one flat color across the whole width.
fn trailing_blank(rows: &[Row]) -> usize {
    rows.iter()
        .rev()
        .take_while(|row| row.textured == 0)
        .count()
}

/// A blank stretch is the same at any scroll position, so when the whole overlap of two frames is
/// blank the shift cannot be measured. It is at least `height - blank` rows, where `blank` is the
/// blank run the frames share; that minimum is used: it never loses new content (everything
/// below the shared blank run is appended) and only the blank gap may come out shorter.
const MIN_BLANK_ROWS: usize = 8;

/// Shift when `next` is `prev` scrolled down through a blank stretch.
fn blank_shift_down(prev: &[Row], next: &[Row]) -> Option<usize> {
    let shared = trailing_blank(prev).min(leading_blank(next));
    (shared >= MIN_BLANK_ROWS && shared < prev.len()).then(|| prev.len() - shared)
}

/// Shift when `next` is `prev` scrolled up through a blank stretch.
fn blank_shift_up(prev: &[Row], next: &[Row]) -> Option<usize> {
    let shared = leading_blank(prev).min(trailing_blank(next));
    (shared >= MIN_BLANK_ROWS && shared < prev.len()).then(|| prev.len() - shared)
}

pub const MAX_ROWS: usize = 60_000;
pub const MAX_PIXELS: usize = 150_000_000;

/// Builds the tall image frame by frame.
pub struct Stitcher {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    /// Row index in `pixels` where `last` begins.
    view_top: usize,
    last: Vec<u8>,
    last_rows: Vec<Row>,
    /// Direction of the latest accepted scroll: true when it went up. Decides which way a
    /// blank stretch (whose shift cannot be measured) is assumed to have been scrolled.
    went_up: bool,
    /// Shift of the latest accepted downward scroll: where the tolerant matcher looks first.
    last_shift: usize,
    /// How the latest frame was aligned: "exact" (row fingerprints), "soft" (pixel differences)
    /// or "blank" (a blank overlap).
    method: &'static str,
}

impl Stitcher {
    pub fn new(width: usize, height: usize, first: Vec<u8>) -> Self {
        Self {
            width,
            height,
            last_rows: rows(&first, width),
            pixels: first.clone(),
            view_top: 0,
            last: first,
            went_up: false,
            last_shift: 0,
            method: "exact",
        }
    }
    /// Stitch `frame` after a manual scroll in either direction (down or up). Returns the signed
    /// row delta (positive = scrolled down, negative = scrolled up), or None when `frame` cannot
    /// be aligned with the last accepted frame.
    pub fn push_manual(&mut self, frame: Vec<u8>) -> Option<isize> {
        let next_rows = rows(&frame, self.width);
        let down = scroll_alignment(&self.last_rows, &next_rows);
        let up = if down.is_none() {
            scroll_alignment(&next_rows, &self.last_rows)
        } else {
            None
        };
        let mut method = "exact";
        // Fingerprints need bit-identical rows. When scrolling changed some pixel values (text
        // drawn at another sub-pixel phase, dithering, a caret) compare how the frames look.
        let (down, up) = if down.is_none() && up.is_none() {
            let soft_down = crate::softmatch::align_down(
                &self.last,
                &frame,
                self.width,
                self.height,
                self.last_shift,
            );
            if soft_down.is_some() {
                method = "soft";
                (soft_down, None)
            } else {
                let soft_up =
                    crate::softmatch::align_down(&frame, &self.last, self.width, self.height, 0);
                if soft_up.is_some() {
                    method = "soft";
                }
                (None, soft_up)
            }
        } else {
            (down, up)
        };
        // Neither direction can be measured: if the overlap is blank, assume the scroll went on
        // the way it was going.
        let unmeasured = down.is_none() && up.is_none();
        let (down, up) = if unmeasured {
            let blank = |shift: usize| Some((shift, 0, 0));
            if self.went_up {
                match blank_shift_up(&self.last_rows, &next_rows) {
                    Some(shift) => (None, blank(shift)),
                    None => (
                        blank_shift_down(&self.last_rows, &next_rows).and_then(blank),
                        None,
                    ),
                }
            } else {
                match blank_shift_down(&self.last_rows, &next_rows) {
                    Some(shift) => (blank(shift), None),
                    None => (
                        None,
                        blank_shift_up(&self.last_rows, &next_rows).and_then(blank),
                    ),
                }
            }
        } else {
            (down, up)
        };
        if unmeasured && (down.is_some() || up.is_some()) {
            method = "blank";
        }
        if let Some((shift, _, bottom)) = down {
            let new_top = self.view_top + shift;
            let total = self.total_rows();
            if new_top + self.height > total {
                let extra = new_top + self.height - total;
                if total + extra > MAX_ROWS || (total + extra) * self.width > MAX_PIXELS {
                    return None;
                }
                let trim = if self.view_top + self.height == total {
                    bottom_seam_trim(&self.last_rows, &next_rows, shift, bottom)
                } else {
                    0
                };
                if trim > 0 {
                    self.pixels.truncate((total - trim) * self.width * 4);
                }
                self.pixels
                    .extend_from_slice(&frame[(self.height - extra - trim) * self.width * 4..]);
            }
            self.view_top = new_top;
            self.last = frame;
            self.last_rows = next_rows;
            self.went_up = false;
            self.last_shift = shift;
            self.method = method;
            return Some(shift as isize);
        }
        if let Some((shift, top, _)) = up {
            if shift <= self.view_top {
                self.view_top -= shift;
            } else {
                let extra = shift - self.view_top;
                let total = self.total_rows();
                if total + extra > MAX_ROWS || (total + extra) * self.width > MAX_PIXELS {
                    return None;
                }
                let trim = if self.view_top == 0 {
                    top.min(self.height.saturating_sub(shift + 1))
                } else {
                    0
                };
                if trim > 0 {
                    self.pixels.drain(..trim * self.width * 4);
                }
                let prefix = &frame[..(extra + trim) * self.width * 4];
                let mut combined = Vec::with_capacity(prefix.len() + self.pixels.len());
                combined.extend_from_slice(prefix);
                combined.extend_from_slice(&self.pixels);
                self.pixels = combined;
                self.view_top = 0;
            }
            self.last = frame;
            self.last_rows = next_rows;
            self.went_up = true;
            self.last_shift = 0;
            self.method = method;
            return Some(-(shift as isize));
        }
        None
    }
    /// How the latest accepted frame was aligned: "exact", "soft" or "blank".
    pub fn last_method(&self) -> &'static str {
        self.method
    }

    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    pub fn view_top(&self) -> usize {
        self.view_top
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    /// The most recent frame that was accepted.
    pub fn last_frame(&self) -> &[u8] {
        &self.last
    }
    pub fn total_rows(&self) -> usize {
        self.pixels.len() / (self.width * 4)
    }
    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 32;

    // A tall page whose rows all differ, so alignment is unambiguous.
    fn page(rows: usize) -> Vec<u8> {
        let mut page = Vec::new();
        for y in 0..rows {
            for x in 0..WIDTH {
                let value = (y * 31 + x * 7 + (y * y) % 13) as u8;
                page.extend_from_slice(&[value, value.wrapping_mul(3), value ^ 0x5a, 255]);
            }
        }
        page
    }
    fn frame(page: &[u8], top: usize, height: usize) -> Vec<u8> {
        page[top * WIDTH * 4..(top + height) * WIDTH * 4].to_vec()
    }

    #[test]
    fn stitching_scrolled_frames_rebuilds_the_page() {
        let page = page(200);
        let mut stitcher = Stitcher::new(WIDTH, 40, frame(&page, 0, 40));
        for (top, shift) in [
            (13, 13),
            (36, 23),
            (62, 26),
            (92, 30),
            (120, 28),
            (152, 32),
            (160, 8),
        ] {
            assert_eq!(
                stitcher.push_manual(frame(&page, top, 40)),
                Some(shift as isize)
            );
        }
        assert_eq!(stitcher.total_rows(), 200);
        assert_eq!(stitcher.into_pixels(), page);
    }

    #[test]
    fn a_sticky_header_does_not_break_alignment() {
        let page = page(120);
        let header = frame(&page, 0, 4);
        let with_header = |top: usize| {
            let mut frame = frame(&page, top, 40);
            frame[..header.len()].copy_from_slice(&header);
            frame
        };
        let (a, b) = (with_header(20), with_header(33));
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), Some(13));
    }

    #[test]
    fn flat_or_unrelated_frames_are_not_aligned() {
        let flat = vec![200u8; WIDTH * 40 * 4];
        assert_eq!(
            scroll_offset(&rows(&flat, WIDTH), &rows(&flat, WIDTH)),
            None
        );
        let (a, b) = (page(40), page(500));
        let unrelated = frame(&b, 300, 40);
        assert_eq!(
            scroll_offset(&rows(&a, WIDTH), &rows(&unrelated, WIDTH)),
            None
        );
        let mut stitcher = Stitcher::new(WIDTH, 40, a);
        assert_eq!(stitcher.push_manual(unrelated), None);
        assert_eq!(stitcher.total_rows(), 40);
    }

    #[test]
    fn scrolling_further_than_most_of_the_frame_is_rejected() {
        let page = page(100);
        let (a, b) = (frame(&page, 0, 40), frame(&page, 36, 40));
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), None);
    }

    // A page `WIDTH` wide whose columns `0..fixed` are replaced by a pattern that depends only
    // on the row inside the frame (a sidebar that does not scroll).
    fn with_sidebar(page: &[u8], top: usize, height: usize, fixed: usize) -> Vec<u8> {
        let mut frame = frame(page, top, height);
        for y in 0..height {
            for x in 0..fixed {
                let value = (y * 53 + x * 17 + 5) as u8;
                let at = (y * WIDTH + x) * 4;
                frame[at..at + 4].copy_from_slice(&[
                    value,
                    value ^ 0x33,
                    value.wrapping_add(90),
                    255,
                ]);
            }
        }
        frame
    }

    #[test]
    fn a_fixed_sidebar_does_not_stop_the_alignment() {
        let page = page(200);
        let (a, b) = (
            with_sidebar(&page, 20, 40, 2),
            with_sidebar(&page, 33, 40, 2),
        );
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), Some(13));
        let mut stitcher = Stitcher::new(WIDTH, 40, with_sidebar(&page, 0, 40, 8));
        for (top, shift) in [(10, 10), (30, 20), (52, 22), (77, 25)] {
            assert_eq!(
                stitcher.push_manual(with_sidebar(&page, top, 40, 8)),
                Some(shift as isize)
            );
        }
        assert_eq!(stitcher.total_rows(), 117);
    }

    #[test]
    fn large_sticky_headers_and_footers_are_ignored() {
        let page = page(200);
        let framed = |top: usize| {
            let mut out = frame(&page, top, 60);
            let (header, footer) = (frame(&page, 0, 12), frame(&page, 150, 12));
            out[..header.len()].copy_from_slice(&header);
            let at = out.len() - footer.len();
            out[at..].copy_from_slice(&footer);
            out
        };
        // 24 of 60 rows (40%) stay put, more than the agreement threshold alone would allow.
        let (a, b) = (framed(40), framed(61));
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), Some(21));
    }

    #[test]
    fn a_scrollbar_thumb_on_the_edge_is_tolerated() {
        let page = page(200);
        let with_bar = |top: usize, thumb: usize| {
            let mut frame = frame(&page, top, 60);
            for y in 0..60 {
                let at = (y * WIDTH + WIDTH - 1) * 4;
                let value = if (thumb..thumb + 20).contains(&y) {
                    200
                } else {
                    30
                };
                frame[at..at + 4].copy_from_slice(&[value, value, value, 255]);
            }
            frame
        };
        let (a, b) = (with_bar(40, 5), with_bar(60, 12));
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), Some(20));
    }

    #[test]
    fn identical_frames_have_no_offset() {
        let page = page(100);
        let a = rows(&frame(&page, 10, 40), WIDTH);
        assert_eq!(scroll_offset(&a, &a), None);
    }

    #[test]
    fn sticky_header_with_sparse_moving_content_still_aligns() {
        let mut p = vec![240u8; 300 * WIDTH * 4];
        let src = page(300);
        // Only rows 0..35 (sticky header) and 60..80 (sparse content) are textured.
        p[..35 * WIDTH * 4].copy_from_slice(&src[..35 * WIDTH * 4]);
        p[60 * WIDTH * 4..80 * WIDTH * 4].copy_from_slice(&src[60 * WIDTH * 4..80 * WIDTH * 4]);
        let header = p[..35 * WIDTH * 4].to_vec();
        let make = |top: usize| {
            let mut out = frame(&p, top, 100);
            out[..header.len()].copy_from_slice(&header);
            out
        };
        let (a, b) = (make(0), make(10));
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), Some(10));
    }

    #[test]
    fn exact_match_beats_larger_overlap_with_vertical_border_false_matches() {
        let src = page(300);
        // 160 rows have only a moving vertical border in the first column; 35 rows have full text.
        let mut p = vec![250u8; 300 * WIDTH * 4];
        for y in 0..240 {
            let at = y * WIDTH * 4;
            p[at..at + 4].copy_from_slice(&[20, 20, 20, 255]);
        }
        p[180 * WIDTH * 4..215 * WIDTH * 4].copy_from_slice(&src[180 * WIDTH * 4..215 * WIDTH * 4]);
        let (a, b) = (frame(&p, 0, 200), frame(&p, 50, 200));
        assert_eq!(scroll_offset(&rows(&a, WIDTH), &rows(&b, WIDTH)), Some(50));
    }

    #[test]
    fn manual_bidirectional_stitching_extends_up_and_down_without_duplicating_rows() {
        let full = page(200);
        // Start in the middle at row 60 (view 60..100).
        let mut stitcher = Stitcher::new(WIDTH, 40, frame(&full, 60, 40));
        // Scroll up to row 35 (adds 25 rows at top -> 35..100).
        assert_eq!(stitcher.push_manual(frame(&full, 35, 40)), Some(-25));
        assert_eq!(stitcher.view_top(), 0);
        assert_eq!(stitcher.total_rows(), 65);
        // Scroll down to row 50 (already captured -> moves view_top without growing).
        assert_eq!(stitcher.push_manual(frame(&full, 50, 40)), Some(15));
        assert_eq!(stitcher.view_top(), 15);
        assert_eq!(stitcher.total_rows(), 65);
        // Scroll down to row 80 (extends bottom by 20 rows -> 35..120).
        assert_eq!(stitcher.push_manual(frame(&full, 80, 40)), Some(30));
        assert_eq!(stitcher.view_top(), 45);
        assert_eq!(stitcher.total_rows(), 85);
        assert_eq!(
            stitcher.into_pixels(),
            full[35 * WIDTH * 4..120 * WIDTH * 4]
        );
    }

    #[test]
    fn sticky_footer_and_bottom_hover_bar_are_trimmed_at_the_seam() {
        let full = page(160);
        // Simulate a 6-row bottom-left link-hover URL bar on frame 1 (rows 54..60, left 8 cols).
        let mut f1 = frame(&full, 0, 60);
        for y in 54..60 {
            for x in 0..8 {
                let at = (y * WIDTH + x) * 4;
                f1[at..at + 4].copy_from_slice(&[30, 30, 30, 255]);
            }
        }
        let f2 = frame(&full, 20, 60);
        let mut stitcher = Stitcher::new(WIDTH, 60, f1);
        assert_eq!(stitcher.push_manual(f2), Some(20));
        assert_eq!(stitcher.total_rows(), 80);
        assert_eq!(stitcher.into_pixels(), full[..80 * WIDTH * 4]);
    }
    /// A page with `blank` flat rows in the middle (white space between sections).
    fn page_with_gap(content: usize, blank: usize) -> Vec<u8> {
        let mut page = page(content);
        let at = content / 2 * WIDTH * 4;
        page.splice(at..at, std::iter::repeat_n(255u8, blank * WIDTH * 4));
        page
    }
    fn textured_rows(pixels: &[u8]) -> usize {
        rows(pixels, WIDTH)
            .iter()
            .filter(|row| row.textured != 0)
            .count()
    }

    #[test]
    fn scrolling_through_blank_space_keeps_stitching_down_and_up() {
        let page = page_with_gap(400, 500);
        let total = page.len() / (WIDTH * 4);
        let mut stitcher = Stitcher::new(WIDTH, 150, frame(&page, 0, 150));
        let mut top = 0;
        while top + 30 + 150 <= total {
            top += 30;
            // Like the session, ignore a frame identical to the last one (nothing changed).
            if frame(&page, top, 150) == stitcher.last_frame() {
                continue;
            }
            assert!(
                stitcher.push_manual(frame(&page, top, 150)).is_some(),
                "stuck at row {top}"
            );
        }
        // Every row with content made it into the result; only blank rows may be fewer.
        assert_eq!(textured_rows(stitcher.pixels()), textured_rows(&page));
        assert!(stitcher.total_rows() <= total);
        // And back up through the blank stretch.
        while top >= 30 {
            top -= 30;
            if frame(&page, top, 150) == stitcher.last_frame() {
                continue;
            }
            assert!(
                stitcher.push_manual(frame(&page, top, 150)).is_some(),
                "stuck going up at row {top}"
            );
        }
        assert_eq!(textured_rows(stitcher.pixels()), textured_rows(&page));
    }
    #[test]
    fn alpha_differences_do_not_break_alignment() {
        let page = page(300);
        let mut stitcher = Stitcher::new(WIDTH, 120, frame(&page, 0, 120));
        let mut next = frame(&page, 40, 120);
        for pixel in next.as_chunks_mut::<4>().0 {
            pixel[3] = 0;
        }
        assert_eq!(stitcher.push_manual(next), Some(40));
    }
    /// A page whose left quarter scrolls on its own (a sidebar that stops after 10 rows).
    fn own_scrolling_sidebar(main: &[u8], sidebar: &[u8], top: usize, height: usize) -> Vec<u8> {
        let mut out = frame(main, top, height);
        let side = frame(sidebar, top.min(10), height);
        for y in 0..height {
            let (from, to) = (y * WIDTH * 4, y * WIDTH * 4 + 8 * 4);
            out[from..to].copy_from_slice(&side[from..to]);
        }
        out
    }

    #[test]
    fn a_sidebar_that_scrolls_on_its_own_does_not_stop_the_stitching() {
        let main = page(400);
        let sidebar: Vec<u8> = page(400).iter().map(|byte| byte.wrapping_add(77)).collect();
        for shift in [30, 60, 90] {
            let mut stitcher =
                Stitcher::new(WIDTH, 160, own_scrolling_sidebar(&main, &sidebar, 0, 160));
            assert_eq!(
                stitcher.push_manual(own_scrolling_sidebar(&main, &sidebar, shift, 160)),
                Some(shift as isize),
                "shift {shift}"
            );
        }
    }
    /// Values nudged by a few levels, as when scrolled text is rasterized slightly differently.
    fn noisy(mut pixels: Vec<u8>, amplitude: i32, mut seed: u64) -> Vec<u8> {
        for (i, byte) in pixels.iter_mut().enumerate() {
            if i % 4 == 3 {
                continue;
            }
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let nudge = (seed % (2 * amplitude as u64 + 1)) as i32 - amplitude;
            *byte = (i32::from(*byte) + nudge).clamp(0, 255) as u8;
        }
        pixels
    }

    /// Like real content, neighboring rows look alike (blocks of four rows).
    fn smooth_page(rows: usize) -> Vec<u8> {
        let mut page = Vec::new();
        for y in 0..rows {
            let block = y / 4;
            for x in 0..WIDTH {
                let value = (block * 37 + x * 9 + (block * block) % 17 * 5) as u8;
                page.extend_from_slice(&[value, value.wrapping_mul(3), value ^ 0x5a, 255]);
            }
        }
        page
    }

    #[test]
    fn frames_that_differ_slightly_are_still_stitched() {
        let page = smooth_page(500);
        let mut stitcher = Stitcher::new(WIDTH, 200, noisy(frame(&page, 0, 200), 3, 1));
        let mut top = 0;
        for step in [40, 70, 55, 90] {
            top += step;
            let next = noisy(frame(&page, top, 200), 3, top as u64 + 9);
            assert_eq!(
                stitcher.push_manual(next),
                Some(step as isize),
                "step {step}"
            );
            assert_eq!(stitcher.last_method(), "soft");
        }
        assert_eq!(stitcher.total_rows(), top + 200);
    }
}
