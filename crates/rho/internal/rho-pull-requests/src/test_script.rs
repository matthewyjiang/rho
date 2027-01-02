//! Git host extensions that ask a program, as the guide has one for those
//! who wrote one for Rho 3.

use serde_json::{json, Value as Json};

use crate::{registry::ReadScripts, script::host::ScriptFile};
use rho_protocol::methods::ForgeSource;

/// The extension that connects `host` and asks `command`, a program and its
/// arguments, adding the verb. `offers` says what it can do, its `verbs`
/// included.
pub fn asking(command: &[&str], host: &str, offers: &Json) -> ScriptFile {
    let name = command[0];
    let command = json!(command);
    let mut offers = offers.clone();
    let fields = offers.as_object_mut().unwrap();
    fields.entry("name").or_insert("Fake".into());
    let verbs = fields.remove("verbs").unwrap_or_default();
    let more = verbs.as_array().into_iter().flatten();
    let act = ["actions", "custom_actions"]
        .iter()
        .any(|field| fields.contains_key(*field))
        .then_some("act");
    let functions: String = ["branch", "summary"]
        .into_iter()
        .chain(more.filter_map(Json::as_str))
        .chain(act)
        .map(|verb| format!("def {verb}(ask): return ask_program(\"{verb}\", ask)\n"))
        .collect();
    let offers = offers
        .to_string()
        .replace(":true", ":True")
        .replace(":false", ":False");
    ScriptFile {
        name: format!("user/{name}"),
        source: format!(
            r#"extension(name = "{name}", version = "1", api = "experimental-1", runs = ["{name}"], git_hosts = {{"{host}": {offers}}})

def ask_program(verb, ask):
    answer = run({command} + [verb], stdin = json.encode(ask))
    said = json.decode(answer.out) if answer.out.startswith("{{") else None
    if said and "error" in said:
        why = said["error"]
        {{"signed_out": signed_out, "not_found": not_found}}.get(why["kind"], failed)(why["message"])
    if answer.code != 0:
        failed(answer.err.strip().split("\n")[-1] or "The program exited with %d." % answer.code)
    return said

{functions}"#
        ),
        from: ForgeSource::Extension,
        on: true,
    }
}

/// Reads `files`, all on.
pub fn on(files: Vec<ScriptFile>) -> ReadScripts {
    Box::new(move || Box::pin(std::future::ready(files.clone())))
}
