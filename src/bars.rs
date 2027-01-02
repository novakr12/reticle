use iced::alignment::Horizontal;
use iced::{Point, Rectangle, Size};

pub const MARGIN: f32 = 14.0;
pub const GAP: f32 = 8.0;
const HEIGHT: f32 = 38.0;
const WRAPPED_HEIGHT: f32 = 70.0;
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

    /// Screen rects of the two floating bars, in `[tools, actions]` order.
    pub fn rects(self, size: Size) -> [Rectangle; 2] {
        let mut tools = spot_rect(size, self.tools, tools_height(size));
        let mut actions = spot_rect(size, self.actions, HEIGHT);
        if self.tools.top == self.actions.top {
            // Both bars share an edge: the tools are always above the actions.
            if self.tools.top {
                actions.y = tools.y + tools.height + GAP;
            } else {
                tools.y = actions.y - GAP - tools.height;
            }
        }
        [tools, actions]
    }
}

/// Screen rect of the lone action bar shown before a region is selected.
pub fn single_bottom_rect(size: Size) -> Rectangle {
    spot_rect(
        size,
        Spot {
            top: false,
            side: Horizontal::Center,
            covers: false,
        },
        HEIGHT,
    )
}

/// Whether the tools need a second row to fit the screen.
pub fn tools_wrap(size: Size) -> bool {
    size.width - 2.0 * MARGIN < 980.0
}

fn tools_height(size: Size) -> f32 {
    if tools_wrap(size) {
        WRAPPED_HEIGHT
    } else {
        HEIGHT
    }
}

fn spot_rect(size: Size, spot: Spot, height: f32) -> Rectangle {
    let width = WIDTH.min((size.width - 2.0 * MARGIN).max(0.0));
    let x = match spot.side {
        Horizontal::Left => MARGIN,
        Horizontal::Right => size.width - width - MARGIN,
        _ => (size.width - width) / 2.0,
    };
    let y = if spot.top {
        MARGIN
    } else {
        size.height - MARGIN - height
    };
    Rectangle {
        x,
        y,
        width,
        height,
    }
}

pub fn place(size: Size, crop: Rectangle) -> Bars {
    let above = crop.y;
    let below = size.height - crop.y - crop.height;
    Bars {
        tools: spot(size, crop, true, tools_height(size), above, below),
        actions: spot(size, crop, false, HEIGHT, below, above),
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

fn spot(size: Size, crop: Rectangle, top: bool, height: f32, own: f32, other: f32) -> Spot {
    let alone = MARGIN + height + CLEARANCE;
    let stacked = MARGIN + tools_height(size) + GAP + HEIGHT + CLEARANCE;
    let left = crop.x;
    let right = size.width - crop.x - crop.width;
    let centered = (size.width + WIDTH) / 2.0 + CLEARANCE;
    let beside = WIDTH + MARGIN + CLEARANCE;
    let (top, side, covers) = if own >= alone || left >= centered || right >= centered {
        (top, Horizontal::Center, false)
    } else if other >= stacked {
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

        let low = placed(400.0, 700.0, 900.0, 380.0);
        assert_eq!((low.tools, low.actions), (top, top));

        let high = placed(400.0, 0.0, 900.0, 380.0);
        assert_eq!((high.tools, high.actions), (bottom, bottom));

        let corner = placed(0.0, 900.0, 300.0, 180.0);
        assert_eq!((corner.tools, corner.actions), (top, bottom));
    }

    #[test]
    fn bar_rects_sit_on_their_chosen_edge_and_side() {
        let middle = placed(400.0, 200.0, 900.0, 600.0);
        let [tools, actions] = middle.rects(SCREEN);
        assert_eq!(tools, rect(460.0, MARGIN, WIDTH, HEIGHT));
        assert_eq!(
            actions,
            rect(460.0, SCREEN.height - MARGIN - HEIGHT, WIDTH, HEIGHT)
        );

        // A tall crop on the left pushes both bars to the right edge.
        let left_window = placed(0.0, 0.0, 850.0, 1080.0);
        let [tools, actions] = left_window.rects(SCREEN);
        assert_eq!(tools, rect(906.0, MARGIN, WIDTH, HEIGHT));
        assert_eq!(
            actions,
            rect(906.0, SCREEN.height - MARGIN - HEIGHT, WIDTH, HEIGHT)
        );

        // ...and a tall crop on the right pushes them to the left edge.
        let right_window = placed(1070.0, 0.0, 850.0, 1080.0);
        assert_eq!(
            right_window.rects(SCREEN)[0],
            rect(MARGIN, MARGIN, WIDTH, HEIGHT)
        );
    }

    #[test]
    fn bars_sharing_an_edge_stack_inward() {
        let low = placed(400.0, 700.0, 900.0, 380.0);
        assert!(low.tools.top && low.actions.top);
        let [tools, actions] = low.rects(SCREEN);
        assert_eq!(tools.y, MARGIN);
        assert_eq!(actions.y, MARGIN + HEIGHT + GAP);

        let high = placed(400.0, 0.0, 900.0, 380.0);
        assert!(!high.tools.top && !high.actions.top);
        let [tools, actions] = high.rects(SCREEN);
        assert_eq!(actions.y, SCREEN.height - MARGIN - HEIGHT);
        assert_eq!(tools.y, SCREEN.height - MARGIN - 2.0 * HEIGHT - GAP);
    }

    #[test]
    fn a_wrapped_toolbar_never_covers_the_selection_unnoticed() {
        let small = Size::new(911.0, 512.0);
        for (top, height) in [(70.0, 430.0), (70.0, 300.0), (100.0, 300.0), (0.0, 380.0)] {
            let crop = rect(0.0, top, 911.0, height);
            let bars = place(small, crop);
            let [tools, actions] = bars.rects(small);
            assert_eq!((tools.height, actions.height), (70.0, HEIGHT));
            assert!(!tools.intersects(&actions));
            for (spot, bar) in [(bars.tools, tools), (bars.actions, actions)] {
                assert_eq!(spot.covers, bar.intersects(&crop), "{crop:?}");
            }
        }
    }

    #[test]
    fn a_lone_bottom_bar_sits_centered_at_the_bottom() {
        assert_eq!(
            single_bottom_rect(SCREEN),
            rect(460.0, SCREEN.height - MARGIN - HEIGHT, WIDTH, HEIGHT)
        );
    }

    #[test]
    fn bars_shrink_to_fit_a_narrow_viewport() {
        let narrow = Size::new(600.0, 400.0);
        let width = 600.0 - 2.0 * MARGIN;
        assert_eq!(
            single_bottom_rect(narrow),
            rect(MARGIN, 400.0 - MARGIN - HEIGHT, width, HEIGHT)
        );
        let cover = place(narrow, rect(0.0, 0.0, 850.0, 1080.0));
        for bar in cover.rects(narrow) {
            assert_eq!(bar.width, width);
            assert!(bar.x >= MARGIN);
            assert!(bar.x + bar.width <= narrow.width - MARGIN);
        }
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
