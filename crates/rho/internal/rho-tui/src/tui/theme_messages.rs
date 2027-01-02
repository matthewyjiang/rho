//! Message and list fills for fixed and terminal themes.
use super::{
    active_ansi_color, AnsiColor, BlockColor, Color, Palette, Rgb, Style, Theme, TERMINAL_SAMPLE,
    USER_BACKGROUND_ALPHA,
};
use rho_tui_parts::RowFill;

impl Theme {
    pub(in crate::tui) fn list_selection() -> RowFill {
        Self::row_fill(Palette::current().neutral_tool_background.color)
    }

    /// The surface's dim ink can be as dark as a fill, or the same color.
    fn row_fill(background: Color) -> RowFill {
        let palette = Palette::current();
        RowFill {
            style: Style::default().bg(background),
            dim: Some((palette.dim, palette.panel_dim)),
        }
    }

    /// Half the contrast of the keyboard selection.
    pub(in crate::tui) fn list_hover() -> RowFill {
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
        Self::row_fill(fill)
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
