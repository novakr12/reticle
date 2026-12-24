use iced::alignment::Horizontal;
use iced::{Point, Rectangle, Size};

pub const MARGIN: f32 = 14.0;
pub const GAP: f32 = 8.0;
const HEIGHT: f32 = 38.0;
const CLEARANCE: f32 = 12.0;
const WIDTH: f32 = 1000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub top: bool,
    pub side: Horizontal,
    pub covers: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bars {
    pub tools: Spot,
    pub actions: Spot,
}

impl Bars {
    pub fn covers(self) -> bool {
        self.tools.covers || self.actions.covers
    }

    pub fn edge_heights(self) -> (f32, f32) {
        let tops = usize::from(self.tools.top) + usize::from(self.actions.top);
        (edge_height(tops), edge_height(2 - tops))
    }
}

pub fn edge_height(rows: usize) -> f32 {
    if rows == 0 {
        MARGIN
    } else {
        MARGIN + rows as f32 * (HEIGHT + GAP) + CLEARANCE
    }
}

pub fn place(size: Size, crop: Rectangle) -> Bars {
    let above = crop.y;
    let below = size.height - crop.y - crop.height;
    Bars {
        tools: spot(size, crop, true, above, below),
        actions: spot(size, crop, false, below, above),
    }
}

pub fn beside(size: Size, crop: Rectangle, panel: Size) -> Point {
    let center_x = crop.x + crop.width / 2.0;
    let center_y = crop.y + crop.height / 2.0;
    let spare_below = size.height - crop.y - crop.height - panel.height - 2.0 * GAP;
    let spare_above = crop.y - panel.height - 2.0 * GAP;
    let spare_right = size.width - crop.x - crop.width - panel.width - 2.0 * GAP;
    let spare_left = crop.x - panel.width - 2.0 * GAP;
    let spots = [
        (
            spare_below,
            Point::new(center_x - panel.width / 2.0, crop.y + crop.height + GAP),
        ),
        (
            spare_above,
            Point::new(center_x - panel.width / 2.0, crop.y - GAP - panel.height),
        ),
        (
            spare_right,
            Point::new(crop.x + crop.width + GAP, center_y - panel.height / 2.0),
        ),
        (
            spare_left,
            Point::new(crop.x - GAP - panel.width, center_y - panel.height / 2.0),
        ),
    ];
    let mut chosen = 0usize;
    for (idx, (spare, _)) in spots.iter().enumerate() {
        if *spare >= 0.0 {
            chosen = idx;
            break;
        }
        if *spare > spots[chosen].0 {
            chosen = idx;
        }
    }
    let spot = spots[chosen].1;
    Point::new(
        spot.x.clamp(0.0, (size.width - panel.width).max(0.0)),
        spot.y.clamp(0.0, (size.height - panel.height).max(0.0)),
    )
}

fn spot(size: Size, crop: Rectangle, top: bool, own: f32, other: f32) -> Spot {
    let one_row = MARGIN + HEIGHT + CLEARANCE;
    let two_rows = one_row + HEIGHT + GAP;
    let left = crop.x;
    let right = size.width - crop.x - crop.width;
    let centered = (size.width + WIDTH) / 2.0 + CLEARANCE;
    let beside = WIDTH + MARGIN + CLEARANCE;
    let (top, side, covers) = if own >= one_row || left >= centered || right >= centered {
        (top, Horizontal::Center, false)
    } else if other >= two_rows {
        (!top, Horizontal::Center, false)
    } else if right >= beside {
        (top, Horizontal::Right, false)
    } else if left >= beside {
        (top, Horizontal::Left, false)
    } else {
        (top, Horizontal::Center, true)
    };
    Spot { top, side, covers }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size = Size::new(1920.0, 1080.0);

    fn placed(x: f32, y: f32, width: f32, height: f32) -> Bars {
        place(
            SCREEN,
            Rectangle {
                x,
                y,
                width,
                height,
            },
        )
    }

    fn at(top: bool, side: Horizontal, covers: bool) -> Spot {
        Spot { top, side, covers }
    }

    #[test]
    fn bars_stay_off_the_selection_when_there_is_room() {
        let top = at(true, Horizontal::Center, false);
        let bottom = at(false, Horizontal::Center, false);

        let middle = placed(400.0, 200.0, 900.0, 600.0);
        assert_eq!((middle.tools, middle.actions), (top, bottom));
        assert_eq!(middle.edge_heights(), (72.0, 72.0));

        let low = placed(400.0, 700.0, 900.0, 380.0);
        assert_eq!((low.tools, low.actions), (top, top));
        assert_eq!(low.edge_heights(), (118.0, MARGIN));

        let high = placed(400.0, 0.0, 900.0, 380.0);
        assert_eq!((high.tools, high.actions), (bottom, bottom));

        let corner = placed(0.0, 900.0, 300.0, 180.0);
        assert_eq!((corner.tools, corner.actions), (top, bottom));
    }

    #[test]
    fn tall_selections_push_bars_aside_or_get_covered() {
        let left_window = placed(0.0, 0.0, 850.0, 1080.0);
        assert_eq!(left_window.tools, at(true, Horizontal::Right, false));
        assert_eq!(left_window.actions, at(false, Horizontal::Right, false));

        let right_window = placed(1070.0, 0.0, 850.0, 1080.0);
        assert_eq!(right_window.tools, at(true, Horizontal::Left, false));

        let screen = placed(0.0, 0.0, 1920.0, 1080.0);
        assert!(screen.tools.covers && screen.actions.covers && screen.covers());
        assert!(!left_window.covers());
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    fn panel() -> Size {
        Size::new(480.0, 240.0)
    }

    #[test]
    fn panel_sits_below_then_above_then_beside_the_crop() {
        let panel = panel();
        assert_eq!(
            beside(SCREEN, rect(400.0, 100.0, 900.0, 200.0), panel),
            Point::new(610.0, 308.0)
        );
        assert_eq!(
            beside(SCREEN, rect(400.0, 700.0, 900.0, 380.0), panel),
            Point::new(610.0, 452.0)
        );
        assert_eq!(
            beside(SCREEN, rect(0.0, 0.0, 850.0, 1080.0), panel),
            Point::new(858.0, 420.0)
        );
        assert_eq!(
            beside(SCREEN, rect(1070.0, 0.0, 850.0, 1080.0), panel),
            Point::new(582.0, 420.0)
        );
    }

    #[test]
    fn panel_stays_on_screen_for_a_full_screen_crop() {
        let panel = panel();
        let spot = beside(SCREEN, rect(0.0, 0.0, 1920.0, 1080.0), panel);
        assert_eq!(spot, Point::new(720.0, 840.0));
        assert!(spot.x >= 0.0 && spot.y >= 0.0);
        assert!(spot.x + panel.width <= SCREEN.width);
        assert!(spot.y + panel.height <= SCREEN.height);
    }
}
