use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::*;
use crate::tui::surface::tree::{Focusable, SurfaceTree, Target};

fn text(text: &str) -> Node {
    Node::Text {
        text: text.to_owned(),
        role: TextRole::Body,
    }
}

fn field(label: &str, value: &str) -> Node {
    Node::Field {
        focus: None,
        label: label.to_owned(),
        value: value.to_owned(),
        placeholder: String::new(),
        kind: FieldKind::Short,
        failures: Vec::new(),
    }
}

fn checkbox(label: &str) -> Node {
    Node::CheckBox {
        focus: None,
        label: label.to_owned(),
        checked: false,
        failures: Vec::new(),
    }
}

fn rows(root: Node, focusables: Vec<Focusable>, width: usize) -> Vec<String> {
    let view = SurfaceView {
        stands_for: Box::default(),
        tree: Arc::new(SurfaceTree { root, focusables }),
        keyboard: Keyboard::Away { reachable: false },
    };
    surface_lines(&view, width)
        .into_iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect()
}

/// What a surface draws inside its frame, given `width` columns there.
fn drawn(root: Node, width: usize) -> Vec<String> {
    drawn_with(root, Vec::new(), width)
}

fn drawn_with(root: Node, focusables: Vec<Focusable>, width: usize) -> Vec<String> {
    let rows = rows(root, focusables, width + 4);
    rows[1..rows.len() - 1]
        .iter()
        .map(|row| {
            let inside = row.trim_start_matches("│ ").trim_end_matches(" │");
            inside.trim_end().to_owned()
        })
        .collect()
}

// Covers: a row must not overflow a narrow terminal, where it stacks its
// children, nor waste a wide one, where they sit side by side.
// Owner: pure layout
#[test]
fn row_lays_children_out_by_the_width_it_has() {
    let row = || Node::Row(vec![text("alpha beta gamma"), text("delta epsilon zeta")]);
    let cases: [(&str, usize, &[&str]); 3] = [
        (
            "natural widths fit",
            40,
            &["alpha beta gamma  delta epsilon zeta"],
        ),
        (
            "equal columns, each wrapped",
            30,
            &["alpha beta      delta epsilon", "gamma           zeta"],
        ),
        (
            "too narrow for columns",
            20,
            &["alpha beta gamma", "delta epsilon zeta"],
        ),
    ];
    for (name, width, expected) in cases {
        assert_eq!(drawn(row(), width), expected, "{name}");
    }
}

// Covers: a column must keep a control's own lines together and set groups
// apart, or a form reads as one run of lines.
// Owner: pure layout
#[test]
fn column_sets_groups_apart_and_keeps_each_together() {
    let form = Node::Column(vec![
        text("Signup"),
        text("Two steps."),
        field("Name", "Ada"),
        checkbox("Email me"),
        checkbox("Text me"),
        Node::Divider,
        text("Done"),
    ]);
    assert_eq!(
        drawn(form, 12),
        [
            "Signup",
            "Two steps.",
            "",
            "Name",
            " Ada",
            "",
            "□ Email me",
            "□ Text me",
            "────────────",
            "Done",
        ]
    );
}

// Covers: a row wider than the transcript corrupts the rows around it, so
// no control may draw past the width it is given, however narrow.
// Owner: pure layout
#[test]
fn surface_stays_within_its_width() {
    let surface = || {
        Node::Card(Box::new(Node::Column(vec![
            text("**A title longer than a narrow terminal**"),
            field("Name", "a value longer than a narrow terminal"),
            checkbox("Email me updates"),
            Node::Tabs {
                focus: 0,
                titles: vec!["Inputs".to_owned(), "Media".to_owned()],
                active: 0,
                body: None,
            },
            Node::Slider {
                focus: None,
                label: "Seats".to_owned(),
                value: 3.0,
                min: 1.0,
                max: 10.0,
                failures: Vec::new(),
            },
            Node::Collapsible {
                focus: 0,
                title: "Agree to the terms?".to_owned(),
                icon: Some("help".to_owned()),
                actions: vec![
                    Node::Button {
                        focus: 1,
                        // A label from bound data can hold a control character.
                        label: "Read\tthem".to_owned(),
                        variant: ButtonVariant::Default,
                        failures: vec![Failure {
                            message: "Open them first".to_owned(),
                            blocks: true,
                        }],
                    },
                    checkbox("Agreed"),
                ],
                content: Some(Box::new(field("Name", "Ada"))),
            },
            Node::Row(vec![
                Node::Button {
                    focus: 1,
                    label: "Cancel".to_owned(),
                    variant: ButtonVariant::Default,
                    failures: Vec::new(),
                },
                Node::Button {
                    focus: 2,
                    label: "Submit".to_owned(),
                    variant: ButtonVariant::Primary,
                    failures: Vec::new(),
                },
            ]),
        ])))
    };
    for width in 1..=40 {
        let widest = rows(surface(), Vec::new(), width)
            .iter()
            .map(|row| display_width(row))
            .max();
        assert!(widest <= Some(width), "{widest:?} columns at width {width}");
    }
}

// Covers: the actions of a list must start and end at the same place on every
// row whatever their labels, their number, their state or a heading between
// them, and give the title the room when the width is short, or the list reads
// as ragged rows.
// Owner: pure layout
#[test]
fn collapsibles_of_a_column_share_one_block_of_actions() {
    let button = |label: &str| Node::Button {
        focus: usize::from(label == "Yes"),
        label: label.to_owned(),
        variant: match label {
            "File" => ButtonVariant::Primary,
            _ => ButtonVariant::Default,
        },
        failures: Vec::new(),
    };
    let item = |title: &str, icon: Option<&str>, actions: Vec<Node>| Node::Collapsible {
        focus: 0,
        title: title.to_owned(),
        icon: icon.map(str::to_owned),
        actions,
        content: None,
    };
    let list = |width| {
        let root = Node::Column(vec![
            item(
                "Token store?",
                Some("help"),
                vec![button("File"), button("Keyring")],
            ),
            item(
                "Rollout?",
                None,
                vec![button("5%"), button("25%"), button("All")],
            ),
            item(
                "Changelog?",
                Some("help"),
                vec![button("Yes"), button("No")],
            ),
            item(
                "Notes",
                Some("info"),
                vec![text("**3** left"), button("Open")],
            ),
            item("Release", None, vec![button("View")]),
            item(
                "Access?",
                None,
                vec![button("Only invited people"), button("All")],
            ),
            item("Nothing to decide", None, Vec::new()),
            text("**Later**"),
            item("Ship?", None, vec![button("Go"), button("Wait")]),
            // Another column has its own list.
            Node::Column(vec![item("Apart?", None, vec![button("Go")])]),
        ]);
        let controls = [Control::Modal, Control::Button(Button::Sent)];
        let focusables = controls.map(|control| Focusable {
            target: Target {
                component: "any".to_owned(),
                scope: rho_a2ui::Scope::root(),
            },
            control,
        });
        drawn_with(root, focusables.to_vec(), width)
    };
    let cases: [(&str, usize, &[&str]); 2] = [
        (
            "beside the titles",
            72,
            &[
                "▸ ? Token store?                               [[File    ]]  [ Keyring ]",
                "▸   Rollout?                                   [ 5%  ]  [ 25% ]  [ All ]",
                "▸ ? Changelog?                                 ✓ Yes         [ No      ]",
                "▸ ℹ Notes                                        3 left      [ Open    ]",
                "▸   Release                                    [ View                  ]",
                "▸   Access?",
                "    [ Only invited people           ]  [ All                           ]",
                "▸   Nothing to decide",
                "",
                "Later",
                "",
                "▸   Ship?                                      [ Go       ]  [ Wait    ]",
                "",
                "▸ Apart?                                                          [ Go ]",
            ],
        ),
        (
            "below every title",
            40,
            &[
                "▸ ? Token store?",
                "    [[File         ]]  [ Keyring       ]",
                "▸   Rollout?",
                "    [ 5%      ]  [ 25%     ]  [ All    ]",
                "▸ ? Changelog?",
                "    ✓ Yes              [ No            ]",
                "▸ ℹ Notes",
                "      3 left           [ Open          ]",
                "▸   Release",
                "    [ View                             ]",
                "▸   Access?",
                "    [ Only invited people              ]",
                "    [ All                              ]",
                "▸   Nothing to decide",
                "",
                "Later",
                "",
                "▸   Ship?",
                "    [ Go            ]  [ Wait          ]",
                "",
                "▸ Apart?                          [ Go ]",
            ],
        ),
    ];
    for (name, width, expected) in cases {
        assert_eq!(list(width), expected, "{name}");
    }
}

// Covers: a surface's rows register no code blocks, so a fence in its text
// must not draw a COPY button that does nothing when clicked.
// Owner: pure layout
#[test]
fn a_fence_in_surface_text_draws_no_copy_button() {
    let fenced = text("```rust\nlet x = 1;\n```");
    assert_eq!(drawn(fenced, 30), ["RUST", "let x = 1;"]);
}
