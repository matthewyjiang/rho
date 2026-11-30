use pretty_assertions::assert_eq;

use super::{QueryReply, QueryWatch};

// Covers: the reader thread owes one reply per query the child wrote, also
// when the query arrives split across reads, and nothing for other output.
// Owner: PTY query answering.
#[test]
fn owes_a_reply_per_query_across_chunks() {
    let mut watch = QueryWatch::new(vec![QueryReply {
        query: b"\x1b[>0q".to_vec(),
        reply: b"R".to_vec(),
    }]);
    let owed: Vec<Vec<u8>> = [
        &b"plain \x1b[c"[..],
        b"\x1b[>0qmid\x1b[>0q",
        b"\x1b[",
        b">0q",
        b"\x1b[>1q",
    ]
    .iter()
    .map(|chunk| watch.replies_for(chunk))
    .collect();
    assert_eq!(
        owed,
        [vec![], b"RR".to_vec(), vec![], b"R".to_vec(), vec![]]
    );
}
