//! The key hints under `/pr`. A narrow terminal drops whole hints, the least
//! useful first.

use rho_protocol::PullRequestActionKind;

use super::{
    prompt::{Asked, Mode},
    PullRequestView,
};
use crate::tui::key_hints::{fit, hint, Hint};

pub(super) fn of(view: &PullRequestView, width: usize) -> String {
    let hints: Vec<Hint> = match &view.mode {
        Mode::Comment { .. } => vec![hint("Enter send", 1), hint("Esc cancel", 0)],
        Mode::Confirm(confirm) => {
            let (enter, several) = match &confirm.what {
                Asked::Merge { methods, .. } => ("Enter merge", methods.len() > 1),
                Asked::Unlink { .. } => ("Enter unlink", false),
            };
            let enter = confirm.takes_enter().then_some(hint(enter, 2));
            let method = several.then_some(hint("Tab method", 0));
            let esc = Some(hint("Esc cancel", 1));
            [enter, method, esc].into_iter().flatten().collect()
        }
        Mode::Browse => browse(view),
    };
    fit(&hints, width)
}

fn browse(view: &PullRequestView) -> Vec<Hint> {
    let (all, at) = view.listed();
    let free = view.under_way.is_none();
    let allows = |action| free && view.allows(action).is_some();
    let linked = all.get(at).is_some_and(|shown| shown.link.is_some());
    [
        (allows(PullRequestActionKind::Merge), hint("m merge", 5)),
        (allows(PullRequestActionKind::Ready), hint("r ready", 5)),
        (allows(PullRequestActionKind::Comment), hint("c comment", 4)),
        (!all.is_empty(), hint("o open", 3)),
        (allows(PullRequestActionKind::Draft), hint("r draft", 1)),
        (free && linked, hint("u unlink", 0)),
        (all.len() > 1, hint("Tab next", 2)),
        (true, hint("Esc close", 6)),
    ]
    .into_iter()
    .filter_map(|(shows, hint)| shows.then_some(hint))
    .collect()
}
