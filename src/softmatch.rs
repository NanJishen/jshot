//! Tolerant scroll alignment by mean absolute pixel difference.
//!
//! `stitch` compares rows by exact fingerprints, which is precise but gives up as soon as
//! scrolling changes a few pixel values (text re-rasterized at another sub-pixel phase, dithering,
//! a blinking caret, GPU compositing). This module finds the shift that makes two frames *look*
//! the same: a coarse search over a 64-column sample of every row, then an exact comparison of the
//! best candidates. The approach follows the stitcher of the Koma screenshot tool (MIT): sticky
//! header/footer detection, "active column" detection for panes that do not scroll (sidebars,
//! scrollbars), a search seeded with the previous shift, and a runner-up check against repetitive
//! lists.
const SIG_COLS: usize = 64;

struct Sig {
    rgb: [u8; SIG_COLS * 3],
    energy: u32,
}

/// Luma of a BGRA pixel's color bytes.
fn luma(b: u8, g: u8, r: u8) -> i32 {
    (i32::from(r) * 77 + i32::from(g) * 150 + i32::from(b) * 29) >> 8
}

fn row_energy(rgb: &[u8; SIG_COLS * 3], col0: usize, col1: usize) -> u32 {
    if col1 < col0 + 2 {
        return 0;
    }
    let at = |i: usize| luma(rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]);
    let mut previous = at(col0);
    let mut energy = 0;
    for i in col0 + 1..col1 {
        let l = at(i);
        energy += (l - previous).unsigned_abs();
        previous = l;
    }
    energy
}

fn energy_range(sig: &Sig, col0: usize, col1: usize) -> u32 {
    if col0 == 0 && col1 >= SIG_COLS {
        sig.energy
    } else {
        row_energy(&sig.rgb, col0, col1)
    }
}

/// Mean difference per channel of two sampled rows over `col0..col1`, and the largest
/// per-column difference.
fn row_diff(a: &Sig, b: &Sig, col0: usize, col1: usize) -> (f64, u32) {
    if col1 <= col0 {
        return (0., 0);
    }
    let (mut sum, mut worst) = (0u32, 0u32);
    for i in col0 * 3..col1 * 3 {
        if i % 3 == 0 {
            let d = u32::from(a.rgb[i].abs_diff(b.rgb[i]))
                + u32::from(a.rgb[i + 1].abs_diff(b.rgb[i + 1]))
                + u32::from(a.rgb[i + 2].abs_diff(b.rgb[i + 2]));
            sum += d;
            worst = worst.max(d);
        }
    }
    (f64::from(sum) / ((col1 - col0) * 3) as f64, worst / 3)
}

struct Frames<'a> {
    prev: &'a [u8],
    next: &'a [u8],
    width: usize,
    height: usize,
    xs: [usize; SIG_COLS],
    x0: usize,
    x1: usize,
    prev_sigs: Vec<Sig>,
    next_sigs: Vec<Sig>,
}

fn signatures(frame: &[u8], width: usize, height: usize, xs: &[usize; SIG_COLS]) -> Vec<Sig> {
    (0..height)
        .map(|y| {
            let row = &frame[y * width * 4..(y + 1) * width * 4];
            let mut rgb = [0u8; SIG_COLS * 3];
            for (i, &x) in xs.iter().enumerate() {
                rgb[i * 3..i * 3 + 3].copy_from_slice(&row[x * 4..x * 4 + 3]);
            }
            let energy = row_energy(&rgb, 0, SIG_COLS);
            Sig { rgb, energy }
        })
        .collect()
}

impl<'a> Frames<'a> {
    fn new(prev: &'a [u8], next: &'a [u8], width: usize, height: usize) -> Self {
        let x0 = 2.min(width / 8);
        let x1 = (x0 + 12).max(width.saturating_sub(24.min(4.max(width / 12))));
        let span = (x1 - x0).max(1);
        let mut xs = [0usize; SIG_COLS];
        for (i, x) in xs.iter_mut().enumerate() {
            *x = (x0 + i * span / SIG_COLS).min(width - 1);
        }
        Frames {
            prev,
            next,
            width,
            height,
            prev_sigs: signatures(prev, width, height, &xs),
            next_sigs: signatures(next, width, height, &xs),
            xs,
            x0,
            x1,
        }
    }

    /// Rows with almost no texture (a dark theme) need a lower bar to count as content.
    fn texture_threshold(&self) -> u32 {
        const DEFAULT_FLOOR: u32 = SIG_COLS as u32 * 3;
        const DARK_FLOOR: u32 = SIG_COLS as u32;
        let (mut y0, mut y1) = (self.height / 5, self.height - self.height / 5);
        if y1 < y0 + 16 {
            (y0, y1) = (0, self.height);
        }
        let (mut sampled, mut high) = (0, 0);
        for y in (y0..y1).step_by(4) {
            sampled += 1;
            high += usize::from(self.next_sigs[y].energy >= DEFAULT_FLOOR * 2);
        }
        if sampled > 0 && high * 10 < sampled {
            DARK_FLOOR
        } else {
            DEFAULT_FLOOR
        }
    }

    /// Rows at the top and bottom that are identical in both frames: sticky header and footer.
    fn sticky_bands(&self, col0: usize, col1: usize, min_texture: u32) -> (usize, usize) {
        let max_band = self.height * 38 / 100;
        if max_band < 8 {
            return (0, 0);
        }
        let scan = |from_bottom: bool| {
            let (mut identical, mut textured) = (0, false);
            for k in 0..max_band {
                let y = if from_bottom { self.height - 1 - k } else { k };
                let (mad, worst) = row_diff(&self.prev_sigs[y], &self.next_sigs[y], col0, col1);
                if mad > 2.0 || worst > 18 {
                    break;
                }
                if energy_range(&self.prev_sigs[y], col0, col1) >= min_texture {
                    textured = true;
                }
                identical = k + 1;
            }
            if textured && identical >= 8 {
                identical
            } else {
                0
            }
        };
        (scan(false), scan(true))
    }

    /// The scrolling part of the frame: between the sticky bands.
    fn scroll_window(&self, col0: usize, col1: usize, min_texture: u32) -> (usize, usize) {
        let (mut top, mut bottom) = self.sticky_bands(col0, col1, min_texture);
        let min_scroll = 48.max(self.height * 35 / 100);
        if self.height - bottom >= top + min_scroll {
            return (top, self.height - bottom);
        }
        if bottom > self.height / 3 {
            bottom = 0;
        }
        if top > self.height / 3 {
            top = 0;
        }
        if self.height - bottom < top + min_scroll {
            return (0, self.height);
        }
        (top, self.height - bottom)
    }

    /// Columns that actually change between the frames (left and right edges that stay put, a
    /// sidebar or a scrollbar, are cut off), as `(col0, col1, x0, x1)`.
    fn active_columns(&self, top: usize, bottom: usize) -> (usize, usize, usize, usize) {
        let whole = (0, SIG_COLS, self.x0, self.x1);
        if bottom < top + 32 {
            return whole;
        }
        let mut change = [0u64; SIG_COLS];
        let mut lows = [255u8; SIG_COLS];
        let mut highs = [0u8; SIG_COLS];
        let mut rows = 0u64;
        for y in (top..bottom).step_by(2) {
            let (a, b) = (&self.prev_sigs[y].rgb, &self.next_sigs[y].rgb);
            for i in 0..SIG_COLS {
                let o = i * 3;
                change[i] += u64::from(a[o].abs_diff(b[o]))
                    + u64::from(a[o + 1].abs_diff(b[o + 1]))
                    + u64::from(a[o + 2].abs_diff(b[o + 2]));
                let l = luma(a[o], a[o + 1], a[o + 2]) as u8;
                lows[i] = lows[i].min(l);
                highs[i] = highs[i].max(l);
            }
            rows += 1;
        }
        if rows == 0 {
            return whole;
        }
        let denominator = (rows * 3) as f64;
        let side = |from_right: bool, limit: usize| {
            let (mut count, mut textured) = (0, false);
            for k in 0..limit {
                let i = if from_right { SIG_COLS - 1 - k } else { k };
                if change[i] as f64 / denominator > 1.6 {
                    break;
                }
                if highs[i].saturating_sub(lows[i]) >= 18 {
                    textured = true;
                }
                count = k + 1;
            }
            if textured && count >= 4 {
                count
            } else {
                0
            }
        };
        let left = side(false, SIG_COLS);
        let right = side(true, SIG_COLS - left);
        let (col0, col1) = (left, SIG_COLS - right);
        if col1 - col0 < SIG_COLS * 35 / 100 || (col0 == 0 && col1 == SIG_COLS) {
            return whole;
        }
        let x0 = if col0 > 0 { self.xs[col0] } else { self.x0 };
        let x1 = if col1 < SIG_COLS {
            self.x1.min(self.xs[col1])
        } else {
            self.x1
        };
        if x1 < x0 + 24 {
            return whole;
        }
        (col0, col1, x0, x1)
    }

    /// Mean difference of the sampled rows over an overlap, giving up once it exceeds `limit`.
    fn coarse_error(
        &self,
        prev_start: usize,
        next_start: usize,
        overlap: usize,
        step: usize,
        cols: (usize, usize),
        limit: f64,
    ) -> Option<f64> {
        let (mut sum, mut count) = (0.0, 0usize);
        let mut k = 0;
        while k < overlap {
            let (mad, _) = row_diff(
                &self.prev_sigs[prev_start + k],
                &self.next_sigs[next_start + k],
                cols.0,
                cols.1,
            );
            sum += mad;
            count += 1;
            if limit > 0. && sum >= limit {
                return None;
            }
            k += step;
        }
        (count > 0).then(|| sum / count as f64)
    }

    /// Mean difference of real pixels over an overlap, weighted toward textured rows. Returns the
    /// error and the number of textured rows.
    fn exact_error(
        &self,
        (prev_start, next_start, overlap): (usize, usize, usize),
        cols: (usize, usize),
        x_range: (usize, usize),
        min_texture: u32,
        cutoff: f64,
    ) -> (f64, usize) {
        let (x0, x1) = x_range;
        if overlap == 0 || x1 <= x0 {
            return (255., 0);
        }
        let x_step = if x1 - x0 > 600 { 3 } else { 2 };
        let y_step = if overlap > 500 { 2 } else { 1 };
        let samples = (x1 - x0).div_ceil(x_step) * overlap.div_ceil(y_step) * 3;
        let max_total = (cutoff * samples as f64) as u64;
        let abort = cutoff < 250.;
        let (mut total, mut total_px, mut tex_total, mut tex_px) = (0u64, 0u64, 0u64, 0u64);
        let (mut tex_rows, mut checked) = (0usize, 0usize);
        let stride = self.width * 4;
        let mut k = 0;
        while k < overlap {
            let (py, ny) = (prev_start + k, next_start + k);
            let (p_row, n_row) = (&self.prev[py * stride..], &self.next[ny * stride..]);
            let (mut diff, mut px) = (0u64, 0u64);
            let mut x = x0;
            while x < x1 {
                let o = x * 4;
                diff += u64::from(p_row[o].abs_diff(n_row[o]))
                    + u64::from(p_row[o + 1].abs_diff(n_row[o + 1]))
                    + u64::from(p_row[o + 2].abs_diff(n_row[o + 2]));
                px += 1;
                x += x_step;
            }
            total += diff;
            total_px += px;
            if energy_range(&self.prev_sigs[py], cols.0, cols.1) >= min_texture
                || energy_range(&self.next_sigs[ny], cols.0, cols.1) >= min_texture
            {
                tex_rows += 1;
                tex_total += diff;
                tex_px += px;
            }
            checked += 1;
            if abort && checked & 15 == 0 && total > max_total {
                return (cutoff + 1., tex_rows);
            }
            k += y_step;
        }
        if total_px == 0 {
            return (255., 0);
        }
        let all = total as f64 / (total_px * 3) as f64;
        if tex_rows >= 8 && tex_px > 0 {
            (
                all * 0.35 + tex_total as f64 / (tex_px * 3) as f64 * 0.65,
                tex_rows,
            )
        } else {
            (all, tex_rows)
        }
    }
}

#[derive(Clone, Copy)]
struct Candidate {
    shift: usize,
    error: f64,
    textured: usize,
}

/// How far `next` is scrolled down relative to `prev` (same-sized BGRA frames), as
/// `(shift, top_fixed, bottom_fixed)`. `last_shift` is the previous accepted shift, tried first.
pub fn align_down(
    prev: &[u8],
    next: &[u8],
    width: usize,
    height: usize,
    last_shift: usize,
) -> Option<(usize, usize, usize)> {
    if width < 16
        || height < 16
        || prev.len() < width * height * 4
        || next.len() < width * height * 4
    {
        return None;
    }
    let f = Frames::new(prev, next, width, height);
    let min_texture = f.texture_threshold();
    let (mut top, mut bottom) = f.scroll_window(0, SIG_COLS, min_texture);
    let (col0, col1, x0, x1) = f.active_columns(top, bottom);
    let mut active_min = min_texture;
    if col0 > 0 || col1 < SIG_COLS {
        active_min = 16.max(min_texture * (col1 - col0) as u32 / SIG_COLS as u32);
        (top, bottom) = f.scroll_window(col0, col1, active_min);
    }
    let cols = (col0, col1);
    let scroll_h = bottom - top;
    let max_shift = scroll_h.checked_sub(24.max(scroll_h * 14 / 100))?;
    if max_shift < 2 {
        return None;
    }

    const MAX_CANDIDATES: usize = 8;
    // Coarse pass: every second shift, the previous shift first. Once eight candidates are known,
    // a probe is abandoned as soon as it cannot beat the eighth best.
    let order = (last_shift >= 2 && last_shift <= max_shift)
        .then_some(last_shift)
        .into_iter()
        .chain(
            (2..=max_shift)
                .step_by(2)
                .filter(|&shift| shift != last_shift),
        );
    let mut coarse: Vec<(usize, f64)> = Vec::new();
    let mut best_errors: Vec<f64> = Vec::with_capacity(MAX_CANDIDATES + 1);
    for shift in order {
        let overlap = scroll_h - shift;
        let step = if overlap > 360 { 3 } else { 2 };
        let limit = if best_errors.len() == MAX_CANDIDATES {
            best_errors[MAX_CANDIDATES - 1] * overlap.div_ceil(step) as f64
        } else {
            0.
        };
        if let Some(error) = f.coarse_error(top + shift, top, overlap, step, cols, limit) {
            coarse.push((shift, error));
            let at = best_errors
                .iter()
                .position(|&e| e > error)
                .unwrap_or(best_errors.len());
            best_errors.insert(at, error);
            best_errors.truncate(MAX_CANDIDATES);
        }
    }
    coarse.sort_by(|a, b| a.1.total_cmp(&b.1));
    coarse.truncate(MAX_CANDIDATES);
    let candidates: Vec<Candidate> = coarse
        .iter()
        .map(|&(shift, error)| Candidate {
            shift,
            error,
            textured: 0,
        })
        .collect();

    let mut tested: Vec<Candidate> = Vec::with_capacity(56);
    let (mut best_error, mut best_shift, mut best_textured) = (f64::MAX, 0usize, 0usize);
    let mut fine = |shift: usize, tested: &mut Vec<Candidate>| {
        if shift < 1 || shift > max_shift || tested.iter().any(|c| c.shift == shift) {
            return;
        }
        let cutoff = if best_error < 14. {
            18f64.max(best_error * 2.2 + 6.)
        } else {
            255.
        };
        let (error, textured) = f.exact_error(
            (top + shift, top, scroll_h - shift),
            cols,
            (x0, x1),
            active_min,
            cutoff,
        );
        if tested.len() < 56 {
            tested.push(Candidate {
                shift,
                error,
                textured,
            });
        }
        if error < best_error {
            (best_error, best_shift, best_textured) = (error, shift, textured);
        }
    };
    if last_shift > 0 {
        for d in [0isize, -1, 1] {
            fine((last_shift as isize + d).max(0) as usize, &mut tested);
        }
    }
    for c in &candidates {
        for d in -2isize..=2 {
            fine((c.shift as isize + d).max(0) as usize, &mut tested);
        }
    }
    for shift in 1..=4.min(max_shift) {
        fine(shift, &mut tested);
    }
    if best_shift == 0 {
        return None;
    }

    // Repetitive lists: among near-ties at least 8 px apart, prefer the one closest to the
    // previous shift.
    if last_shift > 0 && best_error <= 3.5 {
        let (min_error, original) = (best_error, best_shift);
        let mut distance = best_shift.abs_diff(last_shift);
        for c in &tested {
            if c.shift.abs_diff(original) >= 8 && c.error <= min_error + 0.15 && c.error <= 3.5 {
                let d = c.shift.abs_diff(last_shift);
                if d < distance {
                    (distance, best_shift, best_error, best_textured) =
                        (d, c.shift, c.error, c.textured);
                }
            }
        }
    }
    let second = tested
        .iter()
        .chain(candidates.iter())
        .filter(|c| c.shift.abs_diff(best_shift) >= 8)
        .map(|c| c.error)
        .fold(f64::MAX, f64::min);
    let second = if second == f64::MAX { 255. } else { second };

    let accepted = if best_error <= 7.5 {
        !(best_textured == 0 && second < 1.5)
    } else {
        best_error <= 14. && best_textured >= 4 && second >= best_error * 1.55 + 2.5
    };
    accepted.then_some((best_shift, top, height - bottom))
}
