//! Authentic G HUB-inspired dark theme tokens and widget styles for `logihub-gui`.

use iced::widget::{button, container};
use iced::{Background, Border, Color, Theme};

pub const BG_CANVAS: Color = Color::from_rgb(0.039, 0.039, 0.047); // #0A0A0C
pub const BG_CARD: Color = Color::from_rgb(0.078, 0.078, 0.094); // #141418
pub const BG_ELEVATED: Color = Color::from_rgb(0.110, 0.114, 0.137); // #1C1D23
pub const BORDER_SUBTLE: Color = Color::from_rgb(0.149, 0.149, 0.180); // #26262E
pub const ACCENT_CYAN: Color = Color::from_rgb(0.000, 0.722, 0.988); // #00B8FC
pub const TEXT_PRIMARY: Color = Color::from_rgb(0.957, 0.957, 0.965); // #F4F4F6
pub const TEXT_MUTED: Color = Color::from_rgb(0.612, 0.639, 0.686); // #9CA3AF
pub const STATUS_GREEN: Color = Color::from_rgb(0.000, 0.902, 0.463); // #00E676
pub const STATUS_RED: Color = Color::from_rgb(1.000, 0.302, 0.427); // #FF4D6D

pub fn canvas_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_CANVAS)),
        text_color: Some(TEXT_PRIMARY),
        ..Default::default()
    }
}

pub fn topbar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_CARD)),
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: 0.0.into(),
        },
        text_color: Some(TEXT_PRIMARY),
        ..Default::default()
    }
}

pub fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_CARD)),
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: 8.0.into(),
        },
        text_color: Some(TEXT_PRIMARY),
        ..Default::default()
    }
}

pub fn pill_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_ELEVATED)),
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: 6.0.into(),
        },
        text_color: Some(TEXT_PRIMARY),
        ..Default::default()
    }
}

pub fn rail_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let bg = if active {
            ACCENT_CYAN
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            BG_ELEVATED
        } else {
            BG_CARD
        };
        let fg = if active { BG_CANVAS } else { TEXT_PRIMARY };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border {
                color: if active { ACCENT_CYAN } else { BORDER_SUBTLE },
                width: 1.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn accent_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => Color::from_rgb(0.15, 0.78, 1.0),
        button::Status::Pressed => Color::from_rgb(0.0, 0.60, 0.85),
        _ => ACCENT_CYAN,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: BG_CANVAS,
        border: Border {
            color: ACCENT_CYAN,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..Default::default()
    }
}

pub fn subtle_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Color::from_rgb(0.16, 0.17, 0.21),
        _ => BG_ELEVATED,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: TEXT_PRIMARY,
        border: Border {
            color: BORDER_SUBTLE,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..Default::default()
    }
}
