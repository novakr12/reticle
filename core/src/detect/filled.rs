use super::{Axis, BoxSource, DetectedBox, outer_edge};
use crate::{Rect, RgbaFrame};
use std::collections::HashMap;

// Frozen calibration constants: see the module docs in `detect.rs` before
// touching any of them. They are tuned for the 90/10 operating point, not for
// one particular app's theme.
const SAME_COLOR: u8 = 2;
const MIN_RUN: u32 = 4;
const CORNER_AREA: f32 = 1.0 - std::f32::consts::FRAC_PI_4;

pub(super) struct ColorRun {
    y: u32,
    start: u32,
    end: u32,
    color: [u8; 3],
}

pub(super) fn color_runs(frame: &RgbaFrame) -> Vec<ColorRun> {
    let row_bytes = frame.width as usize * 4;
    let mut runs = Vec::with_capacity(frame.height as usize);
    for (y, row) in frame.pixels.chunks_exact(row_bytes).enumerate() {
        let mut start = 0u32;
        let mut color = [row[0], row[1], row[2]];
        for (x, px) in row.as_chunks::<4>().0.iter().enumerate().skip(1) {
            let next = [px[0], px[1], px[2]];
            if same_color(next, color) {
                continue;
            }
            let end = x as u32;
            if end - start >= MIN_RUN {
                runs.push(ColorRun {
                    y: y as u32,
                    start,
                    end,
                    color,
                });
            }
            start = end;
            color = next;
        }
        let end = frame.width;
        if end - start >= MIN_RUN {
            runs.push(ColorRun {
                y: y as u32,
                start,
                end,
                color,
            });
        }
    }
    runs
}

pub(super) fn same_color(a: [u8; 3], b: [u8; 3]) -> bool {
    (0..3).all(|c| a[c].abs_diff(b[c]) <= SAME_COLOR)
}

pub(super) fn find_root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        parent[i as usize] = parent[parent[i as usize] as usize];
        i = parent[i as usize];
    }
    i
}

pub(super) fn join_runs(runs: &[ColorRun]) -> Vec<u32> {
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
pub(super) struct AreaRow {
    start: u32,
    end: u32,
    filled: u32,
}

pub(super) struct Area {
    top: u32,
    rows: Vec<AreaRow>,
}

impl Area {
    pub(super) fn sides(&self) -> (u32, u32) {
        self.rows.iter().fold((u32::MAX, 0), |(left, right), row| {
            (left.min(row.start), right.max(row.end))
        })
    }

    pub(super) fn as_round_rect(&self) -> Option<(Rect, f32)> {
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

        // Walk all four corners in place instead of materialising scratch vectors.
        // `upper` corners read their rows top-down and `lower` corners bottom-up, so
        // `corner_gap`'s row index always counts inward from the box edge.
        let len = self.rows.len();
        let half = len / 2;
        let mut largest = 0.0_f32;
        let mut fitting = 0;
        for from_left in [true, false] {
            let gap = |row: AreaRow| -> f32 {
                if from_left {
                    (row.start - left) as f32
                } else {
                    (right - row.end) as f32
                }
            };
            for upper in [true, false] {
                let count = if upper { half } else { len - half };
                let row_at = |i: usize| -> AreaRow {
                    if upper {
                        self.rows[i]
                    } else {
                        self.rows[len - 1 - i]
                    }
                };
                let mut total = 0.0_f32;
                for i in 0..count {
                    total += gap(row_at(i));
                }
                let radius = (total / CORNER_AREA).sqrt();
                if radius > w.min(h) * 0.5 + 2.0 {
                    return None;
                }
                largest = largest.max(radius);
                for i in 0..count {
                    if (corner_gap(radius, i) - gap(row_at(i))).abs() <= 2.0 {
                        fitting += 1;
                    }
                }
            }
        }
        (fitting * 10 >= len * 2 * 9)
            .then(|| (Rect::new(left as f32, self.top as f32, w, h), largest))
    }
}

pub(super) fn corner_gap(radius: f32, row: usize) -> f32 {
    let up = radius - (row as f32 + 0.5);
    if up <= 0.0 {
        0.0
    } else {
        radius - (radius * radius - up * up).max(0.0).sqrt()
    }
}

pub(super) fn detect_filled_boxes(frame: &RgbaFrame) -> Vec<DetectedBox> {
    // Degenerate frames: nothing to scan (also keeps `color_runs` off zero strides).
    if frame.width == 0 || frame.height == 0 {
        return Vec::new();
    }
    if frame.pixels.len() < frame.width as usize * frame.height as usize * 4 {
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

pub(super) fn fit_round_rect(frame: &RgbaFrame, r: Rect, radius: f32) -> Rect {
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
