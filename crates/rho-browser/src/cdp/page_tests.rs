use super::*;
use pretty_assertions::assert_eq;

// Covers: a page with frames nested deeper than serde_json reads JSON still
// has a list of its frames; otherwise one such page cannot be read at all.
// Owner: rho-browser page domain
#[test]
fn a_deep_tree_of_frames_is_read_from_the_outermost_in() {
    let frame = |at: usize| format!(r#""frame":{{"id":"{at}","loaderId":"l","url":"u"}}"#);
    let mut tree = format!("{{{}}}", frame(300));
    for at in (0..300).rev() {
        tree = format!(r#"{{{},"childFrames":[{tree}]}}"#, frame(at));
    }
    let FrameTree(frames) = serde_json::from_str(&tree).unwrap();
    let ids: Vec<_> = frames.iter().map(|frame| frame.id.to_string()).collect();
    let expected: Vec<_> = (0..=300).map(|at| at.to_string()).collect();
    assert_eq!(ids, expected);
}
