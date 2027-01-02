mod display;

use display::{overview, path_text, review};
use std::io::{self, IsTerminal, Write};

use anyhow::{ensure, Context, Result};
use rho_protocol::{
    ExtensionAction, ExtensionOrigin, ExtensionsApplyParams, ExtensionsPrepareParams,
    ExtensionsPrepareResponse,
};
use rho_sessions::extensions::{
    apply_install, check, inventory, permission_list, prepare, set_enabled, Entry, Status,
};

use super::confirm;
use crate::cli::ExtensionsCommand;

pub(super) async fn run(command: &ExtensionsCommand) -> Result<()> {
    let entries = || inventory(&std::env::current_dir()?);
    let find = |id: &str| {
        let entries = entries()?;
        let named = |entry: &Entry, same: fn(&str, &str) -> bool| {
            let name = entry.id.split_once('/').map(|(_, name)| name);
            same(&entry.id, id) || name.is_some_and(|name| same(name, id))
        };
        // Lists show a declared name that differs only in case without this one.
        let exact = entries.iter().any(|entry| named(entry, |a, b| a == b));
        let same = if exact {
            |a: &str, b: &str| a == b
        } else {
            str::eq_ignore_ascii_case
        };
        let mut matches = entries.into_iter().filter(|entry| named(entry, same));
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
                /*name*/ None,
                *yes,
            )
            .await?;
        }
        ExtensionsCommand::Update { id: None, .. } => check_updates(entries()?).await?,
        ExtensionsCommand::Update { id: Some(id), yes } => {
            let entry = find(id)?;
            manage(
                ExtensionAction::Update {
                    id: entry.id.clone(),
                },
                Some(entry.title()),
                *yes,
            )
            .await?
        }
        ExtensionsCommand::Remove { id, yes } => {
            let entry = find(id)?;
            manage(
                ExtensionAction::Remove {
                    id: entry.id.clone(),
                },
                Some(entry.title()),
                *yes,
            )
            .await?;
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
                Status::Invalid(_) | Status::Interrupted(_) | Status::MissingGuard => {
                    anyhow::bail!("invalid extension")
                }
                Status::CodeChanged => writeln!(out, "Code changed, permissions unchanged")?,
                Status::PermissionsChanged { runs, writes } => {
                    writeln!(
                        out,
                        "Previously allowed programs: {}",
                        permission_list(runs)
                    )?;
                    writeln!(
                        out,
                        "Previously allowed log folders: {}",
                        permission_list(writes)
                    )?;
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
                let question = format!("Enable {}?", entry.title().escape_debug());
                ensure!(confirm::ask(&question, &mut out)?, "not enabled");
            }
            set_enabled(&entry, /*enabled*/ true)?;
            writeln!(out, "Enabled {}", entry.title().escape_debug())?;
        }
        ExtensionsCommand::Disable { id } => {
            let entry = find(id)?;
            set_enabled(&entry, /*enabled*/ false)?;
            writeln!(out, "Disabled {}", entry.title().escape_debug())?;
        }
    }
    Ok(())
}

async fn manage(action: ExtensionAction, name: Option<String>, yes: bool) -> Result<()> {
    let (verb, past, success) = match &action {
        ExtensionAction::Add { .. } => ("Add", "added", "Added"),
        ExtensionAction::Remove { .. } => ("Remove", "removed", "Removed"),
        ExtensionAction::Update { .. } => ("Update", "updated", "Updated"),
        _ => anyhow::bail!("unsupported extension action"),
    };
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
        ExtensionsPrepareResponse::Edited { path, .. } => anyhow::bail!(
            "the copy at {} has changed; move it out of the extensions folder and add it again",
            path_text(&path)
        ),
        ExtensionsPrepareResponse::Unchanged { id } => {
            writeln!(out, "{} is up to date.", name.unwrap_or(id).escape_debug())?;
            return Ok(());
        }
        ExtensionsPrepareResponse::Review { preview } => preview,
        _ => anyhow::bail!("unsupported extension action"),
    };
    let name = name
        .unwrap_or_else(|| preview.definition.name.clone())
        .escape_debug()
        .to_string();
    review(&mut out, &preview, &name)?;
    match request.action {
        ExtensionAction::Add { .. } => {
            writeln!(out, "This extension stays off until you turn it on.")?
        }
        ExtensionAction::Remove { .. } => {
            if let Some(path) = &preview.settings_path {
                writeln!(out, "Settings are kept at {}.", path_text(path))?;
            }
        }
        ExtensionAction::Update { .. } => {
            let update = preview
                .update
                .as_ref()
                .context("Rho did not return update details")?;
            writeln!(
                out,
                "{}",
                if update.enabled {
                    "Stays on with these permissions."
                } else {
                    "Stays off until you turn it on."
                }
            )?;
        }
        _ => anyhow::bail!("unsupported extension action"),
    }
    out.flush()?;
    if !yes {
        ensure!(
            rho_sessions::stdio::stdin_is_terminal() && out.is_terminal(),
            "{} an extension needs a terminal; review it and pass --yes to confirm",
            if preview.update.is_some() {
                "updating"
            } else {
                "adding or removing"
            }
        );
        ensure!(
            confirm::ask(&format!("{verb} {name}?"), &mut out)?,
            "not {past}"
        );
    }
    let params = ExtensionsApplyParams::new(request, preview.revision);
    tokio::task::spawn_blocking(move || apply_install(params)).await??;
    writeln!(
        out,
        "{success} {name}.{suffix}",
        suffix = if adding { " It's off." } else { "" }
    )?;
    if let Some(path) = preview.settings_path {
        writeln!(out, "Kept settings: {}", path_text(&path))?;
    }
    Ok(())
}

async fn check_updates(entries: Vec<Entry>) -> Result<()> {
    let mut out = io::stdout();
    let mut current = Vec::new();
    let mut first_change = None;
    let mut failed = false;
    for entry in &entries {
        if let Status::Interrupted(reason) = &entry.status {
            eprintln!("{reason}");
            failed = true;
            continue;
        }
        if entry.install.is_none() {
            continue;
        }
        let name = entry.title().escape_debug().to_string();
        let request = ExtensionsPrepareParams::new(
            Some(std::env::current_dir()?),
            ExtensionAction::Update {
                id: entry.id.clone(),
            },
        );
        match tokio::task::spawn_blocking(move || prepare(request)).await? {
            Ok(ExtensionsPrepareResponse::Unchanged { .. }) => current.push(name),
            Ok(ExtensionsPrepareResponse::Edited { path, .. }) => {
                eprintln!(
                    "could not check {name}: the copy at {} has changed; move it out of the extensions folder and add it again",
                    path_text(&path)
                );
                failed = true;
            }
            Ok(ExtensionsPrepareResponse::Review { preview }) => {
                if first_change.is_some() {
                    writeln!(out)?;
                }
                review(&mut out, &preview, &name)?;
                first_change.get_or_insert(entry.name());
            }
            Err(error) => {
                eprintln!("{name}: {error}");
                failed = true;
            }
            _ => anyhow::bail!("Rho did not return update details"),
        }
    }
    if first_change.is_some() {
        writeln!(out)?;
    }
    if !current.is_empty() {
        writeln!(out, "Up to date: {}", current.join(", "))?;
    }
    if let Some(name) = first_change {
        let separator = if name.starts_with('-') { "-- " } else { "" };
        writeln!(
            out,
            "Nothing was updated. To update: rho extensions update {separator}{}",
            shell_words::quote(name)
        )?;
    } else if current.is_empty() && !failed {
        writeln!(out, "No extensions to check.")?;
    }
    ensure!(!failed, "some extensions could not be checked");
    Ok(())
}
