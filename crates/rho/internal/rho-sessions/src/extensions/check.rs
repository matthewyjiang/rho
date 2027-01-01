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

#[derive(Serialize, Default)]
pub struct Sample {
    command: String,
    effective: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    guard: Option<serde_json::Value>,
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
    bounded(move |deadline| {
        let source = inventory::source(&path)?;
        let (ast, definition) = inventory::parse(&path, source)?;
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
            deadline.clone(),
        );
        if preview.helper.get().is_none() {
            let text = before?.text.unwrap_or_else(|| sample.command.clone());
            let guard = script.invoke(
                input.clone(),
                &text,
                text != sample.command,
                super::Stage::Guard,
                deadline.clone(),
            );
            if preview.helper.get().is_none() {
                let guard = guard?;
                if let Some(reason) = guard.text {
                    let action = if guard.ask { "ask" } else { "stop" };
                    sample.guard = Some(serde_json::json!({"action":action,"reason":reason}));
                }
            }
            let after = script.invoke(
                input,
                &text,
                /*changed*/ text != sample.command,
                super::Stage::After(result),
                deadline,
            );
            sample.effective = Some(text);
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
