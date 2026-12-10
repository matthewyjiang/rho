//! Reading the values of a select option an agent shows a page at a time.
//!
//! Devin Cloud offers a session's `repos` 100 values per page, its option's
//! `_meta` marking more (`cognition.ai/hasNext`) and the cursor after them;
//! a `session/set_config_option` to the current value with that cursor in
//! its `_meta` answers with the next page (Devin CLI 3000.17.16, a
//! zero-prompt session on 2026-12-10). The policy says how
//! ([`AcpAgentPolicy::next_page`]); this asks for pages until one holds
//! what the caller looks for, or the last, merging their values into one
//! option.

use super::{v1_options, Updates};
use crate::acp_runtime::{
    handshake::{bounded, error},
    policy::AcpAgentPolicy,
};
use agent_client_protocol::{
    v1::schema as v1,
    v2::{schema as v2, ActiveSession},
    Agent, Error,
};
use std::sync::Mutex;

/// The most pages of one option a setup reads. Receipt: the one paged
/// option seen, Devin's `repos` on a Pro login with 122 repositories, took
/// 2 pages of at most 100 values (2026-12-10); 50 pages is 5000 values, a
/// tripwire for an agent that never says it holds the last.
pub(super) const PAGE_BUDGET: usize = 50;

/// `options`, the agent's select options, with the values of option `id`
/// on its later pages merged in, in the order the agent gives them, read
/// until `found` holds for the options so far or the agent holds no more;
/// as they were when the agent pages none, or offers no such select.
pub(super) async fn read_until<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    mut options: Vec<v1::SessionConfigOption>,
    id: &v1::SessionConfigId,
    found: impl Fn(&[v1::SessionConfigOption]) -> bool,
    policy: &Mutex<P>,
    updates: &mut Updates,
) -> Result<Vec<v1::SessionConfigOption>, Error> {
    let Some(index) = options.iter().position(|option| option.id == *id) else {
        return Ok(options);
    };
    let v1::SessionConfigKind::Select(select) = &options[index].kind else {
        return Ok(options);
    };
    let current = select.current_value.to_string();
    let step = format!("session/set_config_option `{id}` (next page)");
    for _ in 0..PAGE_BUDGET {
        if found(&options) {
            return Ok(options);
        }
        let Some(after) = policy
            .lock()
            .expect("ACP policy")
            .next_page(&options[index])
        else {
            return Ok(options);
        };
        let request = v2::SetSessionConfigOptionRequest::new(
            session.session_id().clone(),
            id.to_string(),
            v2::SessionConfigOptionValue::Id {
                value: current.clone().into(),
            },
        )
        .meta(after);
        let answered = bounded(
            &step,
            updates.ask(session.connection().send_request_to(Agent, request)),
        )
        .await?;
        let page = v1_options(&answered.config_options)
            .into_iter()
            .find(|option| option.id == *id)
            .ok_or_else(|| error(format!("acp: {step}: the agent no longer offers `{id}`")))?;
        options[index] = merged(&options[index], &page).ok_or_else(|| {
            error(format!(
                "acp: {step}: the page is not a select of the same shape"
            ))
        })?;
    }
    Err(error(format!(
        "acp: `{id}` has more than {PAGE_BUDGET} pages of values, the most rho reads"
    )))
}

/// `option` with the values of `page`, a later page of it, that it lacks
/// after its own, and `page`'s `_meta`, which says where the pages read so
/// far end; `None` when `page` is not a select of the same shape.
pub(super) fn merged(
    option: &v1::SessionConfigOption,
    page: &v1::SessionConfigOption,
) -> Option<v1::SessionConfigOption> {
    let (v1::SessionConfigKind::Select(have), v1::SessionConfigKind::Select(more)) =
        (&option.kind, &page.kind)
    else {
        return None;
    };
    let options: v1::SessionConfigSelectOptions = match (&have.options, &more.options) {
        (
            v1::SessionConfigSelectOptions::Ungrouped(have),
            v1::SessionConfigSelectOptions::Ungrouped(more),
        ) => have
            .iter()
            .chain(new_values(have, more))
            .cloned()
            .collect::<Vec<_>>()
            .into(),
        (
            v1::SessionConfigSelectOptions::Grouped(have),
            v1::SessionConfigSelectOptions::Grouped(more),
        ) => {
            let seen: Vec<_> = have
                .iter()
                .flat_map(|group| group.options.clone())
                .collect();
            have.iter()
                .cloned()
                .chain(more.iter().map(|group| {
                    let mut group = group.clone();
                    group.options = new_values(&seen, &group.options).cloned().collect();
                    group
                }))
                .collect::<Vec<_>>()
                .into()
        }
        _ => return None,
    };
    let mut option = option.clone();
    option.kind = v1::SessionConfigKind::Select(v1::SessionConfigSelect::new(
        have.current_value.clone(),
        options,
    ));
    option.meta = page.meta.clone();
    Some(option)
}

/// The values of `more` none of `have` has.
fn new_values<'a>(
    have: &'a [v1::SessionConfigSelectOption],
    more: &'a [v1::SessionConfigSelectOption],
) -> impl Iterator<Item = &'a v1::SessionConfigSelectOption> {
    more.iter()
        .filter(move |value| !have.iter().any(|had| had.value == value.value))
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
