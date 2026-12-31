use pretty_assertions::assert_eq;
use ratatui::layout::Rect;

use super::{
    bottom_chrome_heights, split_interactive_budget, terminal_meets_minimum,
    visible_composer_start, BottomChrome, InteractiveBudget, ScreenLayout, StackedBand,
    MIN_TERMINAL_HEIGHT, MIN_TERMINAL_WIDTH,
};

/// Lay the stacked bands out below a fixed history panel, mirroring the
/// `y`-walk in `build_screen_layout` without standing up a whole `App`.
fn layout_with_band_heights(agents: u16, processes: u16, pending: u16) -> ScreenLayout {
    const WIDTH: u16 = 80;
    let history = Rect::new(0, 0, WIDTH, 4);
    let mut y = history.bottom();
    let mut place = |height: u16| {
        let rect = Rect::new(0, y, WIDTH, height);
        y += height;
        rect
    };
    let agents = place(agents);
    let processes = place(processes);
    let workflows = place(0);
    let pending_input = place(pending);
    let request_divider = place(0);
    let request = place(0);
    let top_divider = place(1);
    ScreenLayout {
        history,
        history_content: history,
        history_scrollbar: None,
        activity_gap: None,
        activity_rail: None,
        jump_to_bottom: None,
        agents,
        processes,
        workflows,
        pending_input,
        request_divider,
        request,
        request_start: 0,
        top_divider,
        composer: place(1),
        bottom_divider: place(1),
        statusline: place(2),
        commands: Rect::new(0, y, WIDTH, 0),
        composer_start: 0,
        history_len: 0,
    }
}

// Covers: moving the caret within the visible composer must not move the text
// under an active pointer gesture.
// Owner: pure layout
#[test]
fn composer_view_stays_put_until_cursor_leaves_it() {
    assert_eq!(visible_composer_start(9, 10, 3, 0), 7);
    assert_eq!(visible_composer_start(7, 10, 3, 7), 7);
    assert_eq!(visible_composer_start(8, 10, 3, 7), 7);
    assert_eq!(visible_composer_start(6, 10, 3, 7), 6);
    assert_eq!(visible_composer_start(9, 10, 3, 6), 7);
    assert_eq!(visible_composer_start(0, 2, 3, 1), 0);
}

// Covers: tiny terminals must not enter the normal chrome layout.
// Owner: pure layout
#[test]
fn terminal_minimum_rejects_short_or_narrow_areas() {
    let cases = [
        (MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT, true),
        (MIN_TERMINAL_WIDTH - 1, MIN_TERMINAL_HEIGHT, false),
        (MIN_TERMINAL_WIDTH, MIN_TERMINAL_HEIGHT - 1, false),
        (0, 0, false),
        (80, 24, true),
    ];
    for (width, height, expected) in cases {
        assert_eq!(
            terminal_meets_minimum(Rect::new(0, 0, width, height)),
            expected,
            "area {width}x{height}"
        );
    }
}

// Covers: statusline cannot consume the last composer row on short terminals.
// Owner: pure layout
#[test]
fn bottom_chrome_keeps_composer_row_before_statusline() {
    let cases = [
        (
            4usize,
            2usize,
            1usize,
            0usize,
            BottomChrome {
                statusline_height: 2,
                bottom_divider_height: 1,
                command_height: 0,
            },
        ),
        (
            3,
            2,
            1,
            0,
            BottomChrome {
                statusline_height: 2,
                bottom_divider_height: 0,
                command_height: 0,
            },
        ),
        (
            2,
            2,
            1,
            0,
            BottomChrome {
                statusline_height: 1,
                bottom_divider_height: 0,
                command_height: 0,
            },
        ),
        (
            1,
            2,
            1,
            0,
            BottomChrome {
                statusline_height: 0,
                bottom_divider_height: 0,
                command_height: 0,
            },
        ),
        (
            6,
            2,
            1,
            3,
            BottomChrome {
                statusline_height: 2,
                bottom_divider_height: 1,
                command_height: 2,
            },
        ),
        (
            4,
            2,
            0,
            0,
            BottomChrome {
                statusline_height: 2,
                bottom_divider_height: 1,
                command_height: 0,
            },
        ),
    ];

    for (height, desired_statusline, composer_lines, command_lines, expected) in cases {
        assert_eq!(
            bottom_chrome_heights(height, desired_statusline, composer_lines, command_lines),
            expected,
            "height={height} statusline={desired_statusline} composer={composer_lines} commands={command_lines}"
        );
        let reserved =
            expected.statusline_height + expected.bottom_divider_height + expected.command_height;
        let available_above = height.saturating_sub(reserved);
        if composer_lines > 0 {
            assert!(
                available_above >= 1,
                "composer lost its row at height={height}"
            );
        }
    }
}

// Covers: interactive claims follow a single priority order and keep the
// activity-history floor.
// Owner: pure layout
#[test]
fn interactive_split_follows_claim_priority() {
    let split = split_interactive_budget(InteractiveBudget {
        budget: 8,
        composer_lines: 3,
        message_rows_kept: 1,
        desired_request: 0,
        desired_pending: 5,
        desired_agents: 2,
        desired_processes: 2,
        desired_workflows: 0,
        activity_floor: 1,
    });
    assert_eq!(split.composer, 1);
    assert_eq!(split.pending_input, 2);
    assert_eq!(split.agents, 2);
    assert_eq!(split.processes, 2);
    assert_eq!(split.history, 1);

    let grown = split_interactive_budget(InteractiveBudget {
        budget: 10,
        composer_lines: 1,
        message_rows_kept: 1,
        desired_request: 0,
        desired_pending: 5,
        desired_agents: 2,
        desired_processes: 2,
        desired_workflows: 0,
        activity_floor: 1,
    });
    assert_eq!(grown.composer, 1);
    assert_eq!(grown.pending_input, 4);
    assert_eq!(grown.agents, 2);
    assert_eq!(grown.processes, 2);
    assert_eq!(grown.history, 1);

    let starved = split_interactive_budget(InteractiveBudget {
        budget: 4,
        composer_lines: 2,
        message_rows_kept: 1,
        desired_request: 0,
        desired_pending: 3,
        desired_agents: 2,
        desired_processes: 2,
        desired_workflows: 0,
        activity_floor: 1,
    });
    assert_eq!(starved.composer, 1);
    assert_eq!(starved.pending_input, 2);
    assert_eq!(starved.agents, 0);
    assert_eq!(starved.processes, 0);
    assert_eq!(starved.history, 1);
}

// Covers: whichever of a request and the message has the keyboard keeps a row
// on the shortest screens, and a long message its floor on others.
// Owner: pure layout
#[test]
fn a_request_and_a_message_share_the_rows() {
    for (budget, message_rows_kept, request, composer) in [
        (1, 0, 1, 0),
        (1, 1, 0, 1),
        (3, 1, 2, 1),
        (8, 1, 4, 3),
        (20, 0, 9, 5),
    ] {
        let split = split_interactive_budget(InteractiveBudget {
            budget,
            composer_lines: 5,
            message_rows_kept,
            desired_request: 9,
            desired_pending: 0,
            desired_agents: 0,
            desired_processes: 0,
            desired_workflows: 0,
            activity_floor: 1,
        });
        assert_eq!(
            (split.request, split.composer),
            (request, composer),
            "budget {budget}, message keeps {message_rows_kept}"
        );
    }
}

// Covers: the activity tree must terminate at the last visible rail. Pending
// input is queued text, not active work, so it never extends the `├`/`└` chain.
// Owner: pure layout
#[test]
fn rail_connectors_ignore_the_pending_input_band() {
    let layout =
        layout_with_band_heights(/*agents*/ 1, /*processes*/ 1, /*pending*/ 2);
    assert!(layout.rail_continues_below(StackedBand::Agents));
    assert!(!layout.rail_continues_below(StackedBand::Processes));

    // Processes hidden: the agent rail is now the last rail even though
    // pending input still paints below it.
    let no_processes = layout_with_band_heights(1, 0, 2);
    assert!(!no_processes.rail_continues_below(StackedBand::Agents));

    let no_pending = layout_with_band_heights(1, 1, 0);
    assert!(no_pending.rail_continues_below(StackedBand::Agents));
    assert!(!no_pending.rail_continues_below(StackedBand::Processes));
}
