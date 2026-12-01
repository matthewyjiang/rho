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
        1280,
        800,
    )
}

fn read(filter: Filter) -> Read {
    Read {
        filter,
        depth: 15,
        start: None,
    }
}

fn rendered(text: &str, cut_at_depth: bool) -> Option<Rendered> {
    Some(Rendered {
        text: text.to_owned(),
        cut_at_depth,
    })
}

// Covers: the whole page reads as its elements, wrappers left out, each
// text run on one line once, and a later read gives the elements the refs
// the first did.
// Owner: browser page reads
#[test]
fn a_page_reads_as_its_elements_with_lasting_refs() {
    let tree = page();
    let mut refs = Refs::default();
    assert_eq!(
        render(&tree, None, &read(Filter::All), &mut refs),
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
        render(&tree, None, &read(Filter::Interactive), &mut refs),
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
    let tree = page();
    let view = view_without_footer();
    let text = |filter| {
        render(&tree, Some(&view), &read(filter), &mut Refs::default())
            .unwrap()
            .text
    };
    assert!(!text(Filter::Visible).contains("foot"));
    assert!(text(Filter::All).contains("text \"foot\""));
}

// Covers: depth bounds a read and says so, and a ref reads that element's
// subtree.
// Owner: browser page reads
#[test]
fn depth_and_ref_narrow_a_read() {
    let tree = page();
    let mut refs = Refs::default();
    let shallow = Read {
        depth: 1,
        ..read(Filter::All)
    };
    assert_eq!(
        render(&tree, None, &shallow, &mut refs),
        rendered("main [ref_1]\ncontentinfo [ref_2]\n", true)
    );
    let paragraph = Read {
        start: Some(BackendNodeId(9)),
        ..read(Filter::All)
    };
    assert_eq!(
        render(&tree, None, &paragraph, &mut refs),
        rendered(
            "paragraph [ref_3]\n  text \"Hello world\"\n  link \"to B\" [ref_4]\n",
            false
        )
    );
    let gone = Read {
        start: Some(BackendNodeId(99)),
        ..read(Filter::All)
    };
    assert_eq!(render(&tree, None, &gone, &mut refs), None);
}

// Covers: find matches plain words against roles, names and values, best
// match first.
// Owner: browser find
#[test]
fn find_matches_plain_descriptions() {
    let tree = page();
    let mut refs = Refs::default();
    assert_eq!(
        find(&tree, "the search field", 20, &mut refs),
        ["textbox \"Search docs\" value=\"x\" [ref_1]"]
    );
    assert_eq!(
        find(&tree, "remember checkbox", 20, &mut refs),
        ["checkbox \"Remember\" checked [ref_2]"]
    );
    assert_eq!(find(&tree, "pricing", 20, &mut refs), Vec::<String>::new());
}
