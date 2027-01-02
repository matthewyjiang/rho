//! The theme's colors, as far from their background as text must be. The
//! `terminal` theme keeps the user's own colors, except on a fill.
use crate::tui::{theme::Theme, theme_scheme::Rgb};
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

pub(super) fn legible(style: Style) -> Style {
    let (Some(Color::Rgb(r, g, b)), Some(Color::Rgb(br, bg, bb))) =
        (style.fg, style.bg.or(Theme::surface().bg))
    else {
        return style;
    };
    style.fg(Rgb::new(r, g, b).legible_on(Rgb::new(br, bg, bb)).color())
}
