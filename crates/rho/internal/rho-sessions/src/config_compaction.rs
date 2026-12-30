/// Whether a session compacts on its own when the settings don't say.
pub(crate) const DEFAULT_AUTO_COMPACT: bool = true;

/// When automatic compaction starts, and what it compacts to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionLevels {
    /// Follows the size of the model's context window.
    Automatic,
    /// The same percents for every model.
    Own(CompactionPercents),
}

/// Percents of the context window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionPercents {
    pub threshold: u8,
    pub target: u8,
}

impl CompactionLevels {
    /// The levels of a config that sets both numbers, one or neither. An
    /// unset one beside the other is 85 or 50, or halfway to its end of the
    /// scale where that would not keep the target below the threshold, so
    /// either can be cleared first.
    pub(super) fn from_settings(threshold: Option<u8>, target: Option<u8>) -> Self {
        let (threshold, target) = match (threshold, target) {
            (None, None) => return Self::Automatic,
            (Some(threshold), Some(target)) => (threshold, target),
            (Some(threshold), None) if threshold > 50 => (threshold, 50),
            (Some(threshold), None) => (threshold, (threshold / 2).max(1)),
            (None, Some(target)) if target < 85 => (85, target),
            (None, Some(target)) => (target + (101 - target) / 2, target),
        };
        Self::Own(CompactionPercents { threshold, target })
    }

    /// The percents that hold for every model; `None` while automatic.
    pub(crate) fn own(self) -> Option<CompactionPercents> {
        match self {
            Self::Automatic => None,
            Self::Own(percents) => Some(percents),
        }
    }
}
