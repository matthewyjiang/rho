use std::io::{self, IsTerminal, Write};

use anyhow::{ensure, Context, Result};
use rho_protocol::{
    ExtensionAction, ExtensionOrigin, ExtensionsApplyParams, ExtensionsPrepareParams,
    ExtensionsPrepareResponse,
};
use rho_sessions::extensions::{
    apply_install, check, inventory, prepare, set_enabled, Entry, Status,
};

use crate::cli::ExtensionsCommand;

pub(super) async fn run(command: &ExtensionsCommand) -> Result<()> {
    let entries = || inventory(&std::env::current_dir()?);
    let find = |id: &str| {
        let mut matches = entries()?.into_iter().filter(|entry| {
            entry.id == id || entry.id.split_once('/').is_some_and(|(_, name)| name == id)
        });
        let entry = matches.next().with_context(|| {
            format!("unknown extension {id:?}; run `rho extensions list` to see available IDs")
        })?;
        if let Some(other) = matches.next() {
            anyhow::bail!(
                "more than one extension is named {}; use {} or {}",
                id.escape_debug(),
                entry.id.escape_debug(),
                other.id.escape_debug()
            );
        }
        Ok::<_, anyhow::Error>(entry)
    };
    let mut out = io::stdout();
    match command {
        ExtensionsCommand::Add {
            source,
            path,
            git_ref,
            project,
            yes,
        } => {
            let origin = if *project {
                ExtensionOrigin::Project
            } else {
                ExtensionOrigin::User
            };
            manage(
                ExtensionAction::Add {
                    source: source.clone(),
                    path: path.clone(),
                    git_ref: git_ref.clone(),
                    origin,
                },
                *yes,
            )
            .await?;
        }
        ExtensionsCommand::Remove { id, yes } => {
            manage(ExtensionAction::Remove { id: find(id)?.id }, *yes).await?;
        }
        ExtensionsCommand::Check {
            file,
            command,
            failed,
        } => {
            let result =
                rho_tools::CommandResult::exited(/*output_bytes*/ 0, /*failed*/ *failed);
            let sample = check(file, command.clone(), result).await?;
            writeln!(out, "{}", serde_json::to_string(&sample)?)?;
        }
        ExtensionsCommand::List => {
            let entries = entries()?;
            if entries.is_empty() {
                writeln!(out, "No extensions found. Put one in `~/.rho/extensions/` or a project's `.rho/extensions/`.")?;
            }
            for (index, entry) in entries.iter().enumerate() {
                if index != 0 {
                    writeln!(out)?;
                }
                overview(&mut out, entry)?;
            }
        }
        ExtensionsCommand::Inspect { id } => overview(&mut out, &find(id)?)?,
        ExtensionsCommand::Enable { id, yes } => {
            let entry = find(id)?;
            overview(&mut out, &entry)?;
            match &entry.status {
                Status::Invalid(_) => anyhow::bail!("invalid extension"),
                Status::CodeChanged => writeln!(out, "Code changed, permissions unchanged")?,
                Status::PermissionsChanged { runs, writes } => {
                    writeln!(out, "Previously allowed programs: {runs:?}")?;
                    writeln!(out, "Previously allowed log folders: {writes:?}")?;
                }
                Status::NeedsApproval => writeln!(out, "Enable again to approve this exact file")?,
                Status::Enabled | Status::Disabled | Status::Changed => {}
            }
            out.flush()?;
            if !yes {
                ensure!(
                    rho_sessions::stdio::stdin_is_terminal() && out.is_terminal(),
                    "enabling an extension needs a terminal; review its permissions and pass --yes to confirm"
                );
                write!(out, "Enable {}? [y/N] ", id.escape_debug())?;
                out.flush()?;
                let mut answer = String::new();
                io::stdin().read_line(&mut answer)?;
                ensure!(answer.trim().eq_ignore_ascii_case("y"), "not enabled");
            }
            set_enabled(&entry, /*enabled*/ true)?;
            writeln!(out, "Enabled {}", entry.name().escape_debug())?;
        }
        ExtensionsCommand::Disable { id } => {
            let entry = find(id)?;
            set_enabled(&entry, /*enabled*/ false)?;
            writeln!(out, "Disabled {}", entry.name().escape_debug())?;
        }
    }
    Ok(())
}

fn overview(out: &mut impl Write, entry: &Entry) -> io::Result<()> {
    let status = match entry.status {
        Status::Invalid(_) => "invalid",
        Status::Enabled => "enabled",
        Status::Disabled => "disabled",
        Status::NeedsApproval => "needs approval again",
        Status::Changed | Status::CodeChanged | Status::PermissionsChanged { .. } => {
            "changed since you enabled it"
        }
    };
    // A project's declaration can contain terminal controls or fake prompt lines.
    writeln!(out, "{} ({status})", entry.id.escape_debug())?;
    writeln!(out, "  Location: {:?}", entry.path)?;
    if let Some(install) = &entry.install {
        provenance(out, install)?;
    }
    if let Some(script) = &entry.definition {
        writeln!(out, "  Script: {}", script.name.escape_debug())?;
        writeln!(out, "  Version: {}", script.version.escape_debug())?;
        writeln!(out, "  Format version: {}", script.api.escape_debug())?;
        if !script.description.is_empty() {
            writeln!(out, "  Description: {}", script.description.escape_debug())?;
        }
        writeln!(out, "  Can run: {:?}", script.runs)?;
        if !script.runs.is_empty() {
            writeln!(
                out,
                "  Declared programs run with your permissions before command approval. \
                They are not sandboxed."
            )?;
        }
        writeln!(out, "  Can write to: {:?}", script.writes)?;
    }
    if let Some(settings) = &entry.settings {
        writeln!(out, "  Settings: {:?}", settings.path)?;
        if let Some(error) = &settings.error {
            writeln!(out, "  Error: {}", error.escape_debug())?;
        }
        let invalid: Vec<_> = settings
            .fields
            .iter()
            .filter(|f| f.error.is_some())
            .map(|f| &f.name)
            .collect();
        if !invalid.is_empty() {
            writeln!(out, "  Invalid settings: {invalid:?}")?;
        }
        if !settings.unused.is_empty() {
            writeln!(out, "  Unused settings: {:?}", settings.unused)?;
        }
    }
    if !entry.pending.is_empty() {
        writeln!(out, "  Not yet supported: {:?}", entry.pending)?;
    }
    if let Status::Invalid(error) = &entry.status {
        writeln!(out, "  Error: {}", error.escape_debug())?;
    }
    Ok(())
}

fn provenance(out: &mut impl Write, install: &rho_protocol::ExtensionInstall) -> io::Result<()> {
    if install.script_changed {
        writeln!(out, "  Local copy differs from the recorded source")?;
    }
    writeln!(out, "  Source: {}", install.source.escape_debug())?;
    if let Some(path) = &install.path {
        writeln!(out, "  Path: {}", path.escape_debug())?;
    }
    if let Some(commit) = &install.commit {
        writeln!(out, "  Commit: {}", commit.escape_debug())?;
    }
    Ok(())
}

async fn manage(action: ExtensionAction, yes: bool) -> Result<()> {
    let adding = matches!(action, ExtensionAction::Add { .. });
    let request = ExtensionsPrepareParams::new(Some(std::env::current_dir()?), action);
    let preview = request.clone();
    let mut out = io::stdout();
    let preview = match tokio::task::spawn_blocking(move || prepare(preview)).await?? {
        ExtensionsPrepareResponse::Select { names } => {
            writeln!(out, "Choose one with --path <name>:")?;
            for name in names {
                writeln!(out, "  {}", name.escape_debug())?;
            }
            return Ok(());
        }
        ExtensionsPrepareResponse::Review { preview } => preview,
        _ => anyhow::bail!("unsupported extension action"),
    };
    let id = preview.id.escape_debug().to_string();
    let definition = preview.definition;
    let verb = if adding { "Add" } else { "Remove" };
    writeln!(out, "{id} · {}", definition.version.escape_debug())?;
    provenance(&mut out, &preview.install)?;
    writeln!(out, "  Location: {:?}", preview.destination)?;
    if !definition.description.is_empty() {
        writeln!(
            out,
            "  Description: {}",
            definition.description.escape_debug()
        )?;
    }
    writeln!(out, "  Can run: {:?}", definition.runs)?;
    writeln!(out, "  Can write to: {:?}", definition.writes)?;
    if adding {
        writeln!(out, "This extension stays off until you turn it on.")?;
    } else if let Some(path) = &preview.settings_path {
        writeln!(out, "Settings are kept at {path:?}.")?;
    }
    out.flush()?;
    if !yes {
        ensure!(
            rho_sessions::stdio::stdin_is_terminal() && out.is_terminal(),
            "adding or removing an extension needs a terminal; review it and pass --yes to confirm"
        );
        write!(out, "{verb} {id}? [y/N] ")?;
        out.flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        ensure!(
            answer.trim().eq_ignore_ascii_case("y"),
            "not {}",
            if adding { "added" } else { "removed" }
        );
    }
    let params = ExtensionsApplyParams::new(request, preview.revision);
    tokio::task::spawn_blocking(move || apply_install(params)).await??;
    if adding {
        writeln!(out, "Added {id}. It's off.")?;
    } else {
        writeln!(out, "Removed {id}.")?;
        if let Some(path) = preview.settings_path {
            writeln!(out, "Kept settings: {path:?}")?;
        }
    }
    Ok(())
}
