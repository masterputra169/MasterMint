//! MasterMint Obsidian Design System
//! Instrument-grade dark interface inspired by Linear, Raycast, and Foundry:
//! - Refined obsidian/graphite neutral ramp (canvas -> sidebar -> card -> elevated)
//! - Hairline borders (6.5%–12% alpha), 4px spacing scale, nested radii (16 -> 12 -> 8 -> 6)
//! - Three disciplined text roles (primary, secondary, muted)
//! - Single emerald/mint brand accent + restrained semantic signals
//! - Custom styles for every widget (pick_list, menu, scrollable, segmented toggle, tooltip, status bar)

use iced::widget::{button, container, overlay::menu, pick_list, scrollable, text_input, toggler};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

// Surface ramp (subtle obsidian neutrality)
pub const BG_CANVAS: Color = Color::from_rgb(0.039, 0.043, 0.059); // #0A0B0F
pub const BG_SIDEBAR: Color = Color::from_rgb(0.055, 0.063, 0.086); // #0E1016
pub const BG_TOPBAR: Color = Color::from_rgb(0.059, 0.067, 0.094); // #0F1118
pub const BG_STATUSBAR: Color = Color::from_rgb(0.047, 0.051, 0.071); // #0C0D12
pub const BG_CARD: Color = Color::from_rgb(0.075, 0.086, 0.118); // #13161E
pub const BG_ELEVATED: Color = Color::from_rgb(0.102, 0.118, 0.161); // #1A1E29
pub const BG_HOVER: Color = Color::from_rgb(0.133, 0.153, 0.208); // #222735
pub const BG_INPUT: Color = Color::from_rgb(0.047, 0.055, 0.078); // #0C0E14

// Hairline borders
pub const BORDER_HAIRLINE: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.065);
pub const BORDER_STRONG: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.12);

// Text roles
pub const TEXT_PRIMARY: Color = Color::from_rgb(0.945, 0.957, 0.976); // #F1F4F9
pub const TEXT_SECONDARY: Color = Color::from_rgb(0.620, 0.655, 0.722); // #9EA7B8
pub const TEXT_MUTED: Color = Color::from_rgb(0.416, 0.451, 0.533); // #6A7388

// Brand & Semantic accents
pub const ACCENT_MINT: Color = Color::from_rgb(0.063, 0.725, 0.506); // #10B981
pub const ACCENT_MINT_BRIGHT: Color = Color::from_rgb(0.204, 0.827, 0.600); // #34D399
pub const ACCENT_MINT_DARK: Color = Color::from_rgb(0.024, 0.260, 0.195); // #064232
pub const SEMANTIC_AMBER: Color = Color::from_rgb(0.961, 0.620, 0.043); // #F59E0B
pub const SEMANTIC_RED: Color = Color::from_rgb(0.937, 0.267, 0.267); // #EF4444
pub const SEMANTIC_BLUE: Color = Color::from_rgb(0.220, 0.741, 0.973); // #38BDF8

pub fn mastermint_theme() -> Theme {
    Theme::custom(
        "MasterMint Obsidian".to_string(),
        iced::theme::Palette {
            background: BG_CANVAS,
            text: TEXT_PRIMARY,
            primary: ACCENT_MINT,
            success: ACCENT_MINT_BRIGHT,
            warning: SEMANTIC_AMBER,
            danger: SEMANTIC_RED,
        },
    )
}

pub fn sidebar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_SIDEBAR)),
        border: Border {
            color: BORDER_HAIRLINE,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

pub fn topbar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_TOPBAR)),
        border: Border {
            color: BORDER_HAIRLINE,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

pub fn status_bar_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_STATUSBAR)),
        border: Border {
            color: BORDER_HAIRLINE,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

pub fn card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_CARD)),
        border: Border {
            color: BORDER_HAIRLINE,
            width: 1.0,
            radius: 14.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.22),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 10.0,
        },
        ..Default::default()
    }
}

pub fn elevated_card_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_ELEVATED)),
        border: Border {
            color: BORDER_STRONG,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

pub fn segmented_shell_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_INPUT)),
        border: Border {
            color: BORDER_HAIRLINE,
            width: 1.0,
            radius: 9.0.into(),
        },
        ..Default::default()
    }
}

pub fn tooltip_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_ELEVATED)),
        text_color: Some(TEXT_PRIMARY),
        border: Border {
            color: BORDER_STRONG,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 16.0,
        },
        ..Default::default()
    }
}

pub fn dot_style(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn alert_card_style(accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(Color { a: 0.08, ..accent })),
        border: Border {
            color: Color { a: 0.30, ..accent },
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

pub fn status_pill_style(accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(Color { a: 0.13, ..accent })),
        border: Border {
            color: Color { a: 0.28, ..accent },
            width: 1.0,
            radius: 999.0.into(),
        },
        ..Default::default()
    }
}

pub fn keycap_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(BG_INPUT)),
        border: Border {
            color: BORDER_HAIRLINE,
            width: 1.0,
            radius: 5.0.into(),
        },
        ..Default::default()
    }
}

pub fn nav_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border_color, text_color) = if active {
            (
                Color {
                    a: 0.14,
                    ..ACCENT_MINT
                },
                Color {
                    a: 0.32,
                    ..ACCENT_MINT
                },
                TEXT_PRIMARY,
            )
        } else {
            match status {
                button::Status::Hovered => (BG_ELEVATED, BORDER_HAIRLINE, TEXT_PRIMARY),
                button::Status::Pressed => (BG_CARD, BORDER_STRONG, TEXT_PRIMARY),
                _ => (Color::TRANSPARENT, Color::TRANSPARENT, TEXT_SECONDARY),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 8.0.into(),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn segment_button_style(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (bg, border_color, text_color) = if active {
            (BG_ELEVATED, BORDER_STRONG, TEXT_PRIMARY)
        } else {
            match status {
                button::Status::Hovered => (BG_CARD, Color::TRANSPARENT, TEXT_PRIMARY),
                _ => (Color::TRANSPARENT, Color::TRANSPARENT, TEXT_MUTED),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: border_color,
                width: if active { 1.0 } else { 0.0 },
                radius: 6.0.into(),
            },
            shadow: if active {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.25),
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 3.0,
                }
            } else {
                Shadow::default()
            },
            snap: true,
        }
    }
}

pub fn ghost_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text_color) = match status {
        button::Status::Hovered => (BG_ELEVATED, BORDER_HAIRLINE, TEXT_PRIMARY),
        button::Status::Pressed => (BG_CARD, BORDER_STRONG, TEXT_PRIMARY),
        _ => (Color::TRANSPARENT, Color::TRANSPARENT, TEXT_SECONDARY),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn primary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered => ACCENT_MINT_BRIGHT,
        button::Status::Pressed => Color::from_rgb(0.047, 0.580, 0.400),
        button::Status::Disabled => ACCENT_MINT_DARK,
        button::Status::Active => ACCENT_MINT,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: Color::from_rgb(0.016, 0.067, 0.051),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.063, 0.725, 0.506, 0.20),
            offset: Vector::new(0.0, 2.0),
            blur_radius: 6.0,
        },
        snap: true,
    }
}

pub fn secondary_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border) = match status {
        button::Status::Hovered => (BG_HOVER, BORDER_STRONG),
        button::Status::Pressed => (BG_CARD, BORDER_STRONG),
        button::Status::Disabled => (BG_INPUT, BORDER_HAIRLINE),
        button::Status::Active => (BG_ELEVATED, BORDER_HAIRLINE),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: TEXT_PRIMARY,
        border: Border {
            color: border,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn danger_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let (bg, border, text_color) = match status {
        button::Status::Hovered => (
            Color {
                a: 0.24,
                ..SEMANTIC_RED
            },
            Color {
                a: 0.55,
                ..SEMANTIC_RED
            },
            Color::from_rgb(1.0, 0.90, 0.90),
        ),
        button::Status::Pressed => (
            Color {
                a: 0.34,
                ..SEMANTIC_RED
            },
            SEMANTIC_RED,
            Color::WHITE,
        ),
        _ => (
            Color {
                a: 0.12,
                ..SEMANTIC_RED
            },
            Color {
                a: 0.34,
                ..SEMANTIC_RED
            },
            Color::from_rgb(0.98, 0.68, 0.68),
        ),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow::default(),
        snap: true,
    }
}

pub fn input_style(_theme: &Theme, status: text_input::Status) -> text_input::Style {
    let border_color = match status {
        text_input::Status::Focused { .. } => Color {
            a: 0.70,
            ..ACCENT_MINT
        },
        text_input::Status::Hovered => BORDER_STRONG,
        _ => BORDER_HAIRLINE,
    };
    text_input::Style {
        background: Background::Color(BG_INPUT),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 8.0.into(),
        },
        icon: TEXT_MUTED,
        placeholder: TEXT_MUTED,
        value: TEXT_PRIMARY,
        selection: Color {
            a: 0.28,
            ..ACCENT_MINT
        },
    }
}

pub fn pick_list_style(_theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let (bg, border_color) = match status {
        pick_list::Status::Hovered => (BG_HOVER, BORDER_STRONG),
        pick_list::Status::Opened { .. } => (
            BG_ELEVATED,
            Color {
                a: 0.60,
                ..ACCENT_MINT
            },
        ),
        pick_list::Status::Active => (BG_ELEVATED, BORDER_HAIRLINE),
    };
    pick_list::Style {
        text_color: TEXT_PRIMARY,
        placeholder_color: TEXT_MUTED,
        handle_color: TEXT_SECONDARY,
        background: Background::Color(bg),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: 8.0.into(),
        },
    }
}

pub fn pick_menu_style(_theme: &Theme) -> menu::Style {
    menu::Style {
        background: Background::Color(BG_ELEVATED),
        border: Border {
            color: BORDER_STRONG,
            width: 1.0,
            radius: 10.0.into(),
        },
        text_color: TEXT_PRIMARY,
        selected_text_color: ACCENT_MINT_BRIGHT,
        selected_background: Background::Color(Color {
            a: 0.14,
            ..ACCENT_MINT
        }),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 20.0,
        },
    }
}

pub fn scrollable_style(_theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let scroller_color = match status {
        scrollable::Status::Dragged { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.30),
        scrollable::Status::Hovered { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.18),
        scrollable::Status::Active { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(scroller_color),
            border: Border {
                radius: 999.0.into(),
                ..Default::default()
            },
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(BG_ELEVATED),
            border: Border {
                color: BORDER_STRONG,
                width: 1.0,
                radius: 999.0.into(),
            },
            shadow: Shadow::default(),
            icon: TEXT_PRIMARY,
        },
    }
}

pub fn mint_toggler_style(
    danger_when_on: bool,
) -> impl Fn(&Theme, toggler::Status) -> toggler::Style {
    move |_theme, status| {
        let on_color = if danger_when_on {
            SEMANTIC_RED
        } else {
            ACCENT_MINT
        };
        let (bg, fg) = match status {
            toggler::Status::Active { is_toggled }
            | toggler::Status::Hovered { is_toggled }
            | toggler::Status::Disabled { is_toggled } => {
                if is_toggled {
                    (on_color, Color::WHITE)
                } else {
                    (BG_ELEVATED, TEXT_SECONDARY)
                }
            }
        };
        toggler::Style {
            background: Background::Color(bg),
            background_border_width: 1.0,
            background_border_color: BORDER_STRONG,
            foreground: Background::Color(fg),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            border_radius: None,
            padding_ratio: 0.16,
            text_color: Some(TEXT_PRIMARY),
        }
    }
}
