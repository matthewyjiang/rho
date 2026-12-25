use pretty_assertions::assert_eq;

use super::*;

// Covers: calls of one kind are named and counted, and calls of several kinds
// only counted, also once a later call is of the first one's kind again
// Owner: pure unit (activity label)
#[test]
fn running_calls_are_named_by_kind_and_counted() {
    use ToolKind::{Delete, Edit, Execute, Read, SwitchMode};

    let cases: [(&[ToolKind], &str); 7] = [
        (&[Read], "reading a file"),
        (&[Read, Read, Read], "reading 3 files"),
        (&[Execute, Execute], "running 2 commands"),
        (&[Edit, Delete], "editing files"),
        (&[SwitchMode], "using a tool"),
        (&[Read, Execute], "running 2 tools"),
        (&[Read, Execute, Read], "running 3 tools"),
    ];
    for (kinds, label) in cases {
        let calls: RunningCalls = kinds.iter().copied().map(StepKind::from).collect();
        assert_eq!(calls.label(), label, "{kinds:?}");
    }
}
