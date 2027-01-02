//! Evaluate a single file with a synthetic result and no ambient authority.
use super::{bounded, engine::Guard, inventory, Invocation, Loaded};
use anyhow::{ensure, Result};
use rho_sdk::ProcessEnvironment;
use rho_tools::{CommandInput, CommandResult};
use serde::Serialize;
use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

#[derive(Default)]
pub(super) struct Preview {
    pub helper: OnceLock<Vec<String>>,
    pub log: OnceLock<String>,
}

#[derive(Serialize, Default)]
pub struct Sample {
    command: String,
    effective: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    guard: Option<Guard>,
    note: Option<String>,
    skipped_helper: Option<Vec<String>>,
    skipped_log: Option<String>,
}

pub async fn check(path: &Path, command: String, result: CommandResult) -> Result<Sample> {
    let path = path.canonicalize()?;
    let preview = Arc::new(Preview::default());
    let input = Arc::new(Invocation {
        command: CommandInput::new(
            command.clone(),
            std::env::current_dir()?,
            ProcessEnvironment::Empty,
            rho_sdk::CancellationToken::new(),
        ),
        secrets: Default::default(),
        preview: Some(preview.clone()),
        notices: Default::default(),
    });
    let cancellation = input.command.cancellation.clone();
    bounded(&cancellation, move |cancelled| {
        let source = inventory::source(&path)?;
        let (ast, definition) = inventory::parse(&path, source)?;
        ensure!(
            definition.git_hosts.is_empty(),
            "this extension connects a Git host; check it with `rho forge check <pull request URL> -- <file>`"
        );
        let script = Arc::new(Loaded::load(ast, definition)?).configure(/*path*/ None)?;
        let mut sample = Sample {
            command,
            ..Sample::default()
        };
        let before = script.invoke(
            input.clone(),
            &sample.command,
            /*changed*/ false,
            super::Stage::Before,
            &cancelled,
        );
        if preview.helper.get().is_none() {
            let text = before?.text.unwrap_or_else(|| sample.command.clone());
            let guard = script.invoke(
                input.clone(),
                &text,
                /*changed*/ text != sample.command,
                super::Stage::Guard,
                &cancelled,
            );
            sample.effective = Some(text.clone());
            if let Some(helper) = preview.helper.get() {
                sample.skipped_helper = Some(helper.clone());
                return Ok(sample);
            }
            sample.guard = guard?.guard;
            if matches!(sample.guard, Some(Guard::Stop(_))) {
                return Ok(sample);
            }
            let after = script.invoke(
                input,
                &text,
                /*changed*/ text != sample.command,
                super::Stage::After(result),
                &cancelled,
            );
            if preview.helper.get().is_none() {
                sample.note = after?.text;
            }
        }
        sample.skipped_helper = preview.helper.get().cloned();
        sample.skipped_log = preview.log.get().cloned();
        Ok(sample)
    })
    .await
}
