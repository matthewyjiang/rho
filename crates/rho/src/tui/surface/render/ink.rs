//! The theme's colors, as far from their background as text must be. The
//! `terminal` theme keeps the user's own colors, except on a fill.
use crate::tui::theme::Theme;
use crossterm::style::Colored;
use ratatui::style::{Color, Modifier, Style};

pub(super) fn secondary() -> Style {
    legible(Theme::dim())
}
pub(super) fn accent() -> Style {
    legible(Theme::accent())
}
pub(super) fn danger() -> Style {
    legible(Theme::error().remove_modifier(Modifier::BOLD))
}
pub(super) fn warning() -> Style {
    legible(Theme::warning().remove_modifier(Modifier::BOLD))
}
/// The fill of a field or a chip, or no fill where the terminal shows none.
pub(super) fn wash() -> Style {
    let fill = Theme::command_block();
    if !Colored::ansi_color_disabled_memoized() && matches!(fill.bg, Some(Color::Rgb(..))) {
        fill
    } else {
        Theme::text()
    }
}

/// `style` for a value that was sent and takes no change. Without color it is
/// faint instead.
pub(super) fn sent(style: Style) -> Style {
    let dim = legible(style.patch(Theme::dim()));
    if Colored::ansi_color_disabled_memoized() {
        dim.add_modifier(Modifier::DIM)
    } else {
        dim
    }
}

fn luminance(r: u8, g: u8, b: u8) -> f64 {
    let linear = |v: u8| {
        let v = v as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

pub(super) fn legible(style: Style) -> Style {
    let (Some(Color::Rgb(r, g, b)), Some(Color::Rgb(br, bg, bb))) =
        (style.fg, style.bg.or(Theme::surface().bg))
    else {
        return style;
    };
    let ground = luminance(br, bg, bb) + 0.05;
    // Choose the higher-contrast endpoint, then move only as far as needed.
    let target = if ground * ground > 0.05 * 1.05 {
        0.0
    } else {
        255.0
    };
    // One step is at most eight sRGB levels.
    for step in 0..=32 {
        let mix = |v: u8| (v as f64 + (target - v as f64) * step as f64 / 32.).round() as u8;
        let (r, g, b) = (mix(r), mix(g), mix(b));
        let light = luminance(r, g, b) + 0.05;
        if ground.max(light) / ground.min(light) >= 4.5 {
            return style.fg(Color::Rgb(r, g, b));
        }
    }
    style
}
