//! The ignored tests run against a real chrome-headless-shell. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::documents -- --ignored`.

use super::super::super::recipient::live_tests::Fixture;
use super::super::super::refs::Refs;
use super::super::super::snapshot::{render, Document, Filter, Read};
use super::super::tree_of;
use super::*;
use crate::browser::VIEWPORT;
use pretty_assertions::assert_eq;

/// Fills the page with nodes that are not the children of what is around them
/// in the document, or are shown where that is not, and with a long rest.
const FILL: &str = r##"(() => {
  document.body.innerHTML = `<h1 id="title">Kinds</h1>
<ul><li>One</li><li>Two <a href="#x">link</a></li></ul>
<table><tr><th>A</th><td><button>In a cell</button></td></tr></table>
<div style="display: contents"><p>no <b>box</b></p></div>
<div id="card"><b slot="title">Slotted</b><button>In a slot</button></div>
<div role="tablist" aria-owns="tab"></div><p>between</p><div id="tab" role="tab">Owned</div>
<div style="height: 0"><div style="height: 0"><p>outside its box</p></div></div>
<label>Name <input value="Ada"></label>
<div style="height: 3000px"></div>` + "<p>far <i>below</i></p>".repeat(2000);
  document.getElementById("card").attachShadow({ mode: "closed" }).innerHTML =
    `<h2><slot name="title"></slot></h2><div><slot></slot></div>`;
})()"##;

fn whole_page(frame: &FrameId) -> Wanted<'_> {
    Wanted {
        frame,
        shown: Rect {
            x: 0.0,
            y: 0.0,
            width: f64::from(VIEWPORT.width),
            height: f64::from(VIEWPORT.height),
        },
        start: None,
    }
}

// Covers: a read of only what shows says the same as one of the whole tree,
// with the same refs, also for elements whose place in the tree is not theirs
// in the document. Otherwise elements an agent could see go missing.
// Owner: browser page reads
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn the_part_in_view_reads_as_the_whole_tree_does() {
    let fixture = Fixture::new(/*isolated*/ false, "/field").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    open.evaluate(FILL).await.unwrap();
    let page = open.tab().page_frame().await.unwrap();
    let wanted = [whole_page(&page.document.frame)];
    let part = read(page.session(), &wanted).await.unwrap();
    let [part] = part.unwrap().try_into().ok().unwrap();
    let whole = tree_of(&page).await.unwrap().nodes;
    let trees = [whole, part.tree];
    assert!(trees[1].len() < 100, "{} nodes", trees[1].len());
    for filter in [Filter::Visible, Filter::Interactive] {
        let [whole, part] = trees.clone().map(|tree| {
            let document = Document {
                id: page.document.clone(),
                tree,
                view: Some(part.view.clone()),
                site: None,
                frames: HashMap::new(),
            };
            let read = Read {
                filter,
                depth: 15,
                start: None,
            };
            render(&[document], 0, &read, &mut Refs::default()).unwrap()
        });
        assert_eq!(part, whole);
    }
    drop(held);
    fixture.browsers.close().await;
}

// Covers: when the page replaces what showed after rho looked where it is, the
// part is not used. Otherwise the read lacks what took its place, without a
// word.
// Owner: browser page reads
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_page_that_changed_meanwhile_is_read_whole() {
    let fixture = Fixture::new(/*isolated*/ false, "/field").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let title = "document.getElementById('title')";
    let changes = [
        "0".to_owned(),
        format!("{title}.textContent = 'New'"),
        format!("{title}.outerHTML = '<h1>New</h1>'"),
        format!("{title}.style.display = 'none'"),
    ];
    let mut used = Vec::new();
    for change in changes {
        open.evaluate(FILL).await.unwrap();
        let page = open.tab().page_frame().await.unwrap();
        let capture = CaptureSnapshot::default();
        let snapshot = page.session().call(&capture).await.unwrap();
        let asks = choose(&snapshot, &[whole_page(&page.document.frame)]).unwrap();
        open.evaluate(&change).await.unwrap();
        let parts = parts(page.session(), asks).await.unwrap();
        used.push(parts.is_some());
    }
    assert_eq!(used, [true, false, false, false]);
    drop(held);
    fixture.browsers.close().await;
}

// Covers: text that the page replaced after it was answered, but before what is
// around it was, makes the part unusable. Otherwise the read has neither the old
// text nor the new.
// Owner: browser page reads
#[test]
fn an_answer_that_its_parent_no_longer_lists_is_not_dropped() {
    let node = |id: i64, ignored: bool, parent: Option<i64>, children: &[i64]| {
        let ids: Vec<_> = children.iter().map(i64::to_string).collect();
        let mut node = serde_json::json!({
            "nodeId": id.to_string(),
            "backendDOMNodeId": id,
            "ignored": ignored,
            "childIds": ids,
        });
        if let Some(parent) = parent {
            node["parentId"] = parent.to_string().into();
        }
        serde_json::from_value::<AxNode>(node).unwrap()
    };
    let root = node(1, false, None, &[2]);
    let around = node(2, false, Some(1), &[4]);
    let [replaced, blank] = [false, true].map(|ignored| node(3, ignored, Some(2), &[]));
    let tree = |last| linked(BackendNodeId(1), vec![last, around.clone(), root.clone()]);
    assert_eq!(
        [tree(replaced), tree(blank)],
        [None, Some(vec![root.clone(), around.clone()])]
    );
}
