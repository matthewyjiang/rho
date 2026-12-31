use pretty_assertions::assert_eq;
use std::io;

use super::prepare_math;

// Covers: a failed search stops at a code span, not at the end of the
// message. A cancelled download can stop even when no closer is present.
// Owner: transcript Markdown preparation.
#[test]
fn unmatched_openers_do_not_hide_later_math_or_prevent_cancellation() {
    let text = format!(r"{} `\)` \(x\)", r"\( ".repeat(4096));
    let prepared = prepare_math(&text, || Ok(())).unwrap();
    assert_eq!(
        prepared
            .math
            .iter()
            .map(|m| m.tex.as_str())
            .collect::<Vec<_>>(),
        ["x"]
    );
    let mut checkpoints = 0;
    let cancelled = prepare_math(&text, || {
        checkpoints += 1;
        if checkpoints > 3 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Ok(())
    });
    assert_eq!(cancelled.err().unwrap().kind(), io::ErrorKind::BrokenPipe);
}
