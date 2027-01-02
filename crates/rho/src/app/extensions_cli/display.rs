use rho_protocol::ExtensionReview;
use rho_sessions::extensions::{
    permission_list, replace_hint, tool_list, Entry, Status, GUARD_ACTION, GUARD_SCOPE,
};
use std::{
    io::{self, Write},
    path::Path,
};

const PROGRAM_WARNING: &str =
    "Declared programs run with your permissions, without asking first. They are not sandboxed.";

fn plain(value: &str) -> String {
    let mut text = String::new();
    for ch in value.chars() {
        if ch.is_control() {
            text.extend(ch.escape_debug());
        } else {
            text.push(ch);
        }
    }
    text
}

pub(super) fn path_text(path: &Path) -> String {
    plain(&rho_other_agents::paths::without_verbatim_prefix(path.to_owned()).to_string_lossy())
}

pub(super) fn overview(out: &mut impl Write, entry: &Entry) -> io::Result<()> {
    let status = match entry.status {
        Status::Invalid(_) | Status::Interrupted(_) | Status::MissingGuard => "invalid",
        Status::Enabled => "enabled",
        Status::Disabled => "disabled",
        Status::NeedsApproval => "needs approval again",
        Status::Changed | Status::CodeChanged | Status::PermissionsChanged { .. } => {
            "changed since you enabled it"
        }
    };
    // A declaration can contain terminal controls or fake prompt lines.
    let (title, name) = (entry.title(), entry.name());
    write!(out, "{} ({status})", title.escape_debug())?;
    if entry.location().is_none() {
        write!(out, " · comes with Rho")?;
    }
    let declared = entry.definition.as_ref().map(|script| &script.name);
    if declared.is_some_and(|declared| declared.to_lowercase() != name.to_lowercase()) {
        write!(out, " · {} in commands", name.escape_debug())?;
    }
    writeln!(out)?;
    match entry.location() {
        Some(path) => writeln!(out, "  Location: {}", path_text(path))?,
        None => writeln!(out, "  {}", replace_hint(&entry.id))?,
    }
    if let Some(install) = &entry.install {
        provenance(out, install)?;
    }
    if let Some(script) = &entry.definition {
        writeln!(out, "  Version: {}", script.version.escape_debug())?;
        writeln!(out, "  Format version: {}", script.api.escape_debug())?;
        if !script.description.is_empty() {
            writeln!(out, "  Description: {}", script.description.escape_debug())?;
        }
        if !script.git_hosts.is_empty() {
            writeln!(out, "  Connects to: {}", permission_list(&script.git_hosts))?;
        }
        writeln!(out, "  Can run: {}", permission_list(&script.runs))?;
        if !script.env.is_empty() {
            writeln!(
                out,
                "  Passes to programs: {}",
                permission_list(&script.env)
            )?;
        }
        writeln!(out, "  Can write to: {}", permission_list(&script.writes))?;
        if !script.tools.is_empty() {
            writeln!(out, "  Adds tools: {}", tool_list(&script.tools()))?;
        }
        if script.guard {
            writeln!(out, "  Checks commands: {GUARD_ACTION}")?;
        }
        if !script.runs.is_empty() {
            writeln!(out, "\n  {PROGRAM_WARNING}")?;
        }
        if script.guard {
            writeln!(out, "\n  {GUARD_SCOPE}")?;
        }
    }
    if let Some(settings) = &entry.settings {
        writeln!(out, "  Settings: {}", path_text(&settings.path))?;
        if let Some(error) = &settings.error {
            writeln!(out, "  Error: {}", error.escape_debug())?;
        }
        let invalid: Vec<_> = settings
            .fields
            .iter()
            .filter(|f| f.error.is_some())
            .map(|f| f.name.escape_debug().to_string())
            .collect();
        if !invalid.is_empty() {
            writeln!(out, "  Invalid settings: {}", invalid.join(", "))?;
        }
        if !settings.unused.is_empty() {
            writeln!(
                out,
                "  Unused settings: {}",
                permission_list(&settings.unused)
            )?;
        }
    }
    if !entry.pending.is_empty() {
        writeln!(
            out,
            "  Not yet supported: {}",
            permission_list(&entry.pending)
        )?;
    }
    if entry.status == Status::MissingGuard {
        writeln!(out, "  Error: guard file is missing")?;
    }
    if let Status::Invalid(error) | Status::Interrupted(error) = &entry.status {
        writeln!(out, "  Error: {}", error.escape_debug())?;
    }
    Ok(())
}

fn provenance(out: &mut impl Write, install: &rho_protocol::ExtensionInstall) -> io::Result<()> {
    if install.script_changed {
        writeln!(out, "  Local copy differs from the recorded source")?;
    }
    writeln!(out, "  Source: {}", plain(&install.source))?;
    if let Some(path) = &install.path {
        writeln!(out, "  Path: {}", path.escape_debug())?;
    }
    if let Some(commit) = &install.commit {
        writeln!(out, "  Commit: {}", commit.escape_debug())?;
    }
    Ok(())
}

/// Whether a review names a permission the extension has none of, now or
/// before.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WhenEmpty {
    Show,
    Hide,
}

pub(super) fn review(
    out: &mut impl Write,
    preview: &ExtensionReview,
    name: &str,
) -> io::Result<()> {
    let current = &preview.definition;
    let old = preview.update.as_ref().map(|update| &update.previous);
    write!(out, "{name} ")?;
    if let Some(old) = old.filter(|old| old.version != current.version) {
        write!(out, "{} → ", old.version.escape_debug())?;
    }
    writeln!(out, "{}", current.version.escape_debug())?;
    if old.is_some_and(|old| {
        old.guard == current.guard
            && old.git_hosts == current.git_hosts
            && old.env == current.env
            && old.runs == current.runs
            && old.writes == current.writes
            && old.tools == current.tools
    }) {
        writeln!(out, "  Permissions unchanged")?;
    }
    let permissions = [
        (
            "Connects to",
            WhenEmpty::Hide,
            &current.git_hosts,
            old.map(|d| &d.git_hosts),
        ),
        (
            "Can run",
            WhenEmpty::Show,
            &current.runs,
            old.map(|d| &d.runs),
        ),
        (
            "Passes to programs",
            WhenEmpty::Hide,
            &current.env,
            old.map(|d| &d.env),
        ),
        (
            "Can write to",
            WhenEmpty::Show,
            &current.writes,
            old.map(|d| &d.writes),
        ),
    ];
    for (label, when_empty, values, previous) in permissions {
        if when_empty == WhenEmpty::Hide
            && values.is_empty()
            && previous.is_none_or(|old| old.is_empty())
        {
            continue;
        }
        write!(out, "  {label}: {}", permission_list(values))?;
        if let Some(before) = previous.filter(|p| *p != values) {
            write!(out, " (was: {})", permission_list(before))?;
        }
        writeln!(out)?;
    }
    let old_tools = old.map(|old| &old.tools);
    if !current.tools.is_empty() || old_tools.is_some_and(|old| !old.is_empty()) {
        write!(out, "  Adds tools: {}", tool_list(&current.tools))?;
        if let Some(before) = old_tools.filter(|old| **old != current.tools) {
            write!(out, " (was: {})", tool_list(before))?;
        }
        writeln!(out)?;
    }
    if current.guard {
        let before = if old.is_some_and(|d| !d.guard) {
            " (was: no)"
        } else {
            ""
        };
        writeln!(out, "  Checks commands: {GUARD_ACTION}{before}")?;
    } else if old.is_some_and(|d| d.guard) {
        writeln!(out, "  Checks commands: no (was: {GUARD_ACTION})")?;
    }
    if let Some(update) = &preview.update {
        if !current.runs.is_empty() {
            writeln!(out, "\n  {PROGRAM_WARNING}")?;
        }
        if current.guard {
            writeln!(out, "\n  {GUARD_SCOPE}")?;
        }
        writeln!(
            out,
            "  {}",
            if update.script_changed {
                "Script changed"
            } else {
                "Only other files changed"
            }
        )?;
        if let Some(commit) = &update.previous_commit {
            writeln!(out, "  Previous commit: {}", commit.escape_debug())?;
        }
        if let Some(url) = &update.compare_url {
            writeln!(out, "  Compare: {url}")?;
        }
    }
    if !current.description.is_empty() {
        writeln!(out, "  Description: {}", current.description.escape_debug())?;
    }
    provenance(out, &preview.install)?;
    writeln!(out, "  Location: {}", path_text(&preview.destination))
}
