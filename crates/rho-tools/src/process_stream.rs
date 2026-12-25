//! Capture primitives shared by the shell tools that stream child output.

/// Identifies which child pipe a captured chunk came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamKind {
    Stdout,
    Stderr,
}

impl StreamKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

/// Last bytes of one child stream that fell past the retained output budget.
///
/// The capture keeps the start of the output. Readers also need its end,
/// where errors usually are, so this keeps the last `limit` dropped bytes.
/// [`Self::lost`] counts those gone between the retained start and this tail.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StreamTail {
    /// Up to twice `limit`, so that a push seldom moves the kept bytes.
    recent: Vec<u8>,
    limit: usize,
    pushed: usize,
}

impl StreamTail {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            recent: Vec::new(),
            limit,
            pushed: 0,
        }
    }

    pub(crate) fn push(&mut self, dropped: &[u8]) {
        self.pushed += dropped.len();
        self.recent.extend_from_slice(dropped);
        if self.recent.len() > self.limit.saturating_mul(2) {
            self.recent.drain(..self.recent.len() - self.limit);
        }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.recent[self.recent.len().saturating_sub(self.limit)..]
    }

    pub(crate) fn lost(&self) -> usize {
        self.pushed.saturating_sub(self.limit)
    }
}

/// Note appended to captured stderr when reading a child pipe fails, so a
/// truncated capture is never reported as the command's complete output.
pub(crate) fn capture_failure_notice(kind: StreamKind, error: &std::io::Error) -> String {
    format!("\n[rho: {} capture ended early: {error}]\n", kind.label())
}
