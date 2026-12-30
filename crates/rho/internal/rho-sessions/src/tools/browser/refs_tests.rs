use super::*;
use pretty_assertions::assert_eq;

fn document(frame: &str, loader: &str) -> DocumentId {
    DocumentId {
        frame: frame.into(),
        loader: loader.to_owned(),
    }
}

// Covers: a ref names the same element across reads of one page; a node of a
// frame, or of the document a frame navigated to, gets a ref of its own even
// where its id repeats another's, and the refs beside it keep their elements;
// a new page starts over.
// Owner: browser element refs
#[test]
fn a_ref_names_one_node_of_one_document() {
    let mut refs = Refs::default();
    let page = document("page", "first");
    let frame = document("frame", "first");
    let navigated = document("frame", "second");
    let node = BackendNodeId(14);
    refs.follow(&page);
    assert_eq!(
        [&page, &frame, &navigated, &page, &frame].map(|document| refs.name(document, node)),
        ["ref_1", "ref_2", "ref_3", "ref_1", "ref_2"]
    );
    refs.follow(&page);
    let element = |document: &DocumentId| Element {
        document: document.clone(),
        node,
    };
    assert_eq!(
        ["ref_1", "ref_2", "ref_3"].map(|name| refs.element(name).cloned()),
        [
            Ok(element(&page)),
            Ok(element(&frame)),
            Ok(element(&navigated))
        ]
    );

    let next = document("page", "second");
    refs.follow(&next);
    assert_eq!(
        refs.element("ref_1"),
        Err(StaleRef("ref_1".to_owned())),
        "a new page's node 14 is another element"
    );
    assert_eq!(refs.name(&next, node), "ref_1", "numbering starts over");
}

// Covers: a ref that names no element fails as stale rather than reaching
// some other one.
// Owner: browser element refs
#[test]
fn unknown_refs_are_stale() {
    let mut refs = Refs::default();
    refs.name(&document("page", "first"), BackendNodeId(5));
    for name in ["ref_0", "ref_2", "ref_x", "5", ""] {
        assert_eq!(
            refs.element(name),
            Err(StaleRef(name.to_owned())),
            "{name:?}"
        );
    }
}
