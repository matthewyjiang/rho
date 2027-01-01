//! Message and list fills for fixed and terminal themes.
use super::{
    active_ansi_color, AnsiColor, BlockColor, Color, Palette, Rgb, Style, Theme, TERMINAL_SAMPLE,
    USER_BACKGROUND_ALPHA,
};

impl Theme {
    pub(in crate::tui) fn list_selection() -> Style {
        Style::default().bg(Palette::current().neutral_tool_background.color)
    }

    /// Half the contrast of the keyboard selection, without changing text ink.
    pub(in crate::tui) fn list_hover() -> Style {
        let palette = Palette::current();
        let surface = match palette.surface {
            Some(Color::Rgb(r, g, b)) => Some(Rgb::new(r, g, b)),
            _ => TERMINAL_SAMPLE.get().map(|sample| sample.background),
        };
        let fill = match (surface, palette.neutral_tool_background.rgb) {
            (Some(surface), Some(selected)) => surface.blend_toward(selected, 0.5).color(),
            // The same dark fallback as terminal mode, softened to xterm grey19.
            _ => Color::Indexed(236),
        };
        Style::default().bg(fill)
    }

    pub(in crate::tui) fn user_message() -> Style {
        Self::dim_block(Palette::current().user_background)
    }

    /// Tint the same panel wash as the other speaker, using the active blue.
    pub(in crate::tui) fn chat_prompt() -> Style {
        let palette = Palette::current();
        if palette.surface.is_none() {
            return Self::user_message();
        }
        let panel = palette.user_background;
        let blue = active_ansi_color(AnsiColor::Blue);
        let fill = match (panel.rgb, blue) {
            (Some(base), Color::Rgb(r, g, b)) => {
                BlockColor::from_rgb(base.blend_toward(Rgb::new(r, g, b), USER_BACKGROUND_ALPHA))
            }
            _ => panel,
        };
        Self::dim_block(fill)
    }
}
