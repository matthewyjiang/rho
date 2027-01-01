//! Evaluate a single file with a synthetic result and no ambient authority.
use super::{bounded, inventory, Invocation, Loaded};
use anyhow::Result;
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

#[derive(Serialize)]
pub struct Sample {
    command: String,
    effective: Option<String>,
    note: Option<String>,
    skipped_helper: Option<Vec<String>>,
    skipped_log: Option<String>,
}

pub async fn check(path: &Path, command: String, result: CommandResult) -> Result<Sample> {
    let path = path.canonicalize()?;
    let input = Arc::new(Invocation {
        command: CommandInput::new(
            command.clone(),
            std::env::current_dir()?,
            ProcessEnvironment::Empty,
            rho_sdk::CancellationToken::new(),
        ),
        secrets: Default::default(),
        preview: Some(Preview::default()),
    });
    bounded(move |deadline| {
        let source = inventory::source(&path)?;
        let (ast, definition) = inventory::parse(&path, source)?;
        let script = Arc::new(Loaded::load(ast, definition)?);
        let preview = input.preview.as_ref().expect("sample execution");
        let mut sample = Sample {
            command,
            effective: None,
            note: None,
            skipped_helper: None,
            skipped_log: None,
        };
        let before = script.invoke(
            input.clone(),
            &sample.command,
            /*changed*/ false,
            None,
            deadline.clone(),
        );
        if let Some(argv) = preview.helper.get() {
            sample.skipped_helper = Some(argv.clone());
            return Ok(sample);
        }
        let text = before?.text.unwrap_or_else(|| sample.command.clone());
        let after = script.invoke(
            input.clone(),
            &text,
            text != sample.command,
            Some(result),
            deadline,
        );
        sample.effective = Some(text);
        if let Some(argv) = preview.helper.get() {
            sample.skipped_helper = Some(argv.clone());
        } else {
            sample.note = after?.text;
            sample.skipped_log = preview.log.get().cloned();
        }
        Ok(sample)
    })
    .await
}
