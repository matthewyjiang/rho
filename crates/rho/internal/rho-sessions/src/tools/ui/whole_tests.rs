use pretty_assertions::assert_eq;
use rho_a2ui::{Catalog, PROTOCOL_VERSION};
use serde_json::{json, Value};

use super::whole_surface;

fn text(id: &str, text: &str) -> Value {
    json!({ "id": id, "component": "Text", "text": text })
}

fn column(id: &str, children: &[&str]) -> Value {
    json!({ "id": id, "component": "Column", "children": children })
}

#[test]
fn a_whole_surface_keeps_a_sections_body_and_actions() {
    let created = json!({"version": PROTOCOL_VERSION, "createSurface": {
        "surfaceId": "board", "catalogId": Catalog::basic().id(),
        "components": [
            {"id":"root", "component":"Collapsible", "@catalogId":Catalog::rho().id(),
             "title":"Deploy?", "content":"details", "actions":["approve"]},
            text("details", "All checks passed."),
            {"id":"approve", "component":"Button", "child":"label", "action":{"event":{"name":"deploy"}}},
            text("label", "Deploy")
        ]
    }});
    assert_eq!(whole_surface("board", [&created]), Some(vec![created]));
}

// Covers: no message removes a component, so without this a long-lived
// surface would carry every part it ever had to each client that needs it
// whole. A part that an update writes again must be back, as last written.
// Owner: ui tool, whole surfaces
#[test]
fn a_whole_surface_holds_only_what_its_root_reaches() {
    let write = |kind: &str, components: &[Value]| {
        let mut message = json!({ "version": PROTOCOL_VERSION });
        message[kind] = json!({ "surfaceId": "s", "components": components });
        message
    };
    let mut created = write(
        "createSurface",
        &[
            column("root", &["item", "last"]),
            column("item", &["inside"]),
            text("inside", "old"),
            text("last", "last"),
        ],
    );
    created["createSurface"]["catalogId"] = json!(Catalog::basic().id());
    let dropped = write("updateComponents", &[column("root", &["last"])]);
    let back = write(
        "updateComponents",
        &[
            column("root", &["last", "item"]),
            column("item", &["inside"]),
            text("inside", "new"),
        ],
    );
    let cases = [
        (
            "dropped",
            vec![&created, &dropped],
            vec![column("root", &["last"]), text("last", "last")],
        ),
        (
            "written again",
            vec![&created, &dropped, &back],
            vec![
                column("root", &["last", "item"]),
                column("item", &["inside"]),
                text("inside", "new"),
                text("last", "last"),
            ],
        ),
    ];
    for (name, messages, components) in cases {
        let mut expected = created.clone();
        expected["createSurface"]["components"] = json!(components);
        let whole = whole_surface("s", messages).unwrap();
        assert_eq!(whole.len(), 1, "{name}");
        assert_eq!(
            whole[0]["createSurface"], expected["createSurface"],
            "{name}"
        );
    }
}
