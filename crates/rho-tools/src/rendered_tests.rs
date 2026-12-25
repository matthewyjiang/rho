use super::{json_len, output_schema, Rendered};
use schemars::JsonSchema;
use serde::Serialize;

// Covers: output budgets count encoded bytes, including escaping and UTF-8.
// Owner: generic rendered output budgets.
#[test]
fn json_measurement_matches_wire_encoding() {
    for value in [
        serde_json::json!(null),
        serde_json::json!({"text": "é\n\"\\", "values": [1, true, null]}),
    ] {
        pretty_assertions::assert_eq!(
            json_len(&value).unwrap(),
            serde_json::to_vec(&value).unwrap().len()
        );
    }
    // Non-string map keys fail serialization; counting must not hide the error.
    let invalid = std::collections::BTreeMap::from([((1, 2), 3)]);
    assert!(json_len(&invalid).is_err());
}

// Covers: concurrent discovery must generate a type's output schema only once.
// Owner: shared output schema cache.
#[test]
fn concurrent_schema_requests_share_generation() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static GENERATED: AtomicUsize = AtomicUsize::new(0);
    struct Counted;
    impl JsonSchema for Counted {
        fn schema_name() -> std::borrow::Cow<'static, str> {
            "rendered_tests::Counted".into()
        }

        fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
            GENERATED.fetch_add(1, Ordering::SeqCst);
            String::json_schema(generator)
        }
    }
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                pretty_assertions::assert_eq!(
                    output_schema::<Counted>(),
                    serde_json::json!({"type": "string"})
                );
            });
        }
    });
    pretty_assertions::assert_eq!(GENERATED.load(Ordering::SeqCst), 1);
}

// Covers: the note about oversized script data must not cost the end of a text
// that fits, nor silently cut a longer one.
// Owner: generic rendered output budgets.
#[test]
fn oversized_data_note_keeps_the_end_of_fitting_text() {
    let limit = crate::DEFAULT_MAX_OUTPUT_BYTES;
    let summary = "\n3 matches";
    let fits = "é".repeat((limit - summary.len()) / "é".len()) + summary;
    let over = "é".repeat(limit);
    for (text, end) in [(fits, summary), (over, crate::tool::TRUNCATION_MARKER)] {
        let rendered = Rendered::new(text, "x".repeat(limit))
            .limit_data(limit)
            .unwrap();
        assert!(rendered.data().is_none());
        assert!(rendered.text().ends_with(end), "{end:?}");
        assert!(rendered.text().len() <= limit);
    }
}

// Covers: serialize-mode schemas must accept explicit nulls for Option fields.
// Owner: generic tool output schema generation.
#[test]
fn optional_fields_accept_absent_values() {
    #[derive(Serialize, JsonSchema)]
    struct Data {
        label: Option<String>,
        count: Option<u64>,
    }
    let validator = jsonschema::validator_for(&output_schema::<Data>()).unwrap();
    for data in [
        Data {
            label: None,
            count: None,
        },
        Data {
            label: Some("value".into()),
            count: Some(1),
        },
    ] {
        validator
            .validate(&serde_json::to_value(data).unwrap())
            .unwrap();
    }
}
