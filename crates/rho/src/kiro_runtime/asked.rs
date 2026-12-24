//! What one of Kiro's permission requests asks for, as rho puts it to the
//! person, and what their approval for the session covers.
//!
//! Kiro's `_meta.kiro.consent` names the capability and the resource, and a
//! capability is several tools': deleting a file asks for `fs_write` as
//! writing it does. Kiro's title names neither the file nor the folder. So
//! the ask is put together from the tool, the resource and, for a command,
//! the folder its call names.

use std::{collections::HashMap, path::Path};

use agent_client_protocol::v1::schema::RequestPermissionRequest;
use serde_json::{json, Value};

use crate::acp_runtime::person::AskedCall;

use super::kiro_meta;

/// The folder of each tool call Kiro told the input of, by the call's id;
/// `None` where the input names none, which runs in the workspace. A
/// permission request leaves the input out.
#[derive(Default)]
pub(super) struct CallFolders(HashMap<String, Option<String>>);

impl CallFolders {
    /// Takes in one notification of Kiro's, `method` with `params`.
    pub(super) fn hear(&mut self, method: &str, params: &Value) {
        let update = &params["update"];
        let (true, Some(id), Some(input)) = (
            method == "session/update",
            update["toolCallId"].as_str(),
            update["rawInput"].as_object(),
        ) else {
            return;
        };
        let folder = self.0.entry(id.to_owned()).or_default();
        if let Some(named) = input.get("cwd").and_then(Value::as_str) {
            *folder = Some(named.to_owned());
        }
    }

    /// The tool call `request` asks for, in a run in `workspace`. An
    /// approval for the session covers only a tool rho knows, on the same
    /// resource; anything else is asked each time.
    pub(super) fn asked_call(
        &self,
        request: &RequestPermissionRequest,
        workspace: &Path,
    ) -> AskedCall {
        let kiros_title = request.tool_call.fields.title.as_deref();
        let meta = request.meta.as_ref();
        let consent = kiro_meta(meta, "consent");
        let named = |key: &str| consent.and_then(|consent| consent[key].as_str());
        let (Some(capability), Some(resource)) = (named("capability"), named("resource")) else {
            return AskedCall {
                title: kiros_title.map(str::to_owned),
                covers: None,
            };
        };
        let tool = kiro_meta(meta, "toolId").and_then(Value::as_str);
        let known = |operation: &str| AskedCall {
            title: Some(format!("{operation} {resource}")),
            covers: Some(key(&[operation, resource])),
        };
        match (capability, tool) {
            ("shell", _) => self.asked_command(request, resource, tool, workspace),
            ("fs_write", Some("fs_write" | "fs_append" | "str_replace")) => known("Write"),
            ("fs_write", Some("delete_file")) => known("Delete"),
            ("fs_read", Some("read_file")) => known("Read"),
            ("fs_read", Some("list_directory")) => known("List"),
            ("fs_read", Some("grep_search")) => known("Search"),
            ("mcp", Some(_)) => known("Call"),
            _ => AskedCall {
                title: Some(match kiros_title {
                    Some(title) if title.contains(resource) => title.to_owned(),
                    Some(title) => format!("{title}: {resource}"),
                    None => format!("{capability}: {resource}"),
                }),
                covers: None,
            },
        }
    }

    fn asked_command(
        &self,
        request: &RequestPermissionRequest,
        command: &str,
        tool: Option<&str>,
        workspace: &Path,
    ) -> AskedCall {
        let call = request.tool_call.tool_call_id.to_string();
        let Some(folder) = self.0.get(&call) else {
            return AskedCall {
                title: Some(format!("In a folder Kiro didn't name: {command}")),
                covers: None,
            };
        };
        let elsewhere = folder
            .as_deref()
            .filter(|folder| Path::new(folder) != workspace);
        let title = match elsewhere {
            // The folder first, as a command could end in text like it.
            Some(folder) => format!("In {folder}: {command}"),
            None => command.to_owned(),
        };
        let covers = match tool {
            Some("run_command") => Some(key(&["Run", elsewhere.unwrap_or_default(), command])),
            _ => None,
        };
        AskedCall {
            title: Some(title),
            covers,
        }
    }
}

/// What an approval covers, kept in its parts: two asks can read alike, as a
/// command can hold any text.
fn key(parts: &[&str]) -> String {
    json!(parts).to_string()
}

#[cfg(test)]
#[path = "asked_tests.rs"]
mod tests;
