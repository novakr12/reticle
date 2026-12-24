use crate::{Point, Rect, RgbaFrame};
use std::collections::HashMap;
use std::ops::Range;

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
        let pixels = &frame.pixels;
        let row_bytes = fw * 4;
        for fy in 1..fh {
            let gy = fy / s;
            if gy >= sh {
                break;
            }
            let cur_row = fy * row_bytes;
            let up_row = (fy - 1) * row_bytes;
            let dst_row = gy * sw;
            for fx in 1..fw {
                let gx = fx / s;
                if gx >= sw {
                    break;
                }
                let ci = cur_row + fx * 4;
                let ui = up_row + fx * 4;
                let li = ci - 4;
                if ci + 2 >= pixels.len() {
                    break;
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

        let mut v_edges = Vec::new();
        for seg in &v_segs {
            if seg.len() >= min_v_edge_len {
                v_edges.push(self.real_edge(frame, Axis::X, *seg));
            }
        }
        let mut h_edges = Vec::new();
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

const SAME_COLOR: u8 = 2;
const MIN_RUN: u32 = 4;
const CORNER_AREA: f32 = 1.0 - std::f32::consts::FRAC_PI_4;

struct ColorRun {
    y: u32,
    start: u32,
    end: u32,
    color: [u8; 3],
}

fn color_runs(frame: &RgbaFrame) -> Vec<ColorRun> {
    let mut runs = Vec::new();
    let row_bytes = frame.width as usize * 4;
    for (y, row) in frame.pixels.chunks_exact(row_bytes).enumerate() {
        let mut start = 0;
        let mut color = [row[0], row[1], row[2]];
        for x in 1..=frame.width {
            let next = row
                .get(x as usize * 4..x as usize * 4 + 3)
                .map(|px| [px[0], px[1], px[2]]);
            if next.is_some_and(|next| same_color(next, color)) {
                continue;
            }
            if x - start >= MIN_RUN {
                runs.push(ColorRun {
                    y: y as u32,
                    start,
                    end: x,
                    color,
                });
            }
            start = x;
            color = next.unwrap_or(color);
        }
    }
    runs
}

fn same_color(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3).all(|c| a[c].abs_diff(b[c]) <= SAME_COLOR)
}

fn find_root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

fn join_runs(runs: &[ColorRun]) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..runs.len() as u32).collect();
    let mut above = 0;
    for (i, run) in runs.iter().enumerate() {
        while runs[above].y + 1 < run.y
            || runs[above].y + 1 == run.y && runs[above].end <= run.start
        {
            above += 1;
        }
        let touching = runs[above..i]
            .iter()
            .take_while(|up| up.y < run.y && up.start < run.end);
        for (offset, up) in touching.enumerate() {
            if same_color(up.color, run.color) {
                let a = find_root(&mut parent, (above + offset) as u32);
                let b = find_root(&mut parent, i as u32);
                parent[b.max(a) as usize] = a.min(b);
            }
        }
    }
    (0..parent.len() as u32)
        .map(|i| find_root(&mut parent, i))
        .collect()
}

#[derive(Clone, Copy)]
struct AreaRow {
    start: u32,
    end: u32,
    filled: u32,
}

struct Area {
    top: u32,
    rows: Vec<AreaRow>,
}

impl Area {
    fn sides(&self) -> (u32, u32) {
        self.rows.iter().fold((u32::MAX, 0), |(left, right), row| {
            (left.min(row.start), right.max(row.end))
        })
    }

    fn as_round_rect(&self) -> Option<(Rect, f32)> {
        let (left, right) = self.sides();
        let (w, h) = ((right - left) as f32, self.rows.len() as f32);
        if w < 24.0 || h < 16.0 {
            return None;
        }
        let closed = |row: &AreaRow| row.filled * 10 >= (row.end - row.start) * 7;
        let ends = [&self.rows[0], &self.rows[self.rows.len() - 1]];
        if !ends.into_iter().all(closed) {
            return None;
        }

        let half = self.rows.len() / 2;
        let from_left: Vec<f32> = self.rows.iter().map(|r| (r.start - left) as f32).collect();
        let from_right: Vec<f32> = self.rows.iter().map(|r| (right - r.end) as f32).collect();
        let mut largest = 0.0_f32;
        let mut fitting = 0;
        for gaps in [&from_left, &from_right] {
            let upper: Vec<f32> = gaps[..half].to_vec();
            let lower: Vec<f32> = gaps[half..].iter().rev().copied().collect();
            for corner in [upper, lower] {
                let radius = (corner.iter().sum::<f32>() / CORNER_AREA).sqrt();
                if radius > w.min(h) * 0.5 + 2.0 {
                    return None;
                }
                largest = largest.max(radius);
                fitting += corner
                    .iter()
                    .enumerate()
                    .filter(|(row, gap)| (corner_gap(radius, *row) - **gap).abs() <= 2.0)
                    .count();
            }
        }
        (fitting * 10 >= self.rows.len() * 2 * 9)
            .then(|| (Rect::new(left as f32, self.top as f32, w, h), largest))
    }
}

fn corner_gap(radius: f32, row: usize) -> f32 {
    let up = radius - (row as f32 + 0.5);
    if up <= 0.0 {
        0.0
    } else {
        radius - (radius * radius - up * up).max(0.0).sqrt()
    }
}

fn detect_filled_boxes(frame: &RgbaFrame) -> Vec<DetectedBox> {
    if frame.width == 0 || frame.pixels.len() < frame.width as usize * frame.height as usize * 4 {
        return Vec::new();
    }
    let runs = color_runs(frame);
    let roots = join_runs(&runs);
    let mut areas: HashMap<u32, Area> = HashMap::new();
    for (run, root) in runs.iter().zip(roots) {
        let area = areas.entry(root).or_insert_with(|| Area {
            top: run.y,
            rows: Vec::new(),
        });
        let filled = run.end - run.start;
        match area.rows.get_mut((run.y - area.top) as usize) {
            Some(row) => {
                row.end = run.end;
                row.filled += filled;
            }
            None => area.rows.push(AreaRow {
                start: run.start,
                end: run.end,
                filled,
            }),
        }
    }
    areas
        .into_values()
        .filter_map(|area| area.as_round_rect())
        .map(|(rect, radius)| fit_round_rect(frame, rect, radius))
        .filter(|r| r.w >= 28.0 && r.h >= 20.0)
        .filter(|r| r.w <= frame.width as f32 - 6.0 || r.h <= frame.height as f32 - 6.0)
        .map(|rect| DetectedBox {
            rect,
            label: None,
            source: BoxSource::UiElement,
            fitted: true,
        })
        .collect()
}

fn fit_round_rect(frame: &RgbaFrame, r: Rect, radius: f32) -> Rect {
    let straight = |start: f32, len: f32| {
        let half = (len * 0.5 - radius).max(3.0);
        let middle = start + len * 0.5;
        middle - half..middle + half
    };
    let (across, down) = (straight(r.x, r.w), straight(r.y, r.h));
    let left = outer_edge(frame, Axis::X, r.x, down.clone(), -1);
    let right = outer_edge(frame, Axis::X, r.right(), down, 1);
    let top = outer_edge(frame, Axis::Y, r.y, across.clone(), -1);
    let bottom = outer_edge(frame, Axis::Y, r.bottom(), across, 1);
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

    pub fn detect(frame: &RgbaFrame, desktop: Option<Rect>) -> Self {
        let mut combined = detect_os_windows(desktop, frame.width, frame.height);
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
        let mut candidates: Vec<DetectedBox> = self
            .boxes
            .iter()
            .filter(|b| b.rect.contains(p))
            .cloned()
            .collect();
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
    let mut deduped: Vec<DetectedBox> = Vec::new();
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

fn clip_rect_to_frame(x: f32, y: f32, w: f32, h: f32, fw: u32, fh: u32) -> Option<Rect> {
    let x0 = x.max(0.0);
    let y0 = y.max(0.0);
    let x1 = (x + w).min(fw as f32);
    let y1 = (y + h).min(fh as f32);
    let cw = x1 - x0;
    let ch = y1 - y0;
    if cw < 48.0 || ch < 48.0 {
        return None;
    }
    Some(Rect::new(x0, y0, cw, ch))
}

#[cfg(target_os = "linux")]
fn truncate_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let short: String = chars.by_ref().take(32).collect();
    if chars.next().is_some() {
        Some(format!("{short}…"))
    } else {
        Some(short)
    }
}

#[cfg(target_os = "linux")]
struct FrameMap {
    x: f64,
    y: f64,
    scale_x: f64,
    scale_y: f64,
    frame_w: u32,
    frame_h: u32,
}

#[cfg(target_os = "linux")]
impl FrameMap {
    fn new(desktop: Option<Rect>, frame_w: u32, frame_h: u32) -> Self {
        let d = desktop.unwrap_or(Rect::new(0.0, 0.0, frame_w as f32, frame_h as f32));
        Self {
            x: d.x.into(),
            y: d.y.into(),
            scale_x: f64::from(frame_w) / f64::from(d.w),
            scale_y: f64::from(frame_h) / f64::from(d.h),
            frame_w,
            frame_h,
        }
    }

    fn clip(&self, x: f64, y: f64, w: f64, h: f64) -> Option<Rect> {
        clip_rect_to_frame(
            ((x - self.x) * self.scale_x) as f32,
            ((y - self.y) * self.scale_y) as f32,
            (w * self.scale_x) as f32,
            (h * self.scale_y) as f32,
            self.frame_w,
            self.frame_h,
        )
    }
}

#[cfg(target_os = "linux")]
fn detect_os_windows(desktop: Option<Rect>, frame_w: u32, frame_h: u32) -> Vec<DetectedBox> {
    use std::process::Command;

    let desktop = desktop.or_else(crate::capture::logical_desktop_bounds);
    let map = FrameMap::new(desktop, frame_w, frame_h);

    if std::env::var_os("UMBRIEL_SOCKET").is_some()
        && let Ok(out) = Command::new("umbriel").args(["windows", "--json"]).output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        && let Some(arr) = val.as_array()
    {
        let mut boxes = Vec::new();
        for w in arr {
            let visible = w.get("visible").and_then(|v| v.as_bool()).unwrap_or(false);
            let minimized = w
                .get("minimized")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let tab_hidden = w
                .get("tab_hidden")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !visible || minimized || tab_hidden {
                continue;
            }
            let (Some(x), Some(y), Some(width), Some(height)) = (
                w.get("x").and_then(|v| v.as_f64()),
                w.get("y").and_then(|v| v.as_f64()),
                w.get("w").and_then(|v| v.as_f64()),
                w.get("h").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            if let Some(rect) = map.clip(x, y, width, height) {
                let label = w
                    .get("title")
                    .and_then(|v| v.as_str())
                    .and_then(truncate_label)
                    .or_else(|| {
                        w.get("app_id")
                            .and_then(|v| v.as_str())
                            .and_then(truncate_label)
                    });
                boxes.push(DetectedBox {
                    rect,
                    label,
                    source: BoxSource::Window,
                    fitted: false,
                });
            }
        }
        return boxes;
    }

    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
        && let Some(clients) = hyprctl("clients")
        && let Some(monitors) = hyprctl("monitors")
    {
        return hyprland_boxes(&clients, &monitors, &map);
    }

    if std::env::var_os("SWAYSOCK").is_some()
        && let Ok(out) = Command::new("swaymsg").args(["-t", "get_tree"]).output()
        && out.status.success()
        && let Ok(root) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
    {
        let mut boxes = Vec::new();
        collect_sway_nodes(&root, &map, &mut boxes);
        return boxes;
    }

    Vec::new()
}

#[cfg(target_os = "linux")]
fn hyprctl(what: &str) -> Option<Vec<serde_json::Value>> {
    let out = std::process::Command::new("hyprctl")
        .args([what, "-j"])
        .output()
        .ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

#[cfg(target_os = "linux")]
fn hyprland_boxes(
    clients: &[serde_json::Value],
    monitors: &[serde_json::Value],
    map: &FrameMap,
) -> Vec<DetectedBox> {
    let workspace_id = |v: &serde_json::Value, key: &str| v[key]["id"].as_i64();
    let shown: Vec<i64> = monitors
        .iter()
        .filter_map(|m| {
            workspace_id(m, "specialWorkspace")
                .filter(|id| *id != 0)
                .or_else(|| workspace_id(m, "activeWorkspace"))
        })
        .collect();
    let is_shown = |w: &serde_json::Value| {
        w["mapped"].as_bool() == Some(true)
            && w["hidden"].as_bool() != Some(true)
            && (w["pinned"].as_bool() == Some(true)
                || workspace_id(w, "workspace").is_some_and(|id| shown.contains(&id)))
    };
    let is_fullscreen =
        |w: &serde_json::Value| w["fullscreen"].as_i64() == Some(2) || w["fullscreen"] == true;
    let covered: Vec<Option<i64>> = clients
        .iter()
        .filter(|w| is_shown(w) && is_fullscreen(w))
        .map(|w| workspace_id(w, "workspace"))
        .collect();

    clients
        .iter()
        .filter(|w| is_shown(w))
        .filter(|w| is_fullscreen(w) || !covered.contains(&workspace_id(w, "workspace")))
        .filter_map(|w| {
            let rect = map.clip(
                w["at"][0].as_f64()?,
                w["at"][1].as_f64()?,
                w["size"][0].as_f64()?,
                w["size"][1].as_f64()?,
            )?;
            let label = ["title", "class"]
                .iter()
                .find_map(|key| w[*key].as_str().and_then(truncate_label));
            Some(DetectedBox {
                rect,
                label,
                source: BoxSource::Window,
                fitted: false,
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn collect_sway_nodes(node: &serde_json::Value, map: &FrameMap, out: &mut Vec<DetectedBox>) {
    let is_visible = node
        .get("visible")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let node_type = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let has_nodes = node
        .get("nodes")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    let has_floating = node
        .get("floating_nodes")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());

    if is_visible
        && !has_nodes
        && !has_floating
        && matches!(node_type, "con" | "floating_con")
        && let Some(r) = node.get("rect")
        && let (Some(x), Some(y), Some(w), Some(h)) = (
            r.get("x").and_then(|v| v.as_f64()),
            r.get("y").and_then(|v| v.as_f64()),
            r.get("width").and_then(|v| v.as_f64()),
            r.get("height").and_then(|v| v.as_f64()),
        )
        && let Some(rect) = map.clip(x, y, w, h)
    {
        let label = node
            .get("name")
            .and_then(|v| v.as_str())
            .and_then(truncate_label)
            .or_else(|| {
                node.get("app_id")
                    .and_then(|v| v.as_str())
                    .and_then(truncate_label)
            });
        out.push(DetectedBox {
            rect,
            label,
            source: BoxSource::Window,
            fitted: false,
        });
    }

    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
            for child in children {
                collect_sway_nodes(child, map, out);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn detect_os_windows(desktop: Option<Rect>, frame_w: u32, frame_h: u32) -> Vec<DetectedBox> {
    use ::windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use ::windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use ::windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetSystemMetrics, GetWindowRect, IsIconic, IsWindowVisible, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    use ::windows::core::BOOL;

    struct Ctx {
        origin: Point,
        frame_w: u32,
        frame_h: u32,
        out: Vec<DetectedBox>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut r = RECT::default();
            let visible_part = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut r).cast(),
                size_of::<RECT>() as u32,
            );
            if visible_part.is_ok() || GetWindowRect(hwnd, &mut r).is_ok() {
                let ctx = &mut *(lparam.0 as *mut Ctx);
                let w = (r.right - r.left) as f32;
                let h = (r.bottom - r.top) as f32;
                let x = r.left as f32 - ctx.origin.x;
                let y = r.top as f32 - ctx.origin.y;
                if let Some(rect) = clip_rect_to_frame(x, y, w, h, ctx.frame_w, ctx.frame_h) {
                    ctx.out.push(DetectedBox {
                        rect,
                        label: None,
                        source: BoxSource::Window,
                        fitted: false,
                    });
                }
            }
            BOOL(1)
        }
    }

    let origin = desktop.map_or_else(
        || unsafe {
            Point::new(
                GetSystemMetrics(SM_XVIRTUALSCREEN) as f32,
                GetSystemMetrics(SM_YVIRTUALSCREEN) as f32,
            )
        },
        |area| Point::new(area.x, area.y),
    );
    let mut ctx = Ctx {
        origin,
        frame_w,
        frame_h,
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn detect_os_windows(_desktop: Option<Rect>, _frame_w: u32, _frame_h: u32) -> Vec<DetectedBox> {
    Vec::new()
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
    let mut segs = Vec::new();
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
    let mut segs = Vec::new();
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
    let mut out: Vec<Seg> = Vec::new();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorRgba;

    fn draw_bordered_rect(
        frame: &mut RgbaFrame,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        fill: ColorRgba,
        border: ColorRgba,
    ) {
        for py in y..y + h {
            for px in x..x + w {
                let on_edge = px == x || px == x + w - 1 || py == y || py == y + h - 1;
                let c = if on_edge { border } else { fill };
                let idx = ((py * frame.width + px) * 4) as usize;
                frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
            }
        }
    }

    fn draw_hline(frame: &mut RgbaFrame, y: u32, x0: u32, x1: u32, c: ColorRgba) {
        for x in x0..x1 {
            let idx = ((y * frame.width + x) * 4) as usize;
            frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }

    fn draw_vline(frame: &mut RgbaFrame, x: u32, y0: u32, y1: u32, c: ColorRgba) {
        for y in y0..y1 {
            let idx = ((y * frame.width + x) * 4) as usize;
            frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    }

    fn fill_round_rect(frame: &mut RgbaFrame, r: Rect, radius: f32, c: ColorRgba) {
        let x0 = r.x as i32;
        let y0 = r.y as i32;
        let x1 = (r.x + r.w) as i32;
        let y1 = (r.y + r.h) as i32;
        let inner_x0 = r.x + radius;
        let inner_x1 = r.x + r.w - radius;
        let inner_y0 = r.y + radius;
        let inner_y1 = r.y + r.h - radius;
        for py in y0..y1 {
            for px in x0..x1 {
                let cx = px as f32 + 0.5;
                let cy = py as f32 + 0.5;
                let qx = cx.clamp(inner_x0, inner_x1);
                let qy = cy.clamp(inner_y0, inner_y1);
                if (cx - qx) * (cx - qx) + (cy - qy) * (cy - qy) <= radius * radius {
                    let idx = ((py as u32 * frame.width + px as u32) * 4) as usize;
                    frame.pixels[idx..idx + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
                }
            }
        }
    }

    fn approx_box(b: &DetectedBox, x: f32, y: f32, w: f32, h: f32, tol: f32) -> bool {
        (b.rect.x - x).abs() <= tol
            && (b.rect.y - y).abs() <= tol
            && (b.rect.w - w).abs() <= tol
            && (b.rect.h - h).abs() <= tol
    }

    fn window(rect: Rect) -> DetectedBox {
        DetectedBox {
            rect,
            label: None,
            source: BoxSource::Window,
            fitted: false,
        }
    }

    fn snap_map(frame: &RgbaFrame, windows: Vec<DetectedBox>) -> SnapMap {
        let grid = EdgeGrid::from_frame(frame);
        let (visual, gv, gh) = grid.as_ref().unwrap().detect_global_boxes_and_edges(frame);
        let mut combined = windows;
        combined.extend(visual);
        build_snap_map(combined, gv, gh, grid, frame)
    }

    fn fitted_boxes_at(map: &SnapMap, frame: &RgbaFrame, p: Point) -> Vec<DetectedBox> {
        let mut boxes = map.boxes_at(p);
        for found in &mut boxes {
            found.fit_to(frame);
        }
        boxes
    }

    #[test]
    fn visual_detector_finds_nested_boxes() {
        let mut frame = RgbaFrame::new_filled(400, 300, ColorRgba::rgb(16, 16, 20));
        draw_bordered_rect(
            &mut frame,
            40,
            30,
            320,
            220,
            ColorRgba::rgb(28, 28, 34),
            ColorRgba::rgb(110, 110, 128),
        );
        draw_bordered_rect(
            &mut frame,
            80,
            70,
            140,
            100,
            ColorRgba::rgb(46, 46, 56),
            ColorRgba::rgb(180, 180, 200),
        );

        let boxes = detect_visual_boxes(&frame);
        let grid = EdgeGrid::from_frame(&frame);
        let map = build_snap_map(boxes, Vec::new(), Vec::new(), grid, &frame);
        let under = fitted_boxes_at(&map, &frame, Point::new(120.0, 110.0));
        assert!(
            under
                .iter()
                .any(|b| approx_box(b, 40.0, 30.0, 320.0, 220.0, 0.0)),
            "outer box not found in {under:?}"
        );
        assert!(
            under
                .iter()
                .any(|b| approx_box(b, 80.0, 70.0, 140.0, 100.0, 0.0)),
            "inner box not found in {under:?}"
        );
        assert!(under.len() >= 2);
        assert!(under[0].rect.w * under[0].rect.h < under[1].rect.w * under[1].rect.h);
    }

    #[test]
    fn detects_1px_dark_mode_settings_box_at_odd_coords_on_2560x1440_scale() {
        let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(0x12, 0x12, 0x15));
        // Subtle 1px bordered settings panel at odd coordinates (forces scale=2 pooling test).
        draw_bordered_rect(
            &mut frame,
            201,
            151,
            520,
            340,
            ColorRgba::rgb(0x19, 0x19, 0x1D),
            ColorRgba::rgb(0x2B, 0x2B, 0x32),
        );
        // Inner card inside the settings panel.
        draw_bordered_rect(
            &mut frame,
            241,
            211,
            440,
            120,
            ColorRgba::rgb(0x1C, 0x1C, 0x21),
            ColorRgba::rgb(0x30, 0x30, 0x38),
        );

        let grid = EdgeGrid::from_frame(&frame);
        let (visual, gv, gh) = grid.as_ref().unwrap().detect_global_boxes_and_edges(&frame);
        let map = build_snap_map(visual, gv, gh, grid, &frame);
        let under = fitted_boxes_at(&map, &frame, Point::new(350.0, 260.0));

        assert!(
            under
                .iter()
                .any(|b| approx_box(b, 241.0, 211.0, 440.0, 120.0, 0.0)),
            "inner dark-mode card not found in {under:?}"
        );
        assert!(
            under
                .iter()
                .any(|b| approx_box(b, 201.0, 151.0, 520.0, 340.0, 0.0)),
            "settings panel not found in {under:?}"
        );
        assert!(under[0].rect.w * under[0].rect.h < under[1].rect.w * under[1].rect.h);
    }

    #[test]
    fn detects_split_pane_t_junction_box() {
        let mut frame = RgbaFrame::new_filled(800, 600, ColorRgba::rgb(0x12, 0x12, 0x15));
        let border = ColorRgba::rgb(0x3A, 0x3A, 0x44);
        // Outer window border
        draw_hline(&mut frame, 20, 20, 780, border);
        draw_hline(&mut frame, 580, 20, 780, border);
        draw_vline(&mut frame, 20, 20, 581, border);
        draw_vline(&mut frame, 780, 20, 581, border);
        // Full-span top toolbar divider & vertical sidebar divider (T-junctions)
        draw_hline(&mut frame, 70, 20, 780, border);
        draw_vline(&mut frame, 220, 70, 581, border);

        let grid = EdgeGrid::from_frame(&frame);
        let map = build_snap_map(Vec::new(), Vec::new(), Vec::new(), grid, &frame);

        let sidebar = fitted_boxes_at(&map, &frame, Point::new(100.0, 250.0));
        assert!(
            sidebar
                .iter()
                .any(|b| approx_box(b, 20.0, 70.0, 201.0, 511.0, 0.0)),
            "sidebar split pane not found in {sidebar:?}"
        );

        let main_pane = fitted_boxes_at(&map, &frame, Point::new(500.0, 300.0));
        assert!(
            main_pane
                .iter()
                .any(|b| approx_box(b, 220.0, 70.0, 561.0, 511.0, 0.0)),
            "main split pane not found in {main_pane:?}"
        );
    }

    #[test]
    fn snap_x_and_snap_y_respect_threshold() {
        let map = SnapMap {
            boxes: Vec::new(),
            v_edges: vec![0.0, 100.0, 250.0, 500.0],
            h_edges: vec![0.0, 50.0, 300.0],
            grid: None,
        };
        assert_eq!(map.snap_x(104.0, 8.0), Some(100.0));
        assert_eq!(map.snap_x(115.0, 8.0), None);
        assert_eq!(map.snap_y(46.0, 6.0), Some(50.0));
        assert_eq!(map.snap_y(180.0, 6.0), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn maps_logical_windows_to_scaled_frame_pixels() {
        let map = FrameMap::new(Some(Rect::new(-100.0, 0.0, 500.0, 200.0)), 1000, 400);
        assert_eq!(
            map.clip(0.0, 50.0, 100.0, 100.0),
            Some(Rect::new(200.0, 100.0, 200.0, 200.0))
        );
        let same = FrameMap::new(None, 1000, 400);
        assert_eq!(
            same.clip(10.0, 20.0, 100.0, 100.0),
            Some(Rect::new(10.0, 20.0, 100.0, 100.0))
        );
    }

    #[test]
    fn snapped_boxes_have_the_exact_drawn_size() {
        let mut frame = RgbaFrame::new_filled(2560, 1440, ColorRgba::rgb(18, 18, 21));
        let panels = [
            (101u32, 100u32, 400u32, 300u32),
            (560, 121, 333, 251),
            (1000, 150, 601, 402),
            (1700, 139, 500, 347),
            (200, 700, 777, 505),
        ];
        for (x, y, w, h) in panels {
            draw_bordered_rect(
                &mut frame,
                x,
                y,
                w,
                h,
                ColorRgba::rgb(28, 28, 34),
                ColorRgba::rgb(80, 80, 92),
            );
        }

        let map = snap_map(&frame, Vec::new());
        for (x, y, w, h) in panels {
            let center = Point::new(x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
            let inside = fitted_boxes_at(&map, &frame, center);
            assert!(
                inside
                    .iter()
                    .any(|b| approx_box(b, x as f32, y as f32, w as f32, h as f32, 0.0)),
                "panel {x},{y},{w},{h} not found in {inside:?}"
            );
            assert_eq!(map.snap_x(x as f32 - 3.0, 8.0), Some(x as f32));
            assert_eq!(map.snap_x((x + w) as f32 + 3.0, 8.0), Some((x + w) as f32));
            assert_eq!(map.snap_y(y as f32 - 3.0, 8.0), Some(y as f32));
            assert_eq!(map.snap_y((y + h) as f32 + 3.0, 8.0), Some((y + h) as f32));
        }
    }

    #[test]
    fn boxes_that_touch_the_screen_edge_keep_their_border() {
        let mut frame = RgbaFrame::new_filled(2560, 1440, ColorRgba::rgb(18, 18, 21));
        let panels = [(1280u32, 0u32, 1280u32, 1440u32), (0, 100, 500, 400)];
        for (x, y, w, h) in panels {
            draw_bordered_rect(
                &mut frame,
                x,
                y,
                w,
                h,
                ColorRgba::rgb(28, 28, 34),
                ColorRgba::rgb(80, 80, 92),
            );
        }

        let map = snap_map(&frame, Vec::new());
        for (x, y, w, h) in panels {
            let center = Point::new(x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
            let inside = fitted_boxes_at(&map, &frame, center);
            assert!(
                inside
                    .iter()
                    .any(|b| approx_box(b, x as f32, y as f32, w as f32, h as f32, 0.0)),
                "panel {x},{y},{w},{h} not found in {inside:?}"
            );
        }
    }

    #[test]
    fn gaps_between_cards_stay_outside_the_box() {
        let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(18, 18, 21));
        draw_bordered_rect(
            &mut frame,
            100,
            100,
            300,
            200,
            ColorRgba::rgb(28, 28, 34),
            ColorRgba::rgb(80, 80, 92),
        );
        draw_bordered_rect(
            &mut frame,
            404,
            100,
            300,
            200,
            ColorRgba::rgb(28, 28, 34),
            ColorRgba::rgb(80, 80, 92),
        );

        let map = snap_map(&frame, Vec::new());
        let left = fitted_boxes_at(&map, &frame, Point::new(250.0, 200.0));
        assert!(
            left.iter()
                .any(|b| approx_box(b, 100.0, 100.0, 300.0, 200.0, 0.0)),
            "left card not found in {left:?}"
        );
        let right = fitted_boxes_at(&map, &frame, Point::new(550.0, 200.0));
        assert!(
            right
                .iter()
                .any(|b| approx_box(b, 404.0, 100.0, 300.0, 200.0, 0.0)),
            "right card not found in {right:?}"
        );
    }

    #[test]
    fn window_and_screen_edges_win_over_detected_ones() {
        assert_eq!(
            merge_edges(
                vec![0.0, 2560.0, 1203.0],
                [1201.0, 2557.0, 700.0].into_iter(),
                4.0
            ),
            vec![0.0, 700.0, 1203.0, 2560.0]
        );
    }

    #[test]
    fn busy_pages_keep_the_window_box() {
        let mut frame = RgbaFrame::new_filled(1400, 1000, ColorRgba::rgb(18, 18, 21));
        draw_bordered_rect(
            &mut frame,
            20,
            20,
            1360,
            960,
            ColorRgba::rgb(28, 28, 34),
            ColorRgba::rgb(110, 110, 128),
        );
        for row in 0..12 {
            for col in 0..14 {
                draw_bordered_rect(
                    &mut frame,
                    40 + col * 94,
                    40 + row * 76,
                    80,
                    60,
                    ColorRgba::rgb(46, 46, 56),
                    ColorRgba::rgb(180, 180, 200),
                );
            }
        }

        for windows in [
            vec![window(Rect::new(20.0, 20.0, 1360.0, 960.0))],
            Vec::new(),
        ] {
            let map = snap_map(&frame, windows);
            assert!(
                map.boxes
                    .iter()
                    .any(|b| approx_box(b, 20.0, 20.0, 1360.0, 960.0, 0.0)),
                "window box missing from {:?}",
                map.boxes
            );
            let inside = fitted_boxes_at(&map, &frame, Point::new(80.0, 70.0));
            assert!(
                inside
                    .iter()
                    .any(|b| approx_box(b, 20.0, 20.0, 1360.0, 960.0, 0.0)),
                "window box missing from {inside:?}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hyprland_boxes_skip_windows_on_hidden_workspaces() {
        let monitors = vec![
            serde_json::json!({"activeWorkspace": {"id": 1}, "specialWorkspace": {"id": 0}}),
            serde_json::json!({"activeWorkspace": {"id": 2}, "specialWorkspace": {"id": -98}}),
        ];
        let client = |title: &str, workspace: i64, x: i32, pinned: bool, fullscreen: i32| {
            serde_json::json!({
                "title": title,
                "mapped": true,
                "hidden": false,
                "at": [x, 0],
                "size": [100, 100],
                "workspace": {"id": workspace},
                "pinned": pinned,
                "fullscreen": fullscreen,
            })
        };
        let names = |clients: &[serde_json::Value]| -> Vec<String> {
            hyprland_boxes(clients, &monitors, &FrameMap::new(None, 1000, 400))
                .into_iter()
                .map(|b| b.label.unwrap())
                .collect()
        };

        let first = names(&[
            client("shown", 1, 0, false, 0),
            client("other", 3, 100, false, 0),
            client("under special", 2, 200, false, 0),
            client("special", -98, 300, false, 0),
            client("pinned", 3, 400, true, 0),
        ]);
        assert_eq!(first, vec!["shown", "special", "pinned"]);

        let second = names(&[
            client("behind", 1, 0, false, 0),
            client("movie", 1, 0, false, 2),
            client("maximized", -98, 0, false, 1),
            client("beside", -98, 100, false, 0),
        ]);
        assert_eq!(second, vec!["movie", "maximized", "beside"]);
    }

    #[test]
    fn finds_a_rounded_button_from_every_spot_even_over_its_icon() {
        let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(0, 0, 0));
        fill_round_rect(
            &mut frame,
            Rect::new(300.0, 400.0, 232.0, 40.0),
            8.0,
            ColorRgba::rgb(39, 39, 42),
        );
        fill_round_rect(
            &mut frame,
            Rect::new(301.0, 401.0, 230.0, 38.0),
            7.0,
            ColorRgba::rgb(18, 18, 19),
        );
        fill_round_rect(
            &mut frame,
            Rect::new(349.0, 409.0, 20.0, 22.0),
            3.0,
            ColorRgba::rgb(230, 230, 230),
        );
        for i in 0..6 {
            fill_round_rect(
                &mut frame,
                Rect::new(380.0 + i as f32 * 11.0, 414.0, 7.0, 12.0),
                0.0,
                ColorRgba::rgb(230, 230, 230),
            );
        }

        let map = snap_map(&frame, Vec::new());
        for x in (304..530).step_by(9) {
            for y in (404..438).step_by(4) {
                let found = fitted_boxes_at(&map, &frame, Point::new(x as f32, y as f32));
                let first = found
                    .first()
                    .unwrap_or_else(|| panic!("no box found at {x},{y}"));
                assert!(
                    approx_box(first, 300.0, 400.0, 232.0, 40.0, 1.0),
                    "button not found at {x},{y}: found {:?}",
                    first.rect
                );
            }
        }
    }

    #[test]
    fn finds_pill_shaped_and_round_boxes() {
        let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(24, 24, 27));
        let boxes = [
            (200.0f32, 200.0f32, 180.0f32, 36.0f32, 18.0f32),
            (500.0, 200.0, 44.0, 44.0, 22.0),
            (700.0, 200.0, 64.0, 24.0, 12.0),
            (200.0, 400.0, 420.0, 140.0, 24.0),
        ];
        for (x, y, w, h, radius) in boxes {
            fill_round_rect(
                &mut frame,
                Rect::new(x, y, w, h),
                radius,
                ColorRgba::rgb(39, 39, 42),
            );
        }

        let map = snap_map(&frame, Vec::new());
        for (x, y, w, h, _radius) in boxes {
            let cy = y + h / 2.0;
            for spot in [Point::new(x + w / 2.0, cy), Point::new(x + 4.0, cy)] {
                let found = fitted_boxes_at(&map, &frame, spot);
                let first = found
                    .first()
                    .unwrap_or_else(|| panic!("no box found at {spot:?}"));
                assert!(
                    approx_box(first, x, y, w, h, 1.0),
                    "box {x},{y},{w},{h} not found at {spot:?}: found {:?}",
                    first.rect
                );
            }
        }
    }

    #[test]
    fn faint_boxes_are_found() {
        let mut frame = RgbaFrame::new_filled(1600, 900, ColorRgba::rgb(24, 24, 24));
        fill_round_rect(
            &mut frame,
            Rect::new(300.0, 300.0, 200.0, 60.0),
            10.0,
            ColorRgba::rgb(30, 30, 30),
        );

        let map = snap_map(&frame, Vec::new());
        let found = fitted_boxes_at(&map, &frame, Point::new(400.0, 330.0));
        let first = found
            .first()
            .unwrap_or_else(|| panic!("no box found at 400,330"));
        assert!(
            approx_box(first, 300.0, 300.0, 200.0, 60.0, 1.0),
            "faint box not found: {:?}",
            first.rect
        );
    }
}
