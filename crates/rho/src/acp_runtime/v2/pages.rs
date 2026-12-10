//! Reading every value of a select option an agent shows a page at a time.
//!
//! Devin Cloud offers a session's `repos` 100 values per page, its option's
//! `_meta` marking more (`cognition.ai/hasNext`) and the cursor after them;
//! a `session/set_config_option` to the current value with that cursor in
//! its `_meta` answers with the next page (Devin CLI 3000.17.16,
//! 2026-12-10). The policy says how ([`AcpAgentPolicy::next_page`]); this
//! asks for pages until the last and merges their values into one option.

use super::{v1_options, Updates};
use crate::acp_runtime::{
    handshake::{bounded, error, select_state},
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

/// `options`, the agent's select options, with every value of option `id`
/// the agent pages, in the order it gives them; as they were when it pages
/// none, or offers no such option.
pub(super) async fn all_values<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    mut options: Vec<v1::SessionConfigOption>,
    id: &v1::SessionConfigId,
    policy: &Mutex<P>,
    updates: &mut Updates,
) -> Result<Vec<v1::SessionConfigOption>, Error> {
    let Some(index) = options.iter().position(|option| option.id == *id) else {
        return Ok(options);
    };
    let Some(current) = select_state(&options[index]).map(|(current, _)| current.to_string())
    else {
        return Ok(options);
    };
    let mut page = options[index].clone();
    for _ in 0..PAGE_BUDGET {
        let Some(after) = policy.lock().expect("ACP policy").next_page(&page) else {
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
            &format!("session/set_config_option `{id}` (next page)"),
            updates.ask(session.connection().send_request_to(Agent, request)),
        )
        .await?;
        page = v1_options(&answered.config_options)
            .into_iter()
            .find(|option| option.id == *id)
            .ok_or_else(|| {
                error(format!(
                    "acp: session/set_config_option `{id}` (next page): the agent no longer offers `{id}`"
                ))
            })?;
        options[index] = with_values_of(&options[index], &page);
    }
    Err(error(format!(
        "acp: `{id}` offers more than {PAGE_BUDGET} pages of values, rho's limit; set it in the run's options instead"
    )))
}

/// `option` with the values of `page` it lacks after its own.
fn with_values_of(
    option: &v1::SessionConfigOption,
    page: &v1::SessionConfigOption,
) -> v1::SessionConfigOption {
    let (v1::SessionConfigKind::Select(merged), v1::SessionConfigKind::Select(more)) =
        (&option.kind, &page.kind)
    else {
        return option.clone();
    };
    let options: v1::SessionConfigSelectOptions = match (&merged.options, &more.options) {
        (
            v1::SessionConfigSelectOptions::Ungrouped(have),
            v1::SessionConfigSelectOptions::Ungrouped(more),
        ) => {
            let mut values = have.clone();
            values.extend(
                more.iter()
                    .filter(|value| !have.iter().any(|had| had.value == value.value))
                    .cloned(),
            );
            values.into()
        }
        (
            v1::SessionConfigSelectOptions::Grouped(have),
            v1::SessionConfigSelectOptions::Grouped(more),
        ) => {
            let mut groups = have.clone();
            groups.extend(more.iter().cloned());
            groups.into()
        }
        _ => return option.clone(),
    };
    let mut option = option.clone();
    option.kind = v1::SessionConfigKind::Select(v1::SessionConfigSelect::new(
        merged.current_value.clone(),
        options,
    ));
    // Where the pages read so far end, so reading on asks for no page twice.
    option.meta = page.meta.clone();
    option
}
