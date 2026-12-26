use serde::Serialize;
use serde_json::json;

use super::json_size;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Variant {
    Unit,
    Newtype(&'static str),
    Tuple(u8, bool),
    Struct { field: Option<f64> },
}

// Covers: a size below the body's makes its buffer grow, which copies the
// conversation; a size far above it holds memory the request does not need.
// Owner: request body encoding
#[test]
fn json_size_bounds_the_encoded_body_closely() {
    let every_ascii = (0..=0x7f_u8).map(char::from).collect::<String>();
    let value = (
        json!({
            "text": every_ascii.repeat(100),
            "other": "é漢🦀\u{2028}".repeat(100),
            "nested": [{}, [], null, true, i64::MIN, u64::MAX, f64::MIN_POSITIVE],
        }),
        [
            Variant::Unit,
            Variant::Newtype("\n\""),
            Variant::Tuple(255, false),
            Variant::Struct {
                field: Some(-1e300),
            },
        ],
        std::collections::BTreeMap::from([(u64::MAX, ' ')]),
    );
    let written = serde_json::to_vec(&value).unwrap().len();
    let size = json_size(&value).unwrap();
    assert!(
        (written..written + written / 50).contains(&size),
        "{size} for {written} bytes"
    );
}
