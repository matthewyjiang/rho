//! The repository a new Devin session opens with: the workspace's own,
//! found among the values of Devin's `repos` option, every page of them.
//!
//! Devin names a repository `owner/name`, in its forge's case, with no host
//! and no `.git` (`matthewyjiang/rho`; Devin CLI 3000.16.16 on 2026-12-08,
//! 3000.17.16 on 2026-12-10). Rho knows the workspace's as `host/owner/name`
//! ([`crate::git::published::Published::repository`]). One the org doesn't
//! list fails the run before its prompt, so no quota is spent on a session
//! that can't reach it, unless the run sets `repos` itself (`""` runs it
//! with none).

use agent_client_protocol::v1::schema::{
    Meta, SessionConfigKind, SessionConfigOption, SessionConfigSelectOptions, SessionConfigValueId,
};
use serde_json::Value;

/// Devin's repositories select option id.
pub(super) const CONFIG_ID: &str = "repos";
/// Devin's organization select option id, whose current value's name the
/// refusal gives.
const ORG_CONFIG_ID: &str = "org_id";
/// The `_meta` keys of a paged option: whether a page follows the one it
/// holds, and the cursor that asks for it.
const HAS_NEXT: &str = "cognition.ai/hasNext";
const AFTER: &str = "cognition.ai/after";
/// The most repositories a refusal names before saying how many more.
/// Receipt: Matt's org lists 122 (2026-12-10); 20 names, about 600
/// characters, keep the refusal one readable paragraph.
const NAMED_IN_REFUSAL: usize = 20;

/// The `_meta` that asks for the page after the one `option` holds, while
/// Devin marks one.
pub(super) fn next_page(option: &SessionConfigOption) -> Option<Meta> {
    let meta = option.meta.as_ref()?;
    if meta.get(HAS_NEXT) != Some(&Value::Bool(true)) {
        return None;
    }
    let after = meta.get(AFTER)?.as_str()?;
    Some(Meta::from_iter([(AFTER.to_owned(), Value::from(after))]))
}

/// The value of `repos` among `options` that names `repository`
/// (`host/owner/name`): equal to its `owner/name`, or to it whole, ignoring
/// case and a trailing `.git`. Otherwise why the run can't reach it.
pub(super) fn pick(
    repository: &str,
    options: &[SessionConfigOption],
) -> Result<Option<SessionConfigValueId>, String> {
    let wanted = normalized(repository);
    let path = wanted
        .split_once('/')
        .map_or(wanted.as_str(), |(_, path)| path);
    let listed = values(options, CONFIG_ID);
    if let Some(value) = listed
        .iter()
        .find(|value| [wanted.as_str(), path].contains(&normalized(value).as_str()))
    {
        return Ok(Some(value.clone().into()));
    }
    let named: Vec<_> = listed.iter().filter(|value| !value.is_empty()).collect();
    let lists = match named.len() {
        0 => "it lists none".to_owned(),
        count if count <= NAMED_IN_REFUSAL => format!(
            "it lists: {}",
            named
                .iter()
                .map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        count => format!(
            "it lists: {}, and {} more",
            named[..NAMED_IN_REFUSAL]
                .iter()
                .map(|value| value.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            count - NAMED_IN_REFUSAL
        ),
    };
    Err(format!(
        "devin can't reach {repository}: organization \"{}\" doesn't list it ({lists}); connect it in Devin, or set the repos option to \"\" to run without one",
        organization(options)
    ))
}

fn normalized(repository: &str) -> String {
    let lower = repository.to_ascii_lowercase();
    lower.strip_suffix(".git").unwrap_or(&lower).to_owned()
}

/// The values select `id` offers among `options`, grouped or not; none when
/// it offers no such select.
fn values(options: &[SessionConfigOption], id: &str) -> Vec<String> {
    let Some(SessionConfigKind::Select(select)) = options
        .iter()
        .find(|option| option.id.to_string() == id)
        .map(|option| &option.kind)
    else {
        return Vec::new();
    };
    match &select.options {
        SessionConfigSelectOptions::Ungrouped(values) => {
            values.iter().map(|value| value.value.to_string()).collect()
        }
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| &group.options)
            .map(|value| value.value.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// The name of the organization the session is in, as Devin's `org_id`
/// option names its current value; the value itself when it names none.
fn organization(options: &[SessionConfigOption]) -> String {
    let Some(SessionConfigKind::Select(select)) = options
        .iter()
        .find(|option| option.id.to_string() == ORG_CONFIG_ID)
        .map(|option| &option.kind)
    else {
        return "unknown".to_owned();
    };
    let current = &select.current_value;
    let named = match &select.options {
        SessionConfigSelectOptions::Ungrouped(values) => values
            .iter()
            .find(|value| value.value == *current)
            .map(|value| value.name.clone()),
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| &group.options)
            .find(|value| value.value == *current)
            .map(|value| value.name.clone()),
        _ => None,
    };
    named.unwrap_or_else(|| current.to_string())
}

#[cfg(test)]
#[path = "repos_tests.rs"]
mod tests;
