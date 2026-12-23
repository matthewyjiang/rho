//! An adapter's custom actions as clients get them for one pull request:
//! the ones its state allows, whether each is available, in which group and
//! order, and what the forge has scheduled.

use std::collections::HashSet;

use rho_protocol::{
    forge_adapter::{self as format, PullRequestState, MERGE_GROUP},
    methods::{PullRequestCustomAction, PullRequestCustomGroup, PullRequestScheduled},
};

use super::answer::Offers;
use crate::app::pull_requests::model::{CustomOffers, PrState};

/// What `offers` offer a pull request in `state`, as `detail` said of its
/// actions' availability (`said`) and of what is `scheduled`.
///
/// An action naming a group `describe` doesn't list is on its own, and a
/// group with no available action is left out with its actions. The merge
/// control of a pull request the adapter can merge isn't: rho's own
/// methods show it anyway, and its actions say why they can't be done. Actions and groups
/// go lowest `order` first, then as `describe` gave them.
pub(crate) fn offered(
    offers: &Offers,
    state: PrState,
    said: &[format::CustomAvailability],
    scheduled: Vec<format::Scheduled>,
) -> CustomOffers {
    let known_group =
        |id: &str| id == MERGE_GROUP || offers.groups.iter().any(|group| group.id.as_str() == id);
    let mut actions: Vec<PullRequestCustomAction> = offers
        .custom
        .iter()
        .filter(|action| allows(action, state))
        .map(|action| {
            let said = said.iter().find(|said| said.id == action.id);
            let available = said.is_none_or(|said| said.available);
            let mut sent = PullRequestCustomAction::new(action.id.as_str(), action.label.as_str());
            sent.description = action.description.clone().map(String::from);
            sent.pinned = action.pinned;
            sent.destructive = action.destructive;
            sent.available = available;
            sent.reason = said
                .filter(|_| !available)
                .and_then(|said| said.reason.clone())
                .map(String::from);
            sent.group = action
                .group
                .as_ref()
                .map(format::CustomId::as_str)
                .filter(|&group| known_group(group))
                .map(str::to_owned);
            sent.order = action.order;
            sent
        })
        .collect();
    let mut shown: HashSet<String> = actions
        .iter()
        .filter(|action| action.available)
        .filter_map(|action| action.group.clone())
        .collect();
    if offers.merges_in(state) {
        shown.insert(MERGE_GROUP.to_owned());
    }
    actions.retain(|action| {
        action
            .group
            .as_ref()
            .is_none_or(|group| shown.contains(group))
    });
    let mut groups: Vec<PullRequestCustomGroup> = offers
        .groups
        .iter()
        .filter(|group| {
            let id = Some(group.id.as_str());
            actions.iter().any(|action| action.group.as_deref() == id)
        })
        .map(|group| {
            PullRequestCustomGroup::new(group.id.as_str(), group.label.as_str(), group.order)
        })
        .collect();
    actions.sort_by_key(|action| action.order);
    groups.sort_by_key(|group| group.order);
    let scheduled = scheduled
        .into_iter()
        .map(|step| {
            let mut sent = PullRequestScheduled::new(step.label);
            sent.since = step.since.map(|at| at.unix_seconds());
            sent.by = step.by;
            sent.cancel = step
                .cancel
                .filter(|id| actions.iter().any(|action| action.id == id.as_str()))
                .map(String::from);
            sent
        })
        .collect();
    CustomOffers {
        actions,
        groups,
        scheduled,
    }
}

/// Whether `action` is offered for a pull request in `state`.
pub(crate) fn allows(action: &format::CustomAction, state: PrState) -> bool {
    let state = match state {
        PrState::Open => PullRequestState::Open,
        PrState::Draft => PullRequestState::Draft,
        PrState::Merged => PullRequestState::Merged,
        PrState::Closed => PullRequestState::Closed,
    };
    match &action.states {
        Some(states) => states.contains(&state),
        None => matches!(state, PullRequestState::Open | PullRequestState::Draft),
    }
}
