//! Reads of the accessibility tree chrome-headless-shell 158 built for this
//! page, node for node:
//!
//! ```html
//! <title>Page A</title>
//! <main><h1>Alpha</h1><p>Hello <b>world</b> <a href="/b">to B</a></p>
//! <input placeholder="Search docs" value="x">
//! <label><input type=checkbox checked> Remember</label></main>
//! <footer>foot</footer>
//! ```

use super::*;
use pretty_assertions::assert_eq;
use rho_browser::cdp::dom_snapshot::{LayoutTreeSnapshot, NodeTreeSnapshot};
use serde_json::{json, Value};

fn page() -> Vec<AxNode> {
    let node = |id: &str,
                ignored: bool,
                role: &str,
                name: &str,
                children: &[&str],
                dom: Option<i64>,
                extra: Value| {
        let mut node = json!({
            "nodeId": id,
            "ignored": ignored,
            "role": { "type": "role", "value": role },
            "name": { "type": "computedString", "value": name },
            "childIds": children,
        });
        if let Some(dom) = dom {
            node["backendDOMNodeId"] = json!(dom);
        }
        if let Value::Object(extra) = extra {
            node.as_object_mut().unwrap().extend(extra);
        }
        node
    };
    let none = json!({});
    let nodes = json!([
        node(
            "2",
            false,
            "RootWebArea",
            "Page A",
            &["4"],
            Some(2),
            json!({
                "properties": [{ "name": "focusable", "value": { "type": "booleanOrUndefined", "value": true } }]
            })
        ),
        node("4", true, "none", "", &["5"], Some(4), none.clone()),
        node("5", true, "none", "", &["6", "24"], Some(5), none.clone()),
        node(
            "6",
            false,
            "main",
            "",
            &["7", "9", "18", "21"],
            Some(6),
            none.clone()
        ),
        node(
            "24",
            false,
            "contentinfo",
            "",
            &["25"],
            Some(24),
            none.clone()
        ),
        node(
            "7",
            false,
            "heading",
            "Alpha",
            &["8"],
            Some(7),
            json!({
                "properties": [{ "name": "level", "value": { "type": "integer", "value": 1 } }]
            })
        ),
        node(
            "9",
            false,
            "paragraph",
            "",
            &["10", "12", "13", "14"],
            Some(9),
            none.clone()
        ),
        node(
            "18",
            false,
            "textbox",
            "Search docs",
            &["3", "19"],
            Some(18),
            json!({
                "value": { "type": "string", "value": "x" },
                "properties": [{ "name": "focusable", "value": { "type": "booleanOrUndefined", "value": true } }]
            })
        ),
        node(
            "21",
            true,
            "none",
            "",
            &["22", "23"],
            Some(21),
            none.clone()
        ),
        node(
            "22",
            false,
            "checkbox",
            "Remember",
            &[],
            Some(22),
            json!({
                "properties": [
                    { "name": "focusable", "value": { "type": "booleanOrUndefined", "value": true } },
                    { "name": "checked", "value": { "type": "tristate", "value": "true" } }
                ]
            })
        ),
        node("23", true, "none", "", &[], Some(23), none.clone()),
        node(
            "25",
            false,
            "StaticText",
            "foot",
            &["-9"],
            Some(25),
            none.clone()
        ),
        node(
            "8",
            false,
            "StaticText",
            "Alpha",
            &["-2"],
            Some(8),
            none.clone()
        ),
        node(
            "10",
            false,
            "StaticText",
            "Hello ",
            &["-3"],
            Some(10),
            none.clone()
        ),
        node(
            "12",
            false,
            "StaticText",
            "world",
            &["-4"],
            Some(12),
            none.clone()
        ),
        node(
            "13",
            false,
            "StaticText",
            " ",
            &["-5"],
            Some(13),
            none.clone()
        ),
        node(
            "14",
            false,
            "link",
            "to B",
            &["15"],
            Some(14),
            json!({
                "properties": [{ "name": "focusable", "value": { "type": "booleanOrUndefined", "value": true } }]
            })
        ),
        node("3", true, "none", "", &[], Some(3), none.clone()),
        node("19", false, "generic", "", &["20"], Some(19), none.clone()),
        node(
            "-9",
            false,
            "InlineTextBox",
            "foot",
            &[],
            None,
            none.clone()
        ),
        node(
            "-2",
            false,
            "InlineTextBox",
            "Alpha",
            &[],
            None,
            none.clone()
        ),
        node(
            "-3",
            false,
            "InlineTextBox",
            "Hello ",
            &[],
            None,
            none.clone()
        ),
        node(
            "-4",
            false,
            "InlineTextBox",
            "world",
            &[],
            None,
            none.clone()
        ),
        node("-5", false, "InlineTextBox", " ", &[], None, none.clone()),
        node(
            "15",
            false,
            "StaticText",
            "to B",
            &["-6"],
            Some(15),
            none.clone()
        ),
        node(
            "20",
            false,
            "StaticText",
            "x",
            &["-7"],
            Some(20),
            none.clone()
        ),
        node(
            "-6",
            false,
            "InlineTextBox",
            "to B",
            &[],
            None,
            none.clone()
        ),
        node("-7", false, "InlineTextBox", "x", &[], None, none),
    ]);
    serde_json::from_value(nodes).unwrap()
}

/// The page scrolled so the footer is below the 1280x800 viewport.
fn view_without_footer() -> View {
    let boxes: [(i64, [f64; 4]); 9] = [
        (6, [8.0, 8.0, 1264.0, 200.0]),
        (7, [8.0, 8.0, 1264.0, 37.0]),
        (8, [8.0, 8.0, 80.0, 37.0]),
        (10, [8.0, 60.0, 40.0, 18.0]),
        (14, [100.0, 60.0, 40.0, 18.0]),
        (18, [8.0, 100.0, 150.0, 21.0]),
        (22, [8.0, 130.0, 13.0, 13.0]),
        (24, [8.0, 2000.0, 1264.0, 18.0]),
        (25, [8.0, 2000.0, 30.0, 18.0]),
    ];
    let viewport = Rect {
        x: 0.0,
        y: 0.0,
        width: 1280.0,
        height: 800.0,
    };
    View::of(
        &DocumentSnapshot {
            nodes: NodeTreeSnapshot {
                backend_node_id: boxes.iter().map(|(id, _)| BackendNodeId(*id)).collect(),
            },
            layout: LayoutTreeSnapshot {
                node_index: (0..boxes.len()).collect(),
                bounds: boxes.iter().map(|(_, bounds)| *bounds).collect(),
            },
            scroll_offset_x: 0.0,
            scroll_offset_y: 0.0,
        },
        viewport,
    )
}

fn read(filter: Filter) -> Read {
    Read {
        filter,
        depth: 15,
        start: None,
    }
}

fn document(name: &str, tree: Vec<AxNode>) -> Document {
    Document {
        id: DocumentId {
            frame: name.into(),
            loader: "loader".to_owned(),
        },
        tree,
        view: None,
        site: None,
        frames: HashMap::new(),
    }
}

/// A document with `elements` as its only ones, each a role and a name, with
/// node ids from 1. Every document's repeat, as those of frames in processes
/// of their own do.
fn flat(name: &str, elements: &[(&str, &str)]) -> Document {
    let ids: Vec<String> = (1..=elements.len()).map(|id| id.to_string()).collect();
    let mut nodes = vec![json!({
        "nodeId": "root",
        "ignored": false,
        "role": { "type": "role", "value": "RootWebArea" },
        "childIds": ids,
        "backendDOMNodeId": 1000,
    })];
    nodes.extend(elements.iter().zip(1..).map(|((role, name), id)| {
        json!({
            "nodeId": id.to_string(),
            "ignored": false,
            "role": { "type": "role", "value": role },
            "name": { "type": "computedString", "value": name },
            "backendDOMNodeId": id,
        })
    }));
    document(name, serde_json::from_value(Value::Array(nodes)).unwrap())
}

fn holding(mut document: Document, frames: &[(i64, Inside)]) -> Document {
    let frames = frames
        .iter()
        .map(|(owner, inside)| (BackendNodeId(*owner), inside.clone()));
    document.frames = frames.collect();
    document
}

fn from(mut document: Document, origin: &str) -> Document {
    document.site = Some(Site::from_origin(origin));
    document
}

fn rendered(text: &str, cut_at_depth: bool) -> Option<Rendered> {
    Some(Rendered {
        text: text.to_owned(),
        cut_at_depth,
        frames_left_out: 0,
        unread: Unread::default(),
    })
}

// Covers: the whole page reads as its elements, wrappers left out, each
// text run on one line once, and a later read gives the elements the refs
// the first did.
// Owner: browser page reads
#[test]
fn a_page_reads_as_its_elements_with_lasting_refs() {
    let page = [document("page", page())];
    let mut refs = Refs::default();
    assert_eq!(
        render(&page, 0, &read(Filter::All), &mut refs),
        rendered(
            "\
main [ref_1]
  heading \"Alpha\" level=1 [ref_2]
  paragraph [ref_3]
    text \"Hello world\"
    link \"to B\" [ref_4]
  textbox \"Search docs\" value=\"x\" [ref_5]
  checkbox \"Remember\" checked [ref_6]
contentinfo [ref_7]
  text \"foot\"
",
            false
        )
    );
    assert_eq!(
        render(&page, 0, &read(Filter::Interactive), &mut refs),
        rendered(
            "\
link \"to B\" [ref_4]
textbox \"Search docs\" value=\"x\" [ref_5]
checkbox \"Remember\" checked [ref_6]
",
            false
        )
    );
}

// Covers: the default read shows only what is in the viewport, and "all"
// shows the rest.
// Owner: browser page reads
#[test]
fn the_default_read_is_the_viewport() {
    let mut page = [document("page", page())];
    let text = |page: &[Document], filter| {
        render(page, 0, &read(filter), &mut Refs::default())
            .unwrap()
            .text
    };
    assert!(text(&page, Filter::All).contains("text \"foot\""));
    page[0].view = Some(view_without_footer());
    assert!(!text(&page, Filter::Visible).contains("foot"));
}

// Covers: depth bounds a read and says so, and a ref reads that element's
// subtree.
// Owner: browser page reads
#[test]
fn depth_and_ref_narrow_a_read() {
    let page = [document("page", page())];
    let mut refs = Refs::default();
    let shallow = Read {
        depth: 1,
        ..read(Filter::All)
    };
    assert_eq!(
        render(&page, 0, &shallow, &mut refs),
        rendered("main [ref_1]\ncontentinfo [ref_2]\n", true)
    );
    let start = |node| Read {
        start: Some(BackendNodeId(node)),
        ..read(Filter::All)
    };
    assert_eq!(
        render(&page, 0, &start(9), &mut refs),
        rendered(
            "paragraph [ref_3]\n  text \"Hello world\"\n  link \"to B\" [ref_4]\n",
            false
        )
    );
    assert_eq!(render(&page, 0, &start(99), &mut refs), None);
}

// Covers: a frame's content is under its element, whatever role the page gave
// that, with the origin of another site's; a frame inside is one level deeper;
// one that is hidden, or shows no elements, keeps its bare line, and one that
// failed is counted. Node ids that repeat between documents get refs of their
// own, and a ref to a frame, or into one, reads from there.
// Owner: browser page reads
#[test]
fn frames_read_nested_under_their_elements() {
    let documents = [
        holding(
            flat(
                "page",
                &[
                    ("button", "Buy"),
                    ("region", "Pay"),
                    ("Iframe", "hidden"),
                    ("Iframe", "empty"),
                    ("Iframe", "stuck"),
                ],
            ),
            &[
                (2, Inside::Document(1)),
                (3, Inside::LeftOut),
                (4, Inside::Document(3)),
                (5, Inside::Unread("no answer".to_owned())),
            ],
        ),
        from(
            holding(
                flat("pay", &[("textbox", "Card"), ("Iframe", "")]),
                &[(2, Inside::Document(2))],
            ),
            "https://pay.example",
        ),
        flat("own", &[("button", "Help")]),
        from(flat("empty", &[]), "https://ads.example"),
    ];
    let mut refs = Refs::default();
    let whole = "\
button \"Buy\" [ref_1]
region \"Pay\" from \"https://pay.example\" [ref_2]
  textbox \"Card\" [ref_3]
  Iframe [ref_4]
    button \"Help\" [ref_5]
Iframe \"hidden\" [ref_6]
Iframe \"empty\" [ref_7]
Iframe \"stuck\" [ref_8]
";
    let mut stuck = Unread::default();
    stuck.add("ref_8".to_owned(), "no answer");
    let with_stuck = |text| {
        rendered(text, false).map(|rendered| Rendered {
            unread: stuck.clone(),
            ..rendered
        })
    };
    assert_eq!(
        render(&documents, 0, &read(Filter::All), &mut refs),
        with_stuck(whole)
    );
    let controls = "\
button \"Buy\" [ref_1]
region \"Pay\" from \"https://pay.example\" [ref_2]
  textbox \"Card\" [ref_3]
  Iframe [ref_4]
    button \"Help\" [ref_5]
Iframe \"stuck\" [ref_8]
";
    assert_eq!(
        render(&documents, 0, &read(Filter::Interactive), &mut refs),
        with_stuck(controls)
    );
    let from_owner = Read {
        start: Some(BackendNodeId(2)),
        ..read(Filter::All)
    };
    assert_eq!(
        [0, 1].map(|root| render(&documents, root, &from_owner, &mut refs)
            .unwrap()
            .text),
        [
            "\
region \"Pay\" from \"https://pay.example\" [ref_2]
  textbox \"Card\" [ref_3]
  Iframe [ref_4]
    button \"Help\" [ref_5]
",
            "Iframe [ref_4]\n  button \"Help\" [ref_5]\n",
        ]
    );
    // A depth that ends at the frame's line cuts what is in it.
    for start in [None, Some(BackendNodeId(2))] {
        let shallow = Read {
            start,
            depth: 1,
            ..read(Filter::All)
        };
        let Rendered {
            text, cut_at_depth, ..
        } = render(&documents, 0, &shallow, &mut refs).unwrap();
        let line = "region \"Pay\" from \"https://pay.example\" [ref_2]\n";
        assert!(text.contains(line) && !text.contains("Card") && cut_at_depth);
        assert!(!text.contains(NOTHING_SHOWS), "{text}");
    }
    for owner in [3, 4] {
        let from_empty = Read {
            start: Some(BackendNodeId(owner)),
            ..read(Filter::All)
        };
        let text = render(&documents, 0, &from_empty, &mut refs).unwrap().text;
        assert!(
            text.ends_with(&format!("\n  [{NOTHING_SHOWS}]\n")),
            "{text}"
        );
    }
}

// Covers: a frame with thousands of elements, itself or in a frame inside it,
// is cut at whole lines with a note, and the page's own content after it still
// shows; many frames together stop at their own limit, which the read counts;
// and a read that starts in a frame is not cut.
// Owner: browser page reads
#[test]
fn frames_cannot_crowd_out_the_page() {
    let many: Vec<(&str, &str)> = vec![("button", "Win a prize"); 2000];
    let page = |frames: usize| {
        let mut elements = vec![("Iframe", "ad"); frames];
        elements.push(("button", "Checkout"));
        flat("page", &elements)
    };
    let nested = holding(
        flat("wrapper", &[("Iframe", "inner"), ("button", "after")]),
        &[(1, Inside::Document(2))],
    );
    let read_all = |documents: &[Document]| {
        render(documents, 0, &read(Filter::All), &mut Refs::default()).unwrap()
    };

    for documents in [
        vec![
            holding(page(1), &[(1, Inside::Document(1))]),
            flat("ad", &many),
        ],
        vec![
            holding(page(1), &[(1, Inside::Document(1))]),
            nested,
            flat("ad", &many),
        ],
    ] {
        let text = read_all(&documents).text;
        let lines: Vec<&str> = text.lines().collect();
        assert!(text.len() < FRAME_BYTES + 300, "{} bytes", text.len());
        assert!(lines[lines.len() - 1].starts_with("button \"Checkout\""));
        assert!(
            lines[lines.len() - 2].starts_with("  [Cut here:"),
            "{}",
            lines[lines.len() - 2]
        );
        let whole = |line: &&str| line.ends_with(']');
        assert!(lines.iter().all(|line| whole(&line)));
    }

    let frames: Vec<(i64, Inside)> = (1..=10)
        .map(|at| (at, Inside::Document(at as usize)))
        .collect();
    let mut documents = vec![holding(page(10), &frames)];
    documents.extend((1..=10).map(|at| flat(&format!("ad {at}"), &many)));
    let crowded = read_all(&documents);
    assert!(crowded.text.len() < FRAMES_BYTES + 1500);
    assert!(crowded.text.contains("\nbutton \"Checkout\""));
    let cut = crowded.text.matches("[Cut here:").count();
    assert_eq!(
        cut + crowded.frames_left_out,
        10,
        "each frame is accounted for"
    );

    let inside = render(&documents, 1, &read(Filter::All), &mut Refs::default()).unwrap();
    assert_eq!(inside.text.lines().count(), many.len());
}

// Covers: find matches plain words against roles, names and values, best
// match first.
// Owner: browser find
#[test]
fn find_matches_plain_descriptions() {
    let page = [document("page", page())];
    let mut refs = Refs::default();
    assert_eq!(
        find(&page, "the search field", 20, &mut refs),
        ["textbox \"Search docs\" value=\"x\" [ref_1]"]
    );
    assert_eq!(
        find(&page, "remember checkbox", 20, &mut refs),
        ["checkbox \"Remember\" checked [ref_2]"]
    );
    assert_eq!(find(&page, "pricing", 20, &mut refs), Vec::<String>::new());
}

// Covers: find looks into frames and says whose they are, a better match in
// one comes first, and of equal ones the page's own do, so that a frame full
// of buttons cannot take all the places; a frame the page's tree does not
// show is not searched.
// Owner: browser find
#[test]
fn find_puts_the_page_before_its_frames() {
    let documents = [
        holding(
            flat("page", &[("Iframe", "ad"), ("button", "Sign in")]),
            &[(1, Inside::Document(1)), (77, Inside::Document(2))],
        ),
        from(
            flat(
                "ad",
                &[("button", "Sign in"), ("button", "Sign in to win now")],
            ),
            "https://ads.example",
        ),
        flat("not in the tree", &[("button", "Sign in")]),
    ];
    let mut refs = Refs::default();
    assert_eq!(
        find(&documents, "sign in", 2, &mut refs),
        [
            "button \"Sign in\" [ref_1]",
            "button \"Sign in\" in frame from \"https://ads.example\" [ref_2]",
        ]
    );
    assert_eq!(
        find(&documents, "win now", 20, &mut refs),
        ["button \"Sign in to win now\" in frame from \"https://ads.example\" [ref_3]"]
    );
}
