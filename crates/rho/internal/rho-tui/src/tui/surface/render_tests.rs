use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::*;
use crate::tui::{
    feed_image::{FeedImage, DEFAULT_IMAGE_HEIGHT},
    surface::{
        pictures::{Picture, ShownPictures},
        tree::{
            Align, ChoiceOption, Failure, Focusable, Justify, MediaKind, PictureSize, RowItem,
            SurfaceTree, Target,
        },
    },
};

fn row(nodes: Vec<Node>) -> Node {
    Node::Row {
        items: nodes
            .into_iter()
            .map(|node| RowItem { node, weight: None })
            .collect(),
        justify: Justify::Start,
        align: Align::Stretch,
    }
}
fn column(children: Vec<Node>) -> Node {
    Node::Column {
        children,
        align: Align::Stretch,
    }
}

/// Two short cells, placed as `justify` says.
fn names(justify: Justify) -> Node {
    Node::Row {
        items: ["Ada", "Bob"]
            .map(|name| RowItem {
                node: text(name),
                weight: None,
            })
            .into(),
        justify,
        align: Align::Stretch,
    }
}

fn text(text: &str) -> Node {
    Node::Text {
        text: text.to_owned(),
        role: TextRole::Body,
    }
}

fn field(label: &str, value: &str) -> Node {
    Node::Field {
        touched: false,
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

/// Two options, drawn as chips.
fn chips() -> Node {
    Node::Choices {
        label: String::new(),
        options: [("File", true), ("Keyring", false)]
            .map(|(label, selected)| ChoiceOption {
                label: label.to_owned(),
                selected,
                focus: None,
            })
            .into(),
        multiple: false,
        chips: true,
        failures: Vec::new(),
    }
}

fn rows(root: Node, focusables: Vec<Focusable>, width: usize) -> Vec<String> {
    let view = SurfaceView {
        answered: false,
        stands_for: Box::default(),
        pictures: None,
        searches: Vec::new(),
        tree: Arc::new(SurfaceTree {
            root,
            field_checks: Default::default(),
            focusables,
            lists: Vec::new(),
        }),
        keyboard: Keyboard::Away { reachable: false },
    };
    surface_layout(&view, width, DEFAULT_IMAGE_HEIGHT)
        .lines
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
fn framed(root: Node, focusables: Vec<Focusable>, width: usize) -> Vec<String> {
    let rows = rows(root, focusables, width + 4);
    rows[1..rows.len() - 1]
        .iter()
        .map(|row| {
            let inside = row.trim_start_matches("│ ").trim_end_matches(" │");
            inside.trim_end().to_owned()
        })
        .collect()
}

/// What a surface draws, given `width` columns between its gutter and margin.
fn drawn(root: Node, width: usize) -> Vec<String> {
    let rows = framed(root, Vec::new(), width + GUTTER + layout::MARGIN);
    rows.iter()
        .map(|row| row.strip_prefix("  ").unwrap_or(row).to_owned())
        .collect()
}

// Covers: a row must not overflow a narrow terminal, where it stacks its
// children, nor waste a wide one, where they sit side by side.
// Owner: pure layout
#[test]
fn row_lays_children_out_by_the_width_it_has() {
    let row = || row(vec![text("alpha beta gamma"), text("delta epsilon zeta")]);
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
            &["alpha beta gamma", "", "delta epsilon zeta"],
        ),
    ];
    for (name, width, expected) in cases {
        assert_eq!(drawn(row(), width), expected, "{name}");
    }
}

// Covers: an agent's weights and spacing must place a row's children, and a
// child whose share is small but enough for it must not stack the row.
// Owner: pure layout
#[test]
fn row_shares_out_its_width_as_the_agent_asked() {
    let weighted = |cells: Vec<(Node, f64)>| Node::Row {
        items: cells
            .into_iter()
            .map(|(node, weight)| RowItem {
                node,
                weight: Some(weight),
            })
            .collect(),
        justify: Justify::Start,
        align: Align::Stretch,
    };
    let prices = weighted(vec![(text("2 items"), 1.0), (text("$20"), 1.0)]);
    let cases = [
        (
            "a share smaller than a column",
            weighted(vec![(text("Qty"), 1.0), (text("Name"), 6.0)]),
            "Qty   Name",
        ),
        (
            "a weighted row in a row",
            row(vec![text("Order"), prices]),
            "Order               2 items   $20",
        ),
        (
            "a field that would leave its weighted neighbour no room",
            Node::Row {
                items: vec![
                    RowItem {
                        node: field("", "Ada"),
                        weight: None,
                    },
                    RowItem {
                        node: text("Owner"),
                        weight: Some(1.0),
                    },
                ],
                justify: Justify::Start,
                align: Align::Stretch,
            },
            "[Ada             ]  Owner",
        ),
        (
            "end",
            names(Justify::End),
            "                              Ada  Bob",
        ),
        (
            "apart",
            names(Justify::Between),
            "Ada                                Bob",
        ),
    ];
    for (name, row, expected) in cases {
        assert_eq!(drawn(row, /*width*/ 38), [expected], "{name}");
    }
}

// Covers: a column must keep a control's own lines together and set groups
// apart, or a form reads as one run of lines.
// Owner: pure layout
#[test]
fn column_sets_groups_apart_and_keeps_each_together() {
    let form = column(vec![
        text("Signup"),
        text("Two steps."),
        field("Name", "Ada"),
        checkbox("Email me"),
        checkbox("Text me"),
        Node::Divider,
        text("Done"),
    ]);
    assert_eq!(
        drawn(form, /*width*/ 12),
        [
            "Signup",
            "Two steps.",
            "",
            "Name",
            "[Ada       ]",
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
        Node::Card(Box::new(column(vec![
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
                            required: None,
                            message: "Open them first".to_owned(),
                            blocks: true,
                        }],
                    },
                    checkbox("Agreed"),
                ],
                content: Some(Box::new(field("Name", "Ada"))),
            },
            row(vec![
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
        let root = column(vec![
            item(
                "Token store?",
                Some("help"),
                vec![button("File"), button("Keyring")],
            ),
            item(
                "Rollout?",
                /*icon*/ None,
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
            item("Release", /*icon*/ None, vec![button("View")]),
            item("Backend?", Some("help"), vec![chips()]),
            item("Renew the key", /*icon*/ None, vec![checkbox("Done")]),
            item(
                "Access?",
                /*icon*/ None,
                vec![button("Only invited people"), button("All")],
            ),
            item("Nothing to decide", /*icon*/ None, Vec::new()),
            text("**Later**"),
            item(
                "Ship?",
                /*icon*/ None,
                vec![button("Go"), button("Wait")],
            ),
            // Another column has its own list.
            column(vec![item("Apart?", /*icon*/ None, vec![button("Go")])]),
        ]);
        let controls = [Control::Modal, Control::Button(Button::Sent)];
        let focusables = controls.map(|control| Focusable {
            target: Target {
                component: "any".to_owned(),
                scope: rho_a2ui::Scope::root(),
            },
            control,
            locked: false,
        });
        framed(root, focusables.to_vec(), width)
    };
    let cases: [(&str, usize, &[&str]); 2] = [
        (
            "beside the titles",
            72,
            &[
                "▸ ? Token store?                               [[File    ]]  [ Keyring ]",
                "▸   Rollout?                                   [ 5%  ]  [ 25% ]  [ All ]",
                "▸ ? Changelog?                                 ✓ Yes         [ No      ]",
                "▸ i Notes                                        3 left      [ Open    ]",
                "▸   Release                                    [ View                  ]",
                "▸ ? Backend?                                    ● File        ○ Keyring",
                "▸   Renew the key                               □ Done",
                "▸   Access?",
                "    [ Only invited people           ]  [ All                           ]",
                "▸   Nothing to decide",
                "",
                "  Later",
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
                "▸ i Notes",
                "      3 left           [ Open          ]",
                "▸   Release",
                "    [ View                             ]",
                "▸ ? Backend?",
                "     ● File             ○ Keyring",
                "▸   Renew the key",
                "     □ Done",
                "▸   Access?",
                "    [ Only invited people              ]",
                "    [ All                              ]",
                "▸   Nothing to decide",
                "",
                "  Later",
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

// Covers: a column that places its children at its end must leave alone what
// fills it, or a list moves sideways whenever an item opens and a rule shrinks
// to a dash.
// Owner: pure layout
#[test]
fn aligned_column_leaves_what_fills_it_in_place() {
    let item = || Node::Collapsible {
        focus: 0,
        title: "Billing".to_owned(),
        icon: None,
        actions: Vec::new(),
        content: None,
    };
    let faq = "               FAQ";
    let rule = "  ────────────────";
    let nested_rule = column(vec![Node::VerticalRule]);
    let cases = [
        ("list", item(), vec![faq, "", "▸ Billing"]),
        (
            "nested list",
            column(vec![item()]),
            vec![faq, "", "▸ Billing"],
        ),
        ("rule", Node::VerticalRule, vec![faq, rule]),
        ("nested rule", nested_rule, vec![faq, "", rule]),
    ];
    for (name, child, expected) in cases {
        let root = Node::Column {
            children: vec![text("FAQ"), child],
            align: Align::End,
        };
        assert_eq!(framed(root, Vec::new(), /*width*/ 20), expected, "{name}");
    }
}

// Covers: a container inside a centered column must not place its content a
// second time, or each level of nesting moves it further to the right.
// Owner: pure layout
#[test]
fn nested_containers_keep_centered_content_centered() {
    let centered = |child| Node::Column {
        children: vec![child],
        align: Align::Center,
    };
    let cases = [
        ("text", text("Ada  Bob")),
        ("column", centered(text("Ada  Bob"))),
        ("two columns", centered(centered(text("Ada  Bob")))),
        ("row at its start", names(Justify::Start)),
        ("centered row", names(Justify::Center)),
        ("row at its end", names(Justify::End)),
        ("evenly spaced row", names(Justify::Evenly)),
    ];
    for (name, child) in cases {
        let expected = format!("{}Ada  Bob", " ".repeat(16));
        assert_eq!(drawn(centered(child), /*width*/ 40), [expected], "{name}");
    }
}

// Covers: wrapping a note cannot lose a word or move the editing caret to a different character.
// Owner: pure layout
#[test]
fn wrapped_field_preserves_the_caret() {
    for (text, width, cursor, expected) in [
        ("safe to deploy", 10, 8, vec!["safe to ", "|deploy"]),
        ("test", 4, 4, vec!["test", "| "]),
        ("abcd efgh", 4, 5, vec!["abcd", " |efg", "h"]),
        ("a\n界b", 3, 3, vec!["a", "界|b"]),
        ("abcdef", 3, 4, vec!["abc", "d|ef"]),
    ] {
        let rows = field::field_rows(text, Some(cursor), FieldKind::Long, width, Style::default());
        let visible: Vec<String> = rows
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|span| {
                        if span.style.add_modifier.contains(Modifier::REVERSED) {
                            format!("|{}", span.content)
                        } else {
                            span.content.into_owned()
                        }
                    })
                    .collect()
            })
            .collect();
        assert_eq!(visible, expected, "{text}");
    }
}

fn image(size: PictureSize) -> Node {
    Node::Media {
        kind: MediaKind::Image(Some(size)),
        description: "What it shows".into(),
        url: "shot.png".into(),
    }
}

// Covers: a picture's cells must follow every step of the layout, or it is
// drawn over the text and frame around it, and must be free before the file
// is read, or the rows below jump when it arrives.
// Owner: pure layout. A PTY has no pixels to check.
#[test]
fn a_picture_has_free_cells_of_its_own_before_it_is_read() {
    let picker = ratatui_image::picker::Picker::halfblocks();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(4, 4)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let ready = FeedImage::decode(png.get_ref())
        .unwrap()
        .to_feed_image(&picker);
    let item = |content: Node| Node::Collapsible {
        focus: 0,
        title: "Merge?".into(),
        icon: None,
        actions: Vec::new(),
        content: Some(Box::new(content)),
    };
    let modal = |content: Node| Node::Modal {
        focus: 0,
        label: "Details".into(),
        content: Some(Box::new(content)),
    };
    let cases = [
        ("large", image(PictureSize::Large), 80, vec![(1..17, 4..60)]),
        (
            "under text in an item",
            column(vec![item(column(vec![
                text("Which one?"),
                image(PictureSize::Large),
            ]))]),
            80,
            vec![(4..20, 4..60)],
        ),
        (
            "in an item with choices beside its title",
            column(vec![Node::Collapsible {
                focus: 0,
                title: "Which one?".into(),
                icon: None,
                actions: vec![chips()],
                content: Some(Box::new(image(PictureSize::Large))),
            }]),
            80,
            vec![(2..18, 4..60)],
        ),
        (
            "two share a row",
            row(vec![image(PictureSize::Large), image(PictureSize::Large)]),
            80,
            vec![(1..11, 4..39), (1..11, 41..76)],
        ),
        (
            "small, beside text",
            row(vec![text("Ada"), image(PictureSize::Small)]),
            80,
            vec![(1..5, 9..22)],
        ),
        (
            "small, before text that needs the rest of the row",
            row(vec![
                image(PictureSize::Small),
                text(&"word ".repeat(20)),
                image(PictureSize::Small),
            ]),
            80,
            vec![(1..5, 4..17), (1..5, 63..76)],
        ),
        (
            "small ones share a row that is a cell too narrow",
            row(vec![image(PictureSize::Small); 5]),
            80,
            vec![
                (1..5, 4..17),
                (1..5, 19..32),
                (1..5, 34..47),
                (1..5, 49..62),
                (1..5, 64..76),
            ],
        ),
        (
            "at the bottom of its row",
            Node::Row {
                items: [text("a\n\nb\n\nc\n\nd"), image(PictureSize::Small)]
                    .map(|node| RowItem { node, weight: None })
                    .into(),
                justify: Justify::Start,
                align: Align::End,
            },
            80,
            vec![(3..7, 7..20)],
        ),
        (
            "in a card's dialog",
            column(vec![Node::Card(Box::new(modal(image(
                PictureSize::Medium,
            ))))]),
            80,
            vec![(3..11, 5..31)],
        ),
        (
            "narrow",
            image(PictureSize::Header),
            24,
            vec![(1..9, 4..20)],
        ),
    ];
    for (name, root, width, expected) in cases {
        let draw = |picture: Picture| {
            let view = SurfaceView {
                answered: false,
                stands_for: Box::default(),
                pictures: Some(Box::new(ShownPictures {
                    cell: (10, 20),
                    pictures: vec![("shot.png".into(), picture)],
                })),
                searches: Vec::new(),
                tree: Arc::new(SurfaceTree {
                    root: root.clone(),
                    field_checks: Default::default(),
                    focusables: Vec::new(),
                    lists: Vec::new(),
                }),
                keyboard: Keyboard::Away { reachable: false },
            };
            surface_layout(&view, width, DEFAULT_IMAGE_HEIGHT)
        };
        let block = draw(Picture::Ready(ready.clone()));
        let places: Vec<_> = block
            .pictures
            .iter()
            .map(|picture| (picture.rows.clone(), picture.columns.clone()))
            .collect();
        assert_eq!(places, expected, "{name}");
        // The rows of `block` with the cells of the pictures left out.
        let around = |block: &Block| -> Vec<String> {
            let mut around: Vec<Vec<char>> = block
                .lines
                .iter()
                .map(|line| line.to_string().chars().collect())
                .collect();
            for (rows, columns) in &places {
                for row in &mut around[rows.clone()] {
                    row[columns.clone()].fill('#');
                }
            }
            around.into_iter().map(String::from_iter).collect()
        };
        assert_eq!(around(&draw(Picture::Reading)), around(&block), "{name}");
        for (rows, columns) in &places {
            for line in &block.lines[rows.clone()] {
                let line = line.to_string();
                let mut cells = line.chars().skip(columns.start).take(columns.len());
                assert!(cells.all(|cell| cell == ' '), "{name}: {line}");
            }
        }
    }
}

// Covers: a modal inside a card has just one gutter cell. A second cell of
// indentation must not push the last character through the right border.
// Owner: pure layout
#[test]
fn nested_modal_preserves_a_full_width_url() {
    let url = "https://example.org/map";
    let child = Node::Media {
        kind: MediaKind::Image(Some(PictureSize::Large)),
        description: String::new(),
        url: url.into(),
    };
    let modal = Node::Modal {
        focus: 0,
        label: "Details".into(),
        content: Some(Box::new(child)),
    };
    let surface = column(vec![Node::Card(Box::new(modal))]);
    let lines = rows(surface, Vec::new(), url.len() + 11);
    assert!(lines.iter().any(|line| line.contains(url)), "{lines:?}");
}

// Covers: a surface's rows register no code blocks, so a fence in its text
// must not draw a COPY button that does nothing when clicked.
// Owner: pure layout
#[test]
fn a_fence_in_surface_text_draws_no_copy_button() {
    let fenced = text("```rust\nlet x = 1;\n```");
    assert_eq!(drawn(fenced, /*width*/ 30), ["RUST", "let x = 1;"]);
}
