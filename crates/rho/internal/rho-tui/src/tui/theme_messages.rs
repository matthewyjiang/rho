//! Transcript message fills use the panel ink under fixed and terminal themes.
use super::{
    active_ansi_color, AnsiColor, BlockColor, Color, Palette, Rgb, Style, Theme,
    USER_BACKGROUND_ALPHA,
};

impl Theme {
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
