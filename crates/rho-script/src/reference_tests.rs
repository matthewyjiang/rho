use std::path::Path;

const WRITE: &str = "write them again as `rho-script/src/reference.rs` says";

// Covers: the reference or the docs page doesn't say what a file can say now
// Owner: reference of extension files
#[test]
fn the_reference_and_its_page_are_up_to_date() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (path, now) in [
        ("reference/extensions.json", super::json()),
        (
            "../../docs/integrations/extension-reference.md",
            super::page(),
        ),
    ] {
        let committed = std::fs::read_to_string(root.join(path)).unwrap();
        assert!(
            committed.replace("\r\n", "\n") == now,
            "{path} is stale; {WRITE}"
        );
    }
}

// Covers: an example on the page that Rho refuses
// Owner: reference of extension files
#[test]
fn rho_reads_every_example_on_the_page() {
    let page = super::page();
    let examples: Vec<_> = page.split("```python\n").skip(1).collect();
    assert!(!examples.is_empty());
    for example in examples {
        let (source, _) = example.split_once("```").unwrap();
        crate::read("example.star", source.to_owned()).unwrap();
        let ast = crate::parse("example.star", source.to_owned()).unwrap();
        crate::Script::load_with(
            ast,
            &crate::globals(|builder| {
                crate::provider(builder);
                crate::command(builder);
            }),
        )
        .unwrap();
    }
}
