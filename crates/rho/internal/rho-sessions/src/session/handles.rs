/// What `list` and a history search name every machine with.
pub const EVERY_MACHINE: &str = "*";

/// Session `session` of the machine called `machine`, as the `sessions`
/// tool and the stamp of a message it sent name it: `<machine>:<id>`.
/// [`split_qualified`] reads it back.
pub fn qualified(machine: &str, session: &str) -> String {
    format!("{machine}:{session}")
}

/// A [`qualified`] id's machine and id, split at its last `:`; `None` for
/// a bare id. Session ids hold no `:`, so a machine name may.
pub fn split_qualified(session: &str) -> Option<(&str, &str)> {
    session
        .rsplit_once(':')
        .filter(|(machine, id)| !machine.is_empty() && !id.is_empty())
}

#[cfg(test)]
#[path = "handles_tests.rs"]
mod tests;
