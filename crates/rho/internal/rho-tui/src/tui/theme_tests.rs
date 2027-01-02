use super::*;
use crate::tui::{
    panels::HostClick,
    theme_terminal::{parse_palette_response, windows_console_palette},
};
use pretty_assertions::assert_eq;
use ratatui::{backend::TestBackend, text::Span, Terminal};
use rho_tui_parts::{Item, List, Scroll};
use std::collections::HashMap;

fn palette(background: Rgb, bright_black: Option<Rgb>) -> TerminalPalette {
    let mut ansi = HashMap::from([(AnsiColor::White, Rgb::new(255, 255, 255))]);
    if let Some(bright_black) = bright_black {
        ansi.insert(AnsiColor::BrightBlack, bright_black);
    }
    TerminalPalette { background, ansi }
}

fn dim_of(background: Rgb, bright_black: Option<Rgb>) -> Color {
    Palette::from_terminal(Some(&palette(background, bright_black))).dim
}

// Covers: dim resolves from bright black with fallbacks; never from ANSI white
// Owner: tui theme palette mapping
#[test]
fn dim_foreground_policy_table() {
    let dark_bg = Rgb::new(10, 10, 10);
    let light_bg = Rgb::new(245, 245, 245);

    let cases = [
        // usable bright black on dark bg
        (
            dark_bg,
            Some(Rgb::new(170, 170, 170)),
            Color::Rgb(170, 170, 170),
        ),
        // near-white bright black rejected on dark bg
        (dark_bg, Some(Rgb::new(245, 245, 245)), Color::DarkGray),
        // near-black bright black rejected on dark bg
        (dark_bg, Some(Rgb::new(8, 8, 8)), Color::DarkGray),
        // missing bright black falls back on dark bg
        (dark_bg, None, Color::DarkGray),
        // usable bright black on light bg
        (light_bg, Some(Rgb::new(80, 80, 80)), Color::Rgb(80, 80, 80)),
        // too-light bright black rejected on light bg
        (light_bg, Some(Rgb::new(200, 200, 200)), Color::Black),
        // missing bright black falls back on light bg
        (light_bg, None, Color::Black),
    ];

    for (background, bright_black, expected) in cases {
        assert_eq!(
            dim_of(background, bright_black),
            expected,
            "bg={background:?} bright_black={bright_black:?}"
        );
    }
}

// Covers: OSC parse keeps white required and bright black optional
// Owner: tui theme palette mapping
#[test]
fn parses_osc_palette_with_optional_bright_black() {
    let chromatic_and_white = "\x1b]11;rgb:0000/0000/0000\x1b\\\
\x1b]4;1;rgb:ffff/0000/0000\x1b\\\
\x1b]4;2;rgb:0000/ffff/0000\x1b\\\
\x1b]4;3;rgb:ffff/ffff/0000\x1b\\\
\x1b]4;4;rgb:0000/0000/ffff\x1b\\\
\x1b]4;5;rgb:ffff/0000/ffff\x1b\\\
\x1b]4;6;rgb:0000/ffff/ffff\x1b\\\
\x1b]4;7;rgb:ffff/ffff/ffff\x1b\\";

    let without_bright_black =
        parse_palette_response(chromatic_and_white).expect("palette without index 8");
    assert!(!without_bright_black
        .ansi
        .contains_key(&AnsiColor::BrightBlack));
    assert_eq!(
        Palette::from_terminal(Some(&without_bright_black)).dim,
        Color::DarkGray
    );

    let with_bright_black = format!("{chromatic_and_white}\x1b]4;8;rgb:aaaa/aaaa/aaaa\x1b\\");
    let palette = parse_palette_response(&with_bright_black).expect("palette with index 8");
    assert_eq!(palette.background, Rgb::new(0, 0, 0));
    assert_eq!(palette.ansi[&AnsiColor::Red], Rgb::new(255, 0, 0));
    assert_eq!(palette.ansi[&AnsiColor::White], Rgb::new(255, 255, 255));
    assert_eq!(
        palette.ansi[&AnsiColor::BrightBlack],
        Rgb::new(170, 170, 170)
    );
    assert_eq!(
        Palette::from_terminal(Some(&palette)).dim,
        Color::Rgb(170, 170, 170)
    );
}

#[test]
fn resolves_windows_console_palette_in_attribute_bit_order() {
    let color_table = [
        0x000000, 0x110000, 0x001100, 0x111100, 0x000011, 0x110011, 0x001111, 0xeeeeee, 0x222222,
        0x330000, 0x003300, 0x333300, 0x000033, 0x330033, 0x003333, 0x333333,
    ];

    let palette = windows_console_palette(&color_table, 0x20);

    assert_eq!(palette.background, Rgb::new(0, 17, 0));
    assert_eq!(palette.ansi[&AnsiColor::Red], Rgb::new(17, 0, 0));
    assert_eq!(palette.ansi[&AnsiColor::Blue], Rgb::new(0, 0, 17));
    assert_eq!(palette.ansi[&AnsiColor::White], Rgb::new(238, 238, 238));
    assert_eq!(palette.ansi[&AnsiColor::BrightBlack], Rgb::new(34, 34, 34));
}

#[test]
fn resolved_ansi_background_keeps_rgb_for_foreground_contrast() {
    Theme::apply_committed("terminal");
    let palette = TerminalPalette {
        background: Rgb::new(255, 255, 255),
        ansi: HashMap::from([(AnsiColor::White, Rgb::new(240, 240, 240))]),
    };

    let background = palette
        .blended_background(AnsiColor::White, USER_BACKGROUND_ALPHA)
        .expect("resolved background");

    assert_eq!(background.color, Color::Rgb(254, 254, 254));
    assert_eq!(block_foreground(background.rgb), Color::Black);
    assert_eq!(block_foreground(Some(Rgb::new(20, 20, 20))), Color::White);
    assert_eq!(block_foreground(None), Color::White);
}

// Covers: reasoning uses Theme::dim only, not a second DIM modifier
// Owner: tui theme palette mapping
#[test]
fn reasoning_output_uses_one_dimming_mechanism() {
    Theme::apply_committed("terminal");
    let styled = Style::default().add_modifier(Modifier::DIM | Modifier::ITALIC);
    let mut lines = vec![Line::styled("reasoning", styled).style(styled)];

    Theme::reasoning_output(&mut lines);

    for style in [lines[0].style, lines[0].spans[0].style] {
        let effective_modifiers = style.add_modifier - style.sub_modifier;
        assert!(!effective_modifiers.contains(Modifier::DIM));
        // No terminal palette in unit tests, so dim falls back to DarkGray.
        assert_eq!(style.fg, Some(Color::DarkGray));
    }
}

// Covers: fixed light schemes keep RGB dim/ink (no ANSI Black hole under Clear)
// Owner: tui theme palette mapping
#[test]
fn fixed_light_scheme_uses_rgb_dim_and_surface() {
    Theme::apply_committed("terminal");
    Theme::apply_committed("monochrome-light");
    let palette = Palette::current();
    assert!(matches!(palette.surface, Some(Color::Rgb(_, _, _))));
    assert!(matches!(palette.text, Some(Color::Rgb(_, _, _))));
    assert!(
        matches!(palette.dim, Color::Rgb(_, _, _)),
        "dim must be scheme RGB, got {:?}",
        palette.dim
    );
    let surface = Theme::surface();
    assert!(matches!(surface.bg, Some(Color::Rgb(_, _, _))));
    assert!(matches!(surface.fg, Some(Color::Rgb(_, _, _))));

    // Soft panels wash toward black on light surfaces, not white-on-white.
    let panel = palette.user_background.rgb.expect("panel rgb");
    let scheme = theme_scheme::resolve_fixed_scheme("monochrome-light")
        .unwrap()
        .unwrap();
    assert!(
        panel.luminance() < scheme.background.luminance(),
        "panel wash should darken light surfaces"
    );

    Theme::apply_committed("terminal");
}

// Covers: rail dim stays readable on wash and is ink-only so pressed rows keep their background
// Owner: tui theme palette mapping
#[test]
fn activity_rail_dim_stays_readable_on_terminal_wash() {
    Theme::apply_committed("terminal");
    let rail = Theme::activity_rail();
    let dim = Theme::activity_rail_dim();
    assert_eq!(rail.bg, Some(Color::DarkGray));
    assert_eq!(dim.bg, None, "dim is ink-only so row wash can win");
    assert_ne!(dim.fg, rail.bg, "dim rail text must not match the wash");
    assert_eq!(
        dim.fg,
        Some(Palette::current().panel_dim),
        "rail dim uses the palette's wash-safe muted ink"
    );
    assert_eq!(
        dim.fg,
        Some(Color::Gray),
        "named DarkGray wash keeps a muted slot, not body white"
    );
    let pressed = Theme::activity_rail_row(crate::tui::activity::RailRowState::Pressed);
    assert_eq!(
        pressed.patch(dim).bg,
        pressed.bg,
        "pressed accent wash must survive dim activity/trailing spans"
    );

    Theme::apply_committed("one-half-dark");
    let rail = Theme::activity_rail();
    let dim = Theme::activity_rail_dim();
    let palette = Palette::current();
    assert_eq!(dim.bg, None);
    assert_ne!(dim.fg, rail.bg);
    assert_eq!(dim.fg, Some(palette.panel_dim));

    Theme::apply_committed("terminal");
}

// Covers: panel dim keeps usable muted ink and blends instead of jumping to body
// Owner: tui theme palette mapping
#[test]
fn panel_dim_keeps_muted_ink_instead_of_body_fallback() {
    let dark_bg = Rgb::new(10, 10, 10);
    let light_bg = Rgb::new(245, 245, 245);
    let white = Rgb::new(255, 255, 255);
    let black = Rgb::new(0, 0, 0);

    let usable = Palette::from_terminal(Some(&palette(dark_bg, Some(Rgb::new(170, 170, 170)))));
    assert_eq!(usable.dim, Color::Rgb(170, 170, 170));
    assert_eq!(usable.panel_dim, Color::Rgb(170, 170, 170));
    assert_ne!(usable.panel_dim, usable.neutral_tool_background.color);

    let unnamed = Palette::from_terminal(None);
    assert_eq!(unnamed.dim, Color::DarkGray);
    assert_eq!(unnamed.neutral_tool_background.color, Color::DarkGray);
    assert_eq!(unnamed.panel_dim, Color::Gray);

    let tight = dim_on_background(Rgb::new(20, 20, 20), [Rgb::new(30, 30, 30)], white).color();
    assert_eq!(tight, Color::Rgb(149, 149, 149));

    let light_tight =
        dim_on_background(Rgb::new(240, 240, 240), [Rgb::new(220, 220, 220)], black).color();
    assert_eq!(light_tight, Color::Rgb(108, 108, 108));

    let light_ok =
        dim_on_background(Rgb::new(240, 240, 240), [Rgb::new(80, 80, 80)], black).color();
    assert_eq!(light_ok, Color::Rgb(80, 80, 80));

    let no_sample = Palette::from_terminal(Some(&palette(dark_bg, None)));
    assert_eq!(no_sample.dim, Color::DarkGray);
    assert!(matches!(no_sample.panel_dim, Color::Rgb(_, _, _)));
    assert_ne!(no_sample.panel_dim, no_sample.neutral_tool_background.color);

    let light = Palette::from_terminal(Some(&palette(light_bg, Some(Rgb::new(80, 80, 80)))));
    assert_eq!(light.dim, Color::Rgb(80, 80, 80));
    assert_eq!(light.panel_dim, Color::Rgb(80, 80, 80));
}

// Covers: hover lift direction tracks surface luminance; non-RGB ink lifts to bold
// Owner: tui theme palette mapping
#[test]
fn hover_lift_blends_rgb_ink_toward_surface_opposite() {
    Theme::apply_committed("terminal");
    Theme::apply_committed("one-half-dark");
    // Dark surface: mid gray lifts toward white, staying in band.
    let lifted = Theme::hover_lifted(Color::Rgb(140, 140, 140)).expect("rgb ink lifts");
    let Color::Rgb(red, green, blue) = lifted else {
        panic!("lifted ink must stay RGB, got {lifted:?}");
    };
    assert!(
        red > 140 && green > 140 && blue > 140,
        "dark-surface lift must brighten, got ({red},{green},{blue})"
    );

    Theme::apply_committed("monochrome-light");
    // Light surface: dark ink lifts toward black.
    let lifted = Theme::hover_lifted(Color::Rgb(100, 100, 100)).expect("rgb ink lifts");
    let Color::Rgb(red, green, blue) = lifted else {
        panic!("lifted ink must stay RGB, got {lifted:?}");
    };
    assert!(
        red < 100 && green < 100 && blue < 100,
        "light-surface lift must darken, got ({red},{green},{blue})"
    );

    // Named and default ink cannot blend; callers fall back to bold.
    for ink in [Color::Reset, Color::DarkGray, Color::White] {
        assert_eq!(
            Theme::hover_lifted(ink),
            None,
            "{ink:?} must fall back to bold"
        );
    }

    Theme::apply_committed("terminal");
}

// Covers: add/remove chrome uses role fg signs, soft wash, tinted plain content
// Owner: tui theme palette mapping
#[test]
fn scheme_diff_chrome_washes_row_with_fg_signs() {
    Theme::apply_committed("terminal");
    Theme::apply_committed("one-half-dark");
    let palette = Palette::current();
    let add_wash = palette.diff_add_wash.expect("add wash").color;
    let del_wash = palette.diff_del_wash.expect("del wash").color;
    assert_ne!(add_wash, del_wash);

    let add = Theme::tool_diff_chrome(rho_protocol::display::DiffRowKind::Added);
    let del = Theme::tool_diff_chrome(rho_protocol::display::DiffRowKind::Removed);
    // Signs: role foreground on the same soft wash as the row (not a solid gutter).
    assert_eq!(add.sign.fg, Some(palette.success));
    assert_eq!(del.sign.fg, Some(palette.error));
    assert_eq!(add.sign.bg, Some(add_wash));
    assert_eq!(del.sign.bg, Some(del_wash));
    // washed() carries the row wash onto column bases; plain content is body text on the wash.
    assert_eq!(add.washed(Theme::tool_diff_gutter()).bg, Some(add_wash));
    assert_eq!(add.plain().fg, Theme::text().fg);
    assert_eq!(add.plain().bg, Some(add_wash));
    assert_eq!(del.plain().fg, Theme::text().fg);
    assert_eq!(del.plain().bg, Some(del_wash));
    assert_eq!(del.washed(Theme::text()).bg, Some(del_wash));
    // Context has no wash or role sign; plain content stays body text.
    let ctx = Theme::tool_diff_chrome(rho_protocol::display::DiffRowKind::Context);
    assert_eq!(ctx.sign, Theme::text());
    assert_eq!(ctx.plain(), Theme::text());
    assert_eq!(ctx.washed(Theme::text()).bg, None);

    Theme::apply_committed("terminal");
}

// Covers: sampled / named-scheme diff washes stay at least GitHub's 15% overlay
// and never collapse to the surface or the solid role color.
// Owner: tui theme palette mapping
#[test]
fn sampled_diff_wash_beats_github_overlay_on_light_and_dark() {
    Theme::apply_committed("terminal");
    const GITHUB_ALPHA: f32 = 0x26 as f32 / 255.0;
    let schemes = [
        "one-half-dark",
        "one-half-light",
        "monochrome-dark",
        "monochrome-light",
        "nord",
        "dracula",
        "gruvbox-dark",
        "catppuccin-mocha",
        "rho-blue",
    ];
    for id in schemes {
        Theme::apply_committed(id);
        let scheme = theme_scheme::resolve_fixed_scheme(id).unwrap().expect(id);
        let palette = Palette::current();
        let add = palette.diff_add_wash.expect(id).rgb.expect("add rgb");
        let del = palette.diff_del_wash.expect(id).rgb.expect("del rgb");
        let bg = scheme.background;
        let green = scheme_ansi(&scheme, AnsiColor::Green);
        let red = scheme_ansi(&scheme, AnsiColor::Red);
        let add_floor = bg.blend_toward(green, GITHUB_ALPHA);
        let del_floor = bg.blend_toward(red, GITHUB_ALPHA);
        assert_ne!(add, bg, "{id} add wash must leave the surface");
        assert_ne!(del, bg, "{id} del wash must leave the surface");
        assert_ne!(add, green, "{id} add wash must not be solid green");
        assert_ne!(del, red, "{id} del wash must not be solid red");
        assert!(
            rgb_dist2(add, bg) >= rgb_dist2(add_floor, bg),
            "{id} add wash weaker than GitHub 15% overlay"
        );
        assert!(
            rgb_dist2(del, bg) >= rgb_dist2(del_floor, bg),
            "{id} del wash weaker than GitHub 15% overlay"
        );
    }

    let sampled = TerminalPalette {
        background: Rgb::new(13, 17, 23),
        ansi: HashMap::from([
            (AnsiColor::Green, Rgb::new(63, 185, 80)),
            (AnsiColor::Red, Rgb::new(255, 123, 114)),
        ]),
    };
    let palette = Palette::from_terminal(Some(&sampled));
    assert!(palette.diff_add_wash.is_some());
    assert!(palette.diff_del_wash.is_some());
    let add = palette.diff_add_wash.unwrap().rgb.unwrap();
    assert_ne!(add, sampled.background);

    // Near-surface ANSI green/red must still leave the background after rounding.
    let collapsed = TerminalPalette {
        background: Rgb::new(0, 0, 0),
        ansi: HashMap::from([
            (AnsiColor::Green, Rgb::new(0, 1, 0)),
            (AnsiColor::Red, Rgb::new(1, 0, 0)),
        ]),
    };
    let collapsed_palette = Palette::from_terminal(Some(&collapsed));
    let collapsed_add = collapsed_palette
        .diff_add_wash
        .expect("near-surface green still washes")
        .rgb
        .expect("add rgb");
    let collapsed_del = collapsed_palette
        .diff_del_wash
        .expect("near-surface red still washes")
        .rgb
        .expect("del rgb");
    assert_ne!(collapsed_add, collapsed.background);
    assert_ne!(collapsed_del, collapsed.background);

    let matrix = crate::tui::theme_terminal::matrix_fixture_palette();
    let matrix_palette = Palette::from_terminal(Some(&matrix));
    assert!(
        matrix_palette.diff_add_wash.is_some(),
        "matrix fixture must paint add wash"
    );
    assert_eq!(
        matrix_palette.diff_add_wash.unwrap().rgb.unwrap(),
        Rgb::new(0x16, 0x2f, 0x21)
    );
    assert_eq!(
        matrix_palette.diff_del_wash.unwrap().rgb.unwrap(),
        Rgb::new(0x38, 0x24, 0x27)
    );

    Theme::apply_committed("terminal");
}

fn rgb_dist2(left: Rgb, right: Rgb) -> i32 {
    let dr = i32::from(left.red) - i32::from(right.red);
    let dg = i32::from(left.green) - i32::from(right.green);
    let db = i32::from(left.blue) - i32::from(right.blue);
    dr * dr + dg * dg + db * db
}

// Covers: brand/version roles use sampled terminal RGB, not bare Color::Cyan/Green
// Owner: tui theme palette mapping
#[test]
fn terminal_palette_drives_brand_and_success_rgb() {
    let ansi = HashMap::from([
        (AnsiColor::Cyan, Rgb::new(10, 20, 30)),
        (AnsiColor::Green, Rgb::new(40, 50, 60)),
        (AnsiColor::Yellow, Rgb::new(70, 80, 90)),
        (AnsiColor::Red, Rgb::new(100, 110, 120)),
        (AnsiColor::Magenta, Rgb::new(130, 140, 150)),
        (AnsiColor::White, Rgb::new(200, 200, 200)),
    ]);
    let terminal = TerminalPalette {
        background: Rgb::new(0, 0, 0),
        ansi,
    };
    let palette = Palette::from_terminal(Some(&terminal));
    assert_eq!(palette.accent, Color::Rgb(10, 20, 30));
    assert_eq!(palette.success, Color::Rgb(40, 50, 60));
    assert_eq!(palette.warning, Color::Rgb(70, 80, 90));
    assert_eq!(palette.error, Color::Rgb(100, 110, 120));
    assert_eq!(palette.skill, Color::Rgb(130, 140, 150));

    // Sampled green/red also drive optional diff row washes.
    assert!(palette.diff_add_wash.is_some());
    assert!(palette.diff_del_wash.is_some());

    // Without a sample, keep named ANSI so the host can still paint them.
    // Skip harsh named-ANSI backgrounds for diff chrome.
    let fallback = Palette::from_terminal(None);
    assert_eq!(fallback.accent, Color::Cyan);
    assert_eq!(fallback.success, Color::Green);
    assert!(fallback.diff_add_wash.is_none());
    assert!(fallback.diff_del_wash.is_none());
}

// Covers: bright warning yellow is darkened on light surfaces for Auto/status text
// Owner: tui theme palette mapping
#[test]
fn role_ink_darkens_bright_yellow_on_light_surface() {
    let light = Rgb::new(250, 250, 250);
    let bright_yellow = Color::Rgb(0xf1, 0xfa, 0x8c);
    let adjusted = role_ink(bright_yellow, Some(light));
    let Color::Rgb(red, green, blue) = adjusted else {
        panic!("expected rgb ink, got {adjusted:?}");
    };
    let ink = Rgb::new(red, green, blue);
    assert!(
        ink.luminance() + ROLE_INK_MARGIN <= light.luminance(),
        "warning ink should sit clearly below light surface: {ink:?}"
    );
    // Still warm, not pure gray/black.
    assert!(
        red > blue && green > blue,
        "should keep a warm yellow/amber cast"
    );

    let dark = Rgb::new(20, 20, 20);
    assert_eq!(
        role_ink(bright_yellow, Some(dark)),
        bright_yellow,
        "bright yellow stays on dark surfaces"
    );
}

// Covers: apply commits and bumps the generation; preview does not commit;
// cancel restores committed
// Owner: tui theme state
#[test]
fn preview_then_cancel_restores_committed() {
    Theme::apply_committed("terminal");
    let generation = Theme::generation();
    Theme::apply_committed("one-half-dark");
    assert_eq!(Theme::committed_id(), "one-half-dark");
    assert_eq!(Theme::active_id(), "one-half-dark");
    assert!(Theme::generation() > generation);

    Theme::preview("monochrome-light");
    assert_eq!(Theme::committed_id(), "one-half-dark");
    assert_eq!(Theme::active_id(), "monochrome-light");

    Theme::cancel_preview();
    assert_eq!(Theme::committed_id(), "one-half-dark");
    assert_eq!(Theme::active_id(), "one-half-dark");

    Theme::apply_committed("terminal");
}

// Covers: re-applying the active theme is not a change, so it does not bump
// the generation that triggers a full repaint
// Owner: tui theme state
#[test]
fn reapplying_the_active_theme_keeps_the_generation() {
    Theme::apply_committed("terminal");
    let generation = Theme::generation();
    Theme::apply_committed("terminal");
    assert_eq!(Theme::generation(), generation);
}

// Covers: text on a selected or hovered row, such as a session's age, `asks`
// and a file's counts, in the color of the row or close to it.
// Owner: theme and shared list (unit): a picture of one theme says nothing of
// the others.
#[test]
fn text_reads_on_a_filled_row_in_every_theme() {
    for theme in super::theme_scheme::list_themes_in(/*custom_dir*/ None) {
        Theme::apply_committed(theme.id());
        let inks = [
            Theme::dim(),
            Theme::accent(),
            Theme::success(),
            Theme::warning(),
            Theme::error(),
        ];
        for fill in [Theme::list_selection(), Theme::list_hover()] {
            let mut terminal = Terminal::new(TestBackend::new(5, 1)).unwrap();
            let drawn = terminal.draw(|frame| {
                let mut list = List::default();
                list.measure(/*above*/ 0, /*rows*/ 1);
                let viewport = list.viewport(
                    frame.area(),
                    &mut Scroll::default(),
                    /*selected*/ None,
                    /*extra*/ 0,
                );
                let item = Item {
                    heading: None,
                    lines: vec![Line::from_iter(inks.map(|ink| Span::styled("x", ink)))],
                    selected: Some(fill),
                    hover: None,
                };
                viewport.item::<HostClick>(frame, /*start*/ 0, item, /*target*/ None);
            });
            for (at, cell) in drawn.unwrap().buffer.content().iter().enumerate() {
                let what = format!("{}, {:?}", theme.id(), inks[at]);
                match (cell.fg, cell.bg) {
                    (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) => {
                        let contrast = Rgb::new(r, g, b).contrast(Rgb::new(br, bg, bb));
                        assert!(contrast >= 4.5, "{what}: {contrast}");
                    }
                    // The terminal's own colors, unknown here.
                    (ink, _) => assert_eq!(ink, Color::Reset, "{what}"),
                }
            }
        }
    }
    Theme::apply_committed("terminal");
}
