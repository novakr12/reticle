use iced::border::Radius;
use iced::theme::{self as iced_theme, Palette as IcedPalette};
use iced::widget::{button, container, text_editor, text_input};
use iced::{Background, Border, Color, Shadow, Theme};
use reticle_core::ColorRgba;
use std::sync::Arc;

pub const SWATCH_COLORS: [ColorRgba; 6] = [
    ColorRgba::RED,
    ColorRgba::AMBER,
    ColorRgba::GREEN,
    ColorRgba::BLUE,
    ColorRgba::VIOLET,
    ColorRgba::WHITE,
];

// Fletch Mono dark palette tokens.
pub const SURFACE: Color = Color {
    r: 0x12 as f32 / 255.0,
    g: 0x12 as f32 / 255.0,
    b: 0x15 as f32 / 255.0,
    a: 0.96,
};
pub const INPUT_BG: Color = Color::from_rgb8(0x1C, 0x1C, 0x21);
pub const HOVER: Color = Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.06);
pub const BADGE_BG: Color = Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.065);
pub const BORDER: Color = Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.11);
pub const DIVIDER: Color = Color::from_rgba8(0xFF, 0xFF, 0xFF, 0.08);
pub const TEXT: Color = Color::from_rgb8(0xF3, 0xF4, 0xF6);
pub const MUTED: Color = Color::from_rgb8(0x93, 0x93, 0x9E);
pub const DISABLED_TEXT: Color = Color::from_rgba8(0x93, 0x93, 0x9E, 0.36);
pub const ACCENT: Color = Color::from_rgb8(0xE4, 0xE4, 0xE7);
pub const ACCENT_SOFT: Color = Color::from_rgba8(0xE4, 0xE4, 0xE7, 0.14);
pub const ACCENT_BORDER: Color = Color::from_rgba8(0xE4, 0xE4, 0xE7, 0.34);
pub const ON_ACCENT: Color = Color::from_rgb8(0x11, 0x11, 0x16);
pub const SUCCESS: Color = Color::from_rgb8(0x34, 0xD3, 0x99);
pub const DANGER: Color = Color::from_rgb8(0xF8, 0x71, 0x71);

pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: alpha, ..color }
}

pub fn to_iced_color(c: ColorRgba) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, f32::from(c.a) / 255.0)
}

pub fn toolbar_pill() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(SURFACE)),
        border: Border {
            color: BORDER,
            width: 1.0,
            radius: Radius::from(10.0),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.48),
            offset: iced::Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        text_color: Some(TEXT),
        snap: true,
    }
}

pub fn vertical_divider() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(DIVIDER)),
        ..Default::default()
    }
}

pub fn kbd_chip() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(BADGE_BG)),
        border: Border {
            color: BORDER,
            width: 1.0,
            radius: Radius::from(4.0),
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}

pub fn kbd_chip_on_accent() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba8(0x11, 0x11, 0x16, 0.14))),
        border: Border {
            color: Color::from_rgba8(0x11, 0x11, 0x16, 0.24),
            width: 1.0,
            radius: Radius::from(4.0),
        },
        text_color: Some(ON_ACCENT),
        ..Default::default()
    }
}

pub fn badge_chip() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(BADGE_BG)),
        border: Border {
            color: DIVIDER,
            width: 1.0,
            radius: Radius::from(5.0),
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}

pub fn pill_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            ACCENT_SOFT
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            HOVER
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { TEXT } else { MUTED },
            border: Border {
                color: if active {
                    ACCENT_BORDER
                } else {
                    Color::TRANSPARENT
                },
                width: if active { 1.0 } else { 0.0 },
                radius: Radius::from(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn sliding_pill() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(ACCENT_SOFT)),
        border: Border {
            color: ACCENT_BORDER,
            width: 1.0,
            radius: Radius::from(6.0),
        },
        shadow: Shadow::default(),
        snap: true,
        ..Default::default()
    }
}

pub fn slot_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if active {
            None
        } else if hovered {
            Some(Background::Color(HOVER))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if active || hovered { TEXT } else { MUTED },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn ghost_button(enabled: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        if !enabled {
            return button::Style {
                background: Some(Background::Color(Color::TRANSPARENT)),
                text_color: DISABLED_TEXT,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(6.0),
                },
                shadow: Shadow::default(),
                snap: true,
            };
        }
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                HOVER
            } else {
                Color::TRANSPARENT
            })),
            text_color: if hovered { TEXT } else { MUTED },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(6.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn swatch_ring(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: None,
        border: Border {
            color: if selected { ACCENT } else { Color::TRANSPARENT },
            width: if selected { 1.5 } else { 0.0 },
            radius: Radius::from(99.0),
        },
        ..Default::default()
    }
}

pub fn swatch_dot(color: ColorRgba) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(to_iced_color(color))),
            text_color: TEXT,
            border: Border {
                color: Color::from_rgba8(255, 255, 255, if hovered { 0.55 } else { 0.22 }),
                width: 1.0,
                radius: Radius::from(99.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn primary_button() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            with_alpha(ACCENT, 0.88)
        } else {
            ACCENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: ON_ACCENT,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: Radius::from(7.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn subtle_button() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            ACCENT_SOFT
        } else {
            BADGE_BG
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: TEXT,
            border: Border {
                color: BORDER,
                width: 1.0,
                radius: Radius::from(7.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn form_input() -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let focused = matches!(status, text_input::Status::Focused { .. });
        text_input::Style {
            background: Background::Color(INPUT_BG),
            border: Border {
                color: if focused {
                    with_alpha(ACCENT, 0.65)
                } else {
                    BORDER
                },
                width: 1.0,
                radius: Radius::from(7.0),
            },
            icon: MUTED,
            placeholder: with_alpha(MUTED, 0.62),
            value: TEXT,
            selection: ACCENT_SOFT,
        }
    }
}

pub fn text_box() -> impl Fn(&Theme, text_editor::Status) -> text_editor::Style {
    move |_, status| {
        let focused = matches!(status, text_editor::Status::Focused { .. });
        text_editor::Style {
            background: Background::Color(INPUT_BG),
            border: Border {
                color: if focused {
                    with_alpha(ACCENT, 0.65)
                } else {
                    BORDER
                },
                width: 1.0,
                radius: Radius::from(7.0),
            },
            placeholder: with_alpha(MUTED, 0.62),
            value: TEXT,
            selection: with_alpha(ACCENT, 0.28),
        }
    }
}

pub fn app_theme() -> Theme {
    let iced_palette = IcedPalette {
        background: Color::from_rgb8(0x12, 0x12, 0x15),
        text: TEXT,
        primary: ACCENT,
        success: SUCCESS,
        danger: DANGER,
        warning: Color::from_rgb8(0xF5, 0x9E, 0x0B),
    };
    Theme::Custom(Arc::new(iced_theme::Custom::new(
        "Reticle Dark".to_string(),
        iced_palette,
    )))
}

pub fn dark_backdrop() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgb8(0x0B, 0x0B, 0x0E))),
        ..Default::default()
    }
}

pub fn transparent_backdrop() -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style::default()
}
