use serde_json::json;

use super::*;

/// An inline component in a list takes its 0-based index, as the
/// reference compiler and the A2UI documentation number it. The suite
/// leaves the base open: its one case collides either way.
#[test]
fn inline_list_items_count_from_zero() {
    let express = Express::new(vec![Catalog::basic().clone()]).expect("the basic catalog loads");
    let messages = express
        .compile(r#"root = Column([Text("a"), Text("b")])"#, "main")
        .expect("the block compiles");
    assert_eq!(
        messages[0]["createSurface"]["components"][0]["children"],
        json!(["root_children_0", "root_children_1"])
    );
}

#[test]
fn a_later_update_can_introduce_an_extra_catalog() {
    let basic = Catalog::basic();
    let rho = Catalog::rho();
    let express = Express::with_default(basic.clone(), vec![rho.clone()]).unwrap();
    let messages = express
        .compile(
            r#"surface("board", update=true)
root = Collapsible("Details", body, actions=[count], open=true, waits=true)
body = Text("Ready")
count = Text("1")"#,
            "board",
        )
        .unwrap();
    assert_eq!(
        messages[0]["updateComponents"]["components"],
        json!([
            {"component":"Collapsible", "id":"root", "@catalogId":rho.id(), "title":"Details",
             "content":"body", "actions":["count"], "open":true, "waits":true},
            {"component":"Text", "id":"body", "text":"Ready"},
            {"component":"Text", "id":"count", "text":"1"}
        ])
    );
    let source = express.decompile(&messages).unwrap();
    assert_eq!(express.compile(&source, "board").unwrap(), messages);
}

#[test]
fn a_combined_vocabulary_rejects_ambiguous_names_at_construction() {
    let mut other = Catalog::rho().to_json();
    other["catalogId"] = json!("urn:other");
    let other = Catalog::from_json(other).unwrap();
    let error = Express::with_default(Catalog::rho().clone(), vec![other]).unwrap_err();
    assert_eq!(error.kind(), crate::express::ErrorKind::Catalog);
}

#[test]
fn extension_properties_distinguish_values_from_component_ids_and_validate_calls() {
    let express =
        Express::with_default(Catalog::basic().clone(), vec![Catalog::rho().clone()]).unwrap();
    for title in [
        r#"Button(Text("Go"), action=Event("go"))"#,
        "label",
        "formatString()",
    ] {
        let block = format!(
            r#"root = Collapsible({title}, label)
label = Text("Ready")"#
        );
        let error = express.compile(&block, "board").unwrap_err();
        assert_eq!(
            error.kind(),
            crate::express::ErrorKind::Validation,
            "{block}"
        );
    }
}
