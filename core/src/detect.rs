//! Pixel-heuristic UI box detection, edge extraction, and snapping.
//!
//! Every heuristic threshold in here is **frozen** at its calibrated 90/10
//! operating point: edge contrast (`EDGE_DIFF`), the filled-box colour
//! tolerance and row-fill/corner-fit tests in `filled.rs`, and the box
//! deduplication radius. They were calibrated to find ~90% of real UI boxes
//! while keeping false positives near 10%, so please do not retune them to
//! chase individual app theme quirks — a change that wins on one theme
//! reliably costs boxes somewhere else. The leftover edge cases are covered by
//! exact OS window geometry (`os.rs`) plus the manual crop/snap fallback in the
//! UI, both of which are deterministic and theme independent.

use crate::{Point, Rect, RgbaFrame};
use filled::detect_filled_boxes;
use os::detect_os_windows;
use std::ops::Range;

mod filled;
mod os;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxSource {
    Window,
    UiElement,
}

#[derive(Debug, Clone)]
pub struct DetectedBox {
    pub rect: Rect,
    pub label: Option<String>,
    pub source: BoxSource,
    pub fitted: bool,
}

impl DetectedBox {
    pub fn fit_to(&mut self, frame: &RgbaFrame) {
        if self.source == BoxSource::UiElement && !self.fitted {
            self.rect = fit_to_pixels(frame, self.rect);
            self.fitted = true;
        }
    }
}

#[derive(Debug, Clone)]
struct EdgeGrid {
    scale: u32,
    sw: usize,
    sh: usize,
    frame_w: u32,
    frame_h: u32,
    h_edge: Vec<u8>,
    v_edge: Vec<u8>,
    h_dilated: Vec<u8>,
    v_dilated: Vec<u8>,
    h_stride: usize,
    h_prefix: Vec<u32>,
    v_stride: usize,
    v_prefix: Vec<u32>,
}

impl EdgeGrid {
    fn from_frame(frame: &RgbaFrame) -> Option<Self> {
        if frame.width < 48 || frame.height < 48 {
            return None;
        }
        let scale: u32 = if frame.width.max(frame.height) > 1400 {
            2
        } else {
            1
        };
        let sw = (frame.width / scale) as usize;
        let sh = (frame.height / scale) as usize;
        if sw < 24 || sh < 24 {
            return None;
        }

        let fw = frame.width as usize;
        let fh = frame.height as usize;
        let s = scale as usize;

        let mut h_edge = vec![0u8; sw * sh];
        let mut v_edge = vec![0u8; sw * sh];

        // Full-resolution 1px adjacent RGB max-diff, max-pooled into (sw, sh) so
        // odd-coordinate 1px borders and subtle dark-mode panel seams are never skipped.
        // Rows/columns are walked per pooled cell so no division is needed per pixel:
        // pooled cell `gx` owns full-res columns `gx * s .. (gx + 1) * s` (clipped to
        // the frame, and never column 0, which has no left neighbour).
        let pixels = &frame.pixels;
        let row_bytes = fw * 4;
        let fy_end = (sh * s).min(fh);
        for fy in 1..fy_end {
            let gy = fy / s;
            let cur_row = fy * row_bytes;
            let up_row = (fy - 1) * row_bytes;
            let dst_row = gy * sw;
            'cols: for gx in 0..sw {
                for fx in (gx * s).max(1)..((gx + 1) * s).min(fw) {
                    let ci = cur_row + fx * 4;
                    let ui = up_row + fx * 4;
                    let li = ci - 4;
                    if ci + 2 >= pixels.len() {
                        break 'cols;
                    }
                    let cr = pixels[ci];
                    let cg = pixels[ci + 1];
                    let cb = pixels[ci + 2];

                    let gh = cr
                        .abs_diff(pixels[ui])
                        .max(cg.abs_diff(pixels[ui + 1]))
                        .max(cb.abs_diff(pixels[ui + 2]));
                    if gh >= EDGE_DIFF {
                        h_edge[dst_row + gx] = 1;
                    }

                    let gv = cr
                        .abs_diff(pixels[li])
                        .max(cg.abs_diff(pixels[li + 1]))
                        .max(cb.abs_diff(pixels[li + 2]));
                    if gv >= EDGE_DIFF {
                        v_edge[dst_row + gx] = 1;
                    }
                }
            }
        }

        let h_stride = sw + 1;
        let mut h_dilated = vec![0u8; sw * sh];
        let mut h_prefix = vec![0u32; sh * h_stride];
        for y in 0..sh {
            let mut acc = 0u32;
            let y0 = y.saturating_sub(1);
            let y1 = (y + 1).min(sh - 1);
            let dst_row = y * sw;
            let pre_row = y * h_stride;
            for x in 0..sw {
                let hit = (y0..=y1).any(|yy| h_edge[yy * sw + x] != 0);
                if hit {
                    h_dilated[dst_row + x] = 1;
                    acc += 1;
                }
                h_prefix[pre_row + x + 1] = acc;
            }
        }

        let v_stride = sh + 1;
        let mut v_dilated = vec![0u8; sw * sh];
        let mut v_prefix = vec![0u32; sw * v_stride];
        for x in 0..sw {
            let mut acc = 0u32;
            let x0 = x.saturating_sub(1);
            let x1 = (x + 1).min(sw - 1);
            let pre_col = x * v_stride;
            for y in 0..sh {
                let hit = (x0..=x1).any(|xx| v_edge[y * sw + xx] != 0);
                if hit {
                    v_dilated[y * sw + x] = 1;
                    acc += 1;
                }
                v_prefix[pre_col + y + 1] = acc;
            }
        }

        Some(Self {
            scale,
            sw,
            sh,
            frame_w: frame.width,
            frame_h: frame.height,
            h_edge,
            v_edge,
            h_dilated,
            v_dilated,
            h_stride,
            h_prefix,
            v_stride,
            v_prefix,
        })
    }

    fn real_edge(&self, frame: &RgbaFrame, axis: Axis, seg: Seg) -> f32 {
        let scale = self.scale as usize;
        let at = (seg.pos * scale) as f32;
        let span = (seg.start * scale) as f32..(seg.end * scale) as f32;
        nearest_real_edge(frame, axis, at, span).unwrap_or(at)
    }

    #[inline]
    fn h_support(&self, y: usize, x0: usize, x1: usize) -> f32 {
        if x1 <= x0 || y >= self.sh {
            return 0.0;
        }
        let ex0 = x0.min(self.sw);
        let ex1 = x1.min(self.sw);
        if ex1 <= ex0 {
            return 0.0;
        }
        let row = y * self.h_stride;
        let sum = self.h_prefix[row + ex1] - self.h_prefix[row + ex0];
        sum as f32 / (ex1 - ex0) as f32
    }

    #[inline]
    fn v_support(&self, x: usize, y0: usize, y1: usize) -> f32 {
        if y1 <= y0 || x >= self.sw {
            return 0.0;
        }
        let ey0 = y0.min(self.sh);
        let ey1 = y1.min(self.sh);
        if ey1 <= ey0 {
            return 0.0;
        }
        let col = x * self.v_stride;
        let sum = self.v_prefix[col + ey1] - self.v_prefix[col + ey0];
        sum as f32 / (ey1 - ey0) as f32
    }

    fn has_loose_corner(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
        const PAST: usize = 3;
        let ix = 8.min((x1 - x0) / 4).max(1);
        let iy = 8.min((y1 - y0) / 4).max(1);
        let missing = |support: f32| support < 0.5;
        let runs_on = |support: f32| support >= 0.9;
        [(x0, y0), (x1, y0), (x0, y1), (x1, y1)]
            .into_iter()
            .any(|(x, y)| {
                let (near_x, past_x) = if x == x0 {
                    (x..x + ix, x.saturating_sub(PAST)..x)
                } else {
                    (x - ix..x, x + 1..x + 1 + PAST)
                };
                let (near_y, past_y) = if y == y0 {
                    (y..y + iy, y.saturating_sub(PAST)..y)
                } else {
                    (y - iy..y, y + 1..y + 1 + PAST)
                };
                missing(self.v_support(x, near_y.start, near_y.end))
                    && runs_on(self.h_support(y, past_x.start, past_x.end))
                    || missing(self.h_support(y, near_x.start, near_x.end))
                        && runs_on(self.v_support(x, past_y.start, past_y.end))
            })
    }

    fn trace_h_run(&self, y: usize, cx: usize) -> Seg {
        let row = y * self.sw;
        let mut start = cx;
        let mut gap = 0usize;
        let mut x = cx;
        while x > 0 {
            x -= 1;
            if self.h_dilated[row + x] != 0 {
                start = x;
                gap = 0;
            } else {
                gap += 1;
                if gap > 1 {
                    break;
                }
            }
        }
        let mut end = cx + 1;
        gap = 0;
        let mut x = cx + 1;
        while x < self.sw {
            if self.h_dilated[row + x] != 0 {
                end = x + 1;
                gap = 0;
            } else {
                gap += 1;
                if gap > 1 {
                    break;
                }
            }
            x += 1;
        }
        Seg { pos: y, start, end }
    }

    fn trace_v_run(&self, x: usize, cy: usize) -> Seg {
        let mut start = cy;
        let mut gap = 0usize;
        let mut y = cy;
        while y > 0 {
            y -= 1;
            if self.v_dilated[y * self.sw + x] != 0 {
                start = y;
                gap = 0;
            } else {
                gap += 1;
                if gap > 1 {
                    break;
                }
            }
        }
        let mut end = cy + 1;
        gap = 0;
        let mut y = cy + 1;
        while y < self.sh {
            if self.v_dilated[y * self.sw + x] != 0 {
                end = y + 1;
                gap = 0;
            } else {
                gap += 1;
                if gap > 1 {
                    break;
                }
            }
            y += 1;
        }
        Seg { pos: x, start, end }
    }

    /// Ultra-fast cursor-local raycast to find enclosing UI boxes, settings panels,
    /// cards, dialogs, and T-junction split panes around `p`.
    fn enclosing_boxes_at(&self, p: Point) -> Vec<DetectedBox> {
        let sx =
            ((p.x / self.scale as f32).floor() as isize).clamp(1, self.sw as isize - 2) as usize;
        let sy =
            ((p.y / self.scale as f32).floor() as isize).clamp(1, self.sh as isize - 2) as usize;

        let push_dedup_run = |runs: &mut Vec<Seg>, seg: Seg| {
            if let Some(last) = runs.last_mut()
                && seg.pos.abs_diff(last.pos) <= 2
            {
                if seg.len() > last.len() {
                    *last = seg;
                }
                return;
            }
            runs.push(seg);
        };

        let mut top_runs = Vec::with_capacity(10);
        for y in (1..=sy).rev() {
            if self.h_dilated[y * self.sw + sx] != 0 {
                let seg = self.trace_h_run(y, sx);
                if seg.len() >= 14 {
                    push_dedup_run(&mut top_runs, seg);
                    if top_runs.len() >= 10 {
                        break;
                    }
                }
            }
        }

        let mut bot_runs = Vec::with_capacity(10);
        for y in sy..self.sh - 1 {
            if self.h_dilated[y * self.sw + sx] != 0 {
                let seg = self.trace_h_run(y, sx);
                if seg.len() >= 14 {
                    push_dedup_run(&mut bot_runs, seg);
                    if bot_runs.len() >= 10 {
                        break;
                    }
                }
            }
        }

        let mut left_runs = Vec::with_capacity(10);
        for x in (1..=sx).rev() {
            if self.v_dilated[sy * self.sw + x] != 0 {
                let seg = self.trace_v_run(x, sy);
                if seg.len() >= 10 {
                    push_dedup_run(&mut left_runs, seg);
                    if left_runs.len() >= 10 {
                        break;
                    }
                }
            }
        }

        let mut right_runs = Vec::with_capacity(10);
        for x in sx..self.sw - 1 {
            if self.v_dilated[sy * self.sw + x] != 0 {
                let seg = self.trace_v_run(x, sy);
                if seg.len() >= 10 {
                    push_dedup_run(&mut right_runs, seg);
                    if right_runs.len() >= 10 {
                        break;
                    }
                }
            }
        }

        let scale_f = self.scale as f32;
        let max_full_w = self.frame_w as f32 - 6.0;
        let max_full_h = self.frame_h as f32 - 6.0;
        let mut found = Vec::new();

        let mut try_accept =
            |x0: usize, y0: usize, x1: usize, y1: usize, min_side: f32, min_avg: f32| {
                if x1 <= x0 || y1 <= y0 {
                    return;
                }
                if sx < x0 || sx > x1 || sy < y0 || sy > y1 {
                    return;
                }
                let rw = (x1 - x0) as f32 * scale_f;
                let rh = (y1 - y0) as f32 * scale_f;
                if rw < 28.0 || rh < 20.0 {
                    return;
                }
                if rw > max_full_w && rh > max_full_h {
                    return;
                }
                let ix = 8.min((x1 - x0) / 4);
                let iy = 8.min((y1 - y0) / 4);
                let st = self.h_support(y0, x0 + ix, x1 - ix);
                let sb = self.h_support(y1, x0 + ix, x1 - ix);
                let sl = self.v_support(x0, y0 + iy, y1 - iy);
                let sr = self.v_support(x1, y0 + iy, y1 - iy);
                let min_s = st.min(sb).min(sl).min(sr);
                let avg_s = (st + sb + sl + sr) * 0.25;
                if min_s >= min_side && avg_s >= min_avg && !self.has_loose_corner(x0, y0, x1, y1) {
                    found.push(DetectedBox {
                        rect: Rect::new(x0 as f32 * scale_f, y0 as f32 * scale_f, rw, rh),
                        label: None,
                        source: BoxSource::UiElement,
                        fitted: false,
                    });
                }
            };

        // Family 1: H-run pairs (top, bot) with optional snap to nearby crisp V-runs.
        for t in &top_runs {
            for b in &bot_runs {
                if b.pos <= t.pos {
                    continue;
                }
                let x0 = t.start.max(b.start);
                let x1 = t.end.min(b.end);
                if x1 <= x0 || x1 - x0 < 14 {
                    continue;
                }
                try_accept(x0, t.pos, x1, b.pos, 0.70, 0.78);
                let snapped_l = left_runs
                    .iter()
                    .find(|l| l.pos.abs_diff(x0) <= 8)
                    .map(|l| l.pos)
                    .unwrap_or(x0);
                let snapped_r = right_runs
                    .iter()
                    .find(|r| r.pos.abs_diff(x1) <= 8)
                    .map(|r| r.pos)
                    .unwrap_or(x1);
                if snapped_l != x0 || snapped_r != x1 {
                    try_accept(snapped_l, t.pos, snapped_r, b.pos, 0.70, 0.78);
                }
            }
        }

        // Family 2: V-run pairs (left, right) with optional snap to nearby crisp H-runs.
        for l in &left_runs {
            for r in &right_runs {
                if r.pos <= l.pos {
                    continue;
                }
                let y0 = l.start.max(r.start);
                let y1 = l.end.min(r.end);
                if y1 <= y0 || y1 - y0 < 10 {
                    continue;
                }
                try_accept(l.pos, y0, r.pos, y1, 0.70, 0.78);
                let snapped_t = top_runs
                    .iter()
                    .find(|t| t.pos.abs_diff(y0) <= 8)
                    .map(|t| t.pos)
                    .unwrap_or(y0);
                let snapped_b = bot_runs
                    .iter()
                    .find(|b| b.pos.abs_diff(y1) <= 8)
                    .map(|b| b.pos)
                    .unwrap_or(y1);
                if snapped_t != y0 || snapped_b != y1 {
                    try_accept(l.pos, snapped_t, r.pos, snapped_b, 0.70, 0.78);
                }
            }
        }

        // Family 3: T-junction / split-pane cross pairs (l, r) x (t, b).
        let t_lim = top_runs.len().min(6);
        let b_lim = bot_runs.len().min(6);
        let l_lim = left_runs.len().min(6);
        let r_lim = right_runs.len().min(6);
        for l in &left_runs[..l_lim] {
            for r in &right_runs[..r_lim] {
                if r.pos <= l.pos {
                    continue;
                }
                for t in &top_runs[..t_lim] {
                    if t.start > r.pos || t.end < l.pos {
                        continue;
                    }
                    for b in &bot_runs[..b_lim] {
                        if b.pos <= t.pos || b.start > r.pos || b.end < l.pos {
                            continue;
                        }
                        if l.start > b.pos || l.end < t.pos || r.start > b.pos || r.end < t.pos {
                            continue;
                        }
                        try_accept(l.pos, t.pos, r.pos, b.pos, 0.75, 0.82);
                    }
                }
            }
        }

        found
    }

    fn detect_global_boxes_and_edges(
        &self,
        frame: &RgbaFrame,
    ) -> (Vec<DetectedBox>, Vec<f32>, Vec<f32>) {
        let mut h_segs = extract_h_segments(&self.h_edge, self.sw, self.sh, 20);
        let mut v_segs = extract_v_segments(&self.v_edge, self.sw, self.sh, 20);

        h_segs = cluster_segments(h_segs, 2);
        v_segs = cluster_segments(v_segs, 2);

        let scale_f = self.scale as f32;
        let min_v_edge_len = (self.sh / 10).max(20);
        let min_h_edge_len = (self.sw / 10).max(20);

        let mut v_edges = Vec::with_capacity(v_segs.len());
        for seg in &v_segs {
            if seg.len() >= min_v_edge_len {
                v_edges.push(self.real_edge(frame, Axis::X, *seg));
            }
        }
        let mut h_edges = Vec::with_capacity(h_segs.len());
        for seg in &h_segs {
            if seg.len() >= min_h_edge_len {
                h_edges.push(self.real_edge(frame, Axis::Y, *seg));
            }
        }

        // Keep both longest structural segments and medium card segments.
        h_segs.sort_by_key(|seg| std::cmp::Reverse(seg.len()));
        v_segs.sort_by_key(|seg| std::cmp::Reverse(seg.len()));
        h_segs.truncate(220);
        v_segs.truncate(220);

        let min_support = 0.72_f32;
        let mut out = Vec::new();
        let check_rect = |x0: usize, y0: usize, x1: usize, y1: usize| -> bool {
            if x1 <= x0 + 20 || y1 <= y0 + 18 {
                return false;
            }
            let inset_x = 8.min((x1 - x0) / 4);
            let inset_y = 8.min((y1 - y0) / 4);
            self.h_support(y0, x0 + inset_x, x1 - inset_x) >= min_support
                && self.h_support(y1, x0 + inset_x, x1 - inset_x) >= min_support
                && self.v_support(x0, y0 + inset_y, y1 - inset_y) >= min_support
                && self.v_support(x1, y0 + inset_y, y1 - inset_y) >= min_support
        };

        let max_full_w = self.frame_w as f32 - 6.0;
        let max_full_h = self.frame_h as f32 - 6.0;
        let mut push_if_valid = |x0: usize, y0: usize, x1: usize, y1: usize| {
            let rx = x0 as f32 * scale_f;
            let ry = y0 as f32 * scale_f;
            let rw = (x1 - x0) as f32 * scale_f;
            let rh = (y1 - y0) as f32 * scale_f;
            if rw < 36.0 || rh < 32.0 {
                return;
            }
            if rw > max_full_w && rh > max_full_h {
                return;
            }
            out.push(DetectedBox {
                rect: Rect::new(rx, ry, rw, rh),
                label: None,
                source: BoxSource::UiElement,
                fitted: false,
            });
        };

        for i in 0..h_segs.len() {
            let a = h_segs[i];
            for b in &h_segs[i + 1..] {
                let (top, bot) = if a.pos < b.pos { (a, *b) } else { (*b, a) };
                if bot.pos - top.pos < 18 {
                    continue;
                }
                let x0 = top.start.max(bot.start);
                let x1 = top.end.min(bot.end);
                if x1 <= x0 || x1 - x0 < 20 {
                    continue;
                }
                let min_len = top.len().min(bot.len()) as f32;
                if (x1 - x0) as f32 / min_len < 0.72 {
                    continue;
                }
                if check_rect(x0, top.pos, x1, bot.pos) {
                    push_if_valid(x0, top.pos, x1, bot.pos);
                }
            }
        }

        for i in 0..v_segs.len() {
            let a = v_segs[i];
            for b in &v_segs[i + 1..] {
                let (left, right) = if a.pos < b.pos { (a, *b) } else { (*b, a) };
                if right.pos - left.pos < 20 {
                    continue;
                }
                let y0 = left.start.max(right.start);
                let y1 = left.end.min(right.end);
                if y1 <= y0 || y1 - y0 < 18 {
                    continue;
                }
                let min_len = left.len().min(right.len()) as f32;
                if (y1 - y0) as f32 / min_len < 0.72 {
                    continue;
                }
                if check_rect(left.pos, y0, right.pos, y1) {
                    push_if_valid(left.pos, y0, right.pos, y1);
                }
            }
        }

        (out, v_edges, h_edges)
    }
}

const EDGE_DIFF: u8 = 8;
const EDGE_REACH: i32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    X,
    Y,
}

fn is_real_edge(frame: &RgbaFrame, axis: Axis, at: i32, span: &Range<f32>) -> bool {
    let (limit, side) = match axis {
        Axis::X => (frame.width, frame.height),
        Axis::Y => (frame.height, frame.width),
    };
    let from = span.start.max(0.0) as u32;
    let to = (span.end.max(0.0) as u32).min(side);
    if at < 1 || at as u32 >= limit || to <= from {
        return false;
    }
    let inset = 8.min((to - from) / 4);
    let (from, to, at) = (from + inset, to - inset, at as u32);
    let pixel = |across, along| match axis {
        Axis::X => frame.pixel_at(across, along),
        Axis::Y => frame.pixel_at(along, across),
    };
    let step = ((to - from) / 256).max(1);
    let (mut hits, mut total) = (0u32, 0u32);
    for along in (from..to).step_by(step as usize) {
        let (Some(a), Some(b)) = (pixel(at - 1, along), pixel(at, along)) else {
            continue;
        };
        total += 1;
        hits += u32::from((0..3).any(|c| a[c].abs_diff(b[c]) >= EDGE_DIFF));
    }
    hits * 10 >= total * 7
}

fn nearest_real_edge(frame: &RgbaFrame, axis: Axis, at: f32, span: Range<f32>) -> Option<f32> {
    let at = at as i32;
    (0..=EDGE_REACH)
        .flat_map(|away| [at + away, at - away])
        .find(|&edge| is_real_edge(frame, axis, edge, &span))
        .map(|edge| edge as f32)
}

fn outer_edge(frame: &RgbaFrame, axis: Axis, at: f32, span: Range<f32>, outward: i32) -> f32 {
    let Some(mut edge) = nearest_real_edge(frame, axis, at, span.clone()) else {
        return at;
    };
    for _ in 0..2 {
        let next = [1, 2]
            .into_iter()
            .map(|away| edge as i32 + away * outward)
            .find(|&next| is_real_edge(frame, axis, next, &span));
        match next {
            Some(next) => edge = next as f32,
            None => break,
        }
    }
    let limit = match axis {
        Axis::X => frame.width,
        Axis::Y => frame.height,
    } as f32;
    match outward {
        -1 if edge <= 2.0 => 0.0,
        1 if edge >= limit - 2.0 => limit,
        _ => edge,
    }
}

fn fit_to_pixels(frame: &RgbaFrame, r: Rect) -> Rect {
    let left = outer_edge(frame, Axis::X, r.x, r.y..r.bottom(), -1);
    let right = outer_edge(frame, Axis::X, r.right(), r.y..r.bottom(), 1);
    let top = outer_edge(frame, Axis::Y, r.y, r.x..r.right(), -1);
    let bottom = outer_edge(frame, Axis::Y, r.bottom(), r.x..r.right(), 1);
    Rect::new(left, top, right - left, bottom - top)
}

#[derive(Debug, Clone, Default)]
pub struct SnapMap {
    /// Detected boxes sorted smallest-area first (innermost UI cards before outer windows).
    pub boxes: Vec<DetectedBox>,
    /// Sorted, deduplicated vertical edge coordinates (in image pixel space).
    pub v_edges: Vec<f32>,
    /// Sorted, deduplicated horizontal edge coordinates (in image pixel space).
    pub h_edges: Vec<f32>,
    grid: Option<EdgeGrid>,
}

impl SnapMap {
    pub fn has_data(&self) -> bool {
        self.grid.is_some() || !self.boxes.is_empty()
    }

    /// `live` is false for an opened picture, which shows none of the windows open right now.
    pub fn detect(frame: &RgbaFrame, desktop: Option<Rect>, live: bool) -> Self {
        let mut combined = if live {
            detect_os_windows(desktop, frame.width, frame.height)
        } else {
            Vec::new()
        };
        let grid = EdgeGrid::from_frame(frame);
        let (extra_v, extra_h) = if let Some(ref g) = grid {
            let (visual, gv, gh) = g.detect_global_boxes_and_edges(frame);
            combined.extend(visual);
            (gv, gh)
        } else {
            (Vec::new(), Vec::new())
        };
        build_snap_map(combined, extra_v, extra_h, grid, frame)
    }

    /// Return all detected boxes enclosing `p` (combining OS windows, global UI boxes,
    /// and on-demand cursor-local raycast boxes), deduplicated and sorted smallest-first.
    pub fn boxes_at(&self, p: Point) -> Vec<DetectedBox> {
        // `filter().cloned().collect()` has no size hint, so reserve up front:
        // the enclosing boxes from the grid are few and the hit rate is high.
        let mut candidates: Vec<DetectedBox> = Vec::with_capacity(self.boxes.len());
        candidates.extend(self.boxes.iter().filter(|b| b.rect.contains(p)).cloned());
        if let Some(ref grid) = self.grid {
            candidates.extend(grid.enclosing_boxes_at(p));
        }
        dedup_and_sort_boxes(candidates, 10.0)
    }

    pub fn snap_x(&self, x: f32, threshold: f32) -> Option<f32> {
        nearest_edge(&self.v_edges, x, threshold)
    }

    pub fn snap_y(&self, y: f32, threshold: f32) -> Option<f32> {
        nearest_edge(&self.h_edges, y, threshold)
    }
}

fn dedup_and_sort_boxes(candidates: Vec<DetectedBox>, tol: f32) -> Vec<DetectedBox> {
    let mut deduped: Vec<DetectedBox> = Vec::with_capacity(candidates.len());
    for cand in candidates {
        if let Some(existing) = deduped
            .iter_mut()
            .find(|e| boxes_similar(e.rect, cand.rect, tol))
        {
            if existing.source != BoxSource::Window && cand.source == BoxSource::Window {
                *existing = cand;
            }
        } else {
            deduped.push(cand);
        }
    }
    deduped.sort_by(|a, b| {
        let area_a = a.rect.w * a.rect.h;
        let area_b = b.rect.w * b.rect.h;
        area_a
            .partial_cmp(&area_b)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    deduped
}

fn build_snap_map(
    combined: Vec<DetectedBox>,
    extra_v: Vec<f32>,
    extra_h: Vec<f32>,
    grid: Option<EdgeGrid>,
    frame: &RgbaFrame,
) -> SnapMap {
    let mut combined = dedup_and_sort_boxes(combined, 8.0);
    drop_middle_ui_boxes(&mut combined);
    combined.splice(..0, detect_filled_boxes(frame));
    let mut boxes = dedup_and_sort_boxes(combined, 8.0);
    for found in &mut boxes {
        found.fit_to(frame);
    }

    let sides = |source: BoxSource, ends: fn(Rect) -> [f32; 2]| {
        boxes
            .iter()
            .rev()
            .filter(move |b| b.source == source)
            .flat_map(move |b| ends(b.rect))
    };
    let edges = |size: u32, ends: fn(Rect) -> [f32; 2], lines: Vec<f32>| {
        let exact = [0.0, size as f32]
            .into_iter()
            .chain(sides(BoxSource::Window, ends));
        merge_edges(
            exact.collect(),
            sides(BoxSource::UiElement, ends).chain(lines),
            4.0,
        )
    };
    let v_edges = edges(frame.width, |r| [r.x, r.right()], extra_v);
    let h_edges = edges(frame.height, |r| [r.y, r.bottom()], extra_h);

    SnapMap {
        boxes,
        v_edges,
        h_edges,
        grid,
    }
}

const SMALLEST_UI_BOXES: usize = 120;
const LARGEST_UI_BOXES: usize = 40;

fn drop_middle_ui_boxes(sorted: &mut Vec<DetectedBox>) {
    let is_ui = |b: &DetectedBox| b.source == BoxSource::UiElement;
    let total = sorted.iter().filter(|b| is_ui(b)).count();
    let mut seen = 0;
    sorted.retain(|b| {
        if !is_ui(b) {
            return true;
        }
        seen += 1;
        seen <= SMALLEST_UI_BOXES || seen + LARGEST_UI_BOXES > total
    });
}

fn boxes_similar(a: Rect, b: Rect, tol: f32) -> bool {
    (a.x - b.x).abs() <= tol
        && (a.y - b.y).abs() <= tol
        && (a.right() - b.right()).abs() <= tol
        && (a.bottom() - b.bottom()).abs() <= tol
}

fn merge_edges(exact: Vec<f32>, detected: impl Iterator<Item = f32>, tol: f32) -> Vec<f32> {
    let mut edges = exact;
    for edge in detected {
        if edges.iter().all(|kept| (kept - edge).abs() > tol) {
            edges.push(edge);
        }
    }
    edges.sort_by(f32::total_cmp);
    edges.dedup();
    edges
}

fn nearest_edge(edges: &[f32], value: f32, threshold: f32) -> Option<f32> {
    let idx = edges.partition_point(|e| *e < value);
    let mut best: Option<(f32, f32)> = None;
    for candidate_idx in [idx.saturating_sub(1), idx] {
        if let Some(&edge) = edges.get(candidate_idx) {
            let dist = (edge - value).abs();
            if dist <= threshold && best.is_none_or(|(_, d)| dist < d) {
                best = Some((edge, dist));
            }
        }
    }
    best.map(|(edge, _)| edge)
}

#[derive(Debug, Clone, Copy)]
struct Seg {
    pos: usize,
    start: usize,
    end: usize,
}

impl Seg {
    fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }
}

/// Pure-Rust fast visual UI card/box detector using full-res max-pooled axis-aligned edges.
pub fn detect_visual_boxes(frame: &RgbaFrame) -> Vec<DetectedBox> {
    let Some(grid) = EdgeGrid::from_frame(frame) else {
        return Vec::new();
    };
    let (boxes, _, _) = grid.detect_global_boxes_and_edges(frame);
    boxes
}

fn extract_h_segments(h_edge: &[u8], sw: usize, sh: usize, min_len: usize) -> Vec<Seg> {
    let mut segs = Vec::with_capacity(sh);
    for y in 1..sh - 1 {
        let row = y * sw;
        let mut x = 0;
        while x < sw {
            if h_edge[row + x] == 0 {
                x += 1;
                continue;
            }
            let start = x;
            let mut last = x;
            let mut gap = 0usize;
            x += 1;
            while x < sw {
                if h_edge[row + x] != 0 {
                    last = x;
                    gap = 0;
                } else {
                    gap += 1;
                    if gap > 1 {
                        break;
                    }
                }
                x += 1;
            }
            if last + 1 - start >= min_len {
                segs.push(Seg {
                    pos: y,
                    start,
                    end: last + 1,
                });
            }
        }
    }
    segs
}

fn extract_v_segments(v_edge: &[u8], sw: usize, sh: usize, min_len: usize) -> Vec<Seg> {
    let mut segs = Vec::with_capacity(sw);
    for x in 1..sw - 1 {
        let mut y = 0;
        while y < sh {
            if v_edge[y * sw + x] == 0 {
                y += 1;
                continue;
            }
            let start = y;
            let mut last = y;
            let mut gap = 0usize;
            y += 1;
            while y < sh {
                if v_edge[y * sw + x] != 0 {
                    last = y;
                    gap = 0;
                } else {
                    gap += 1;
                    if gap > 1 {
                        break;
                    }
                }
                y += 1;
            }
            if last + 1 - start >= min_len {
                segs.push(Seg {
                    pos: x,
                    start,
                    end: last + 1,
                });
            }
        }
    }
    segs
}

fn cluster_segments(mut segs: Vec<Seg>, pos_tol: usize) -> Vec<Seg> {
    segs.sort_by_key(|s| (s.pos, s.start));
    let mut out: Vec<Seg> = Vec::with_capacity(segs.len());
    for seg in segs {
        let merged = out.iter_mut().find(|existing| {
            if existing.pos.abs_diff(seg.pos) > pos_tol {
                return false;
            }
            let ox0 = existing.start.max(seg.start);
            let ox1 = existing.end.min(seg.end);
            if ox1 <= ox0 {
                return false;
            }
            let min_len = existing.len().min(seg.len()) as f32;
            (ox1 - ox0) as f32 / min_len >= 0.70
        });
        if let Some(existing) = merged {
            if seg.len() > existing.len() {
                *existing = seg;
            }
        } else {
            out.push(seg);
        }
    }
    out
}
