use pretty_assertions::assert_eq;

use super::Reply;
use crate::{server_codec::Encoded, ErrorCode, RequestId, RpcError};

// Covers: an answer goes out as the text its result was encoded to, fields
// in their declared order, under an id of either kind, and an error as one.
// A result that passed through a map of values would be sorted here.
// Owner: protocol server answers.
#[test]
fn an_answer_carries_its_result_as_it_was_encoded() {
    #[derive(serde::Serialize)]
    struct Declared {
        last: u8,
        first: &'static str,
    }
    let result = || {
        Ok(Encoded(
            serde_json::to_string(&Declared {
                last: 1,
                first: "line\nbreak",
            })
            .unwrap(),
        ))
    };
    let line = |id, outcome| {
        let line = Reply {
            id: Some(id),
            outcome,
        }
        .into_line();
        String::from_utf8(line).unwrap()
    };
    assert_eq!(
        line(RequestId::Number(7), result()),
        r#"{"jsonrpc":"2.0","id":7,"result":{"last":1,"first":"line\nbreak"}}"#
    );
    assert_eq!(
        line(RequestId::String("a\"b".into()), result()),
        r#"{"jsonrpc":"2.0","id":"a\"b","result":{"last":1,"first":"line\nbreak"}}"#
    );
    let error = RpcError::new(ErrorCode::InvalidParams, "no");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line(RequestId::Number(7), Err(error))).unwrap(),
        serde_json::json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32602, "message": "no"}})
    );
}
