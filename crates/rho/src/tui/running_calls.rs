//! What the running tool calls do, as the activity line says it.

use rho_protocol::ToolKind;

/// A kind of step the line names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StepKind {
    Edit,
    Search,
    Think,
    Read,
    Execute,
    Fetch,
    Other,
}

impl From<ToolKind> for StepKind {
    fn from(kind: ToolKind) -> Self {
        match kind {
            ToolKind::Edit | ToolKind::Delete | ToolKind::Move => Self::Edit,
            ToolKind::Search => Self::Search,
            ToolKind::Think => Self::Think,
            ToolKind::Read => Self::Read,
            ToolKind::Execute => Self::Execute,
            ToolKind::Fetch => Self::Fetch,
            // `SwitchMode`, `Other`, `Unknown`, or a kind a newer daemon sends.
            _ => Self::Other,
        }
    }
}

/// So many calls run, all of one kind if it is named.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RunningCalls {
    kind: Option<StepKind>,
    count: usize,
}

impl FromIterator<StepKind> for RunningCalls {
    fn from_iter<I: IntoIterator<Item = StepKind>>(kinds: I) -> Self {
        let mut kinds = kinds.into_iter();
        let Some(first) = kinds.next() else {
            return Self::default();
        };
        kinds.fold(
            Self {
                kind: Some(first),
                count: 1,
            },
            |calls, kind| Self {
                kind: calls.kind.filter(|named| *named == kind),
                count: calls.count + 1,
            },
        )
    }
}

impl RunningCalls {
    /// Rho UI's words for the same steps, in lowercase: keep them as
    /// `Doing::text` in its `crates/rho-ui/src/live.rs` has them.
    pub(super) fn label(self) -> String {
        let Self { kind, count } = self;
        let (one, verb, many) = match kind {
            None if count > 1 => return format!("running {count} tools"),
            Some(StepKind::Edit) => return "editing files".into(),
            Some(StepKind::Search) => return "searching code".into(),
            Some(StepKind::Think) => return "thinking".into(),
            Some(StepKind::Read) => ("reading a file", "reading", "files"),
            Some(StepKind::Execute) => ("running a command", "running", "commands"),
            Some(StepKind::Fetch) => ("fetching a page", "fetching", "pages"),
            None | Some(StepKind::Other) => ("using a tool", "using", "tools"),
        };
        if count > 1 {
            format!("{verb} {count} {many}")
        } else {
            one.into()
        }
    }
}

#[cfg(test)]
#[path = "running_calls_tests.rs"]
mod tests;
