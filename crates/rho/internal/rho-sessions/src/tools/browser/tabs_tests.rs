use super::*;
use pretty_assertions::assert_eq;

fn target(id: &str, kind: &str, context: Option<&str>) -> TargetInfo {
    TargetInfo {
        target_id: TargetId::from(id),
        kind: kind.to_owned(),
        title: String::new(),
        url: String::new(),
        browser_context_id: context.map(BrowserContextId::from),
        parent_frame_id: None,
    }
}

// Covers: a look for tabs pages opened finds only pages in the session's
// own context it does not track yet: not its own tabs, nor ones it is
// closing, nor another session's pages, nor frames or workers.
// Owner: session tabs
#[test]
fn only_untracked_pages_in_the_sessions_context_are_opened_tabs() {
    let listed = [
        target("own", "page", Some("mine")),
        target("closing", "page", Some("mine")),
        target("other-session", "page", Some("theirs")),
        target("default-context", "page", None),
        target("frame", "iframe", Some("mine")),
        target("worker", "service_worker", Some("mine")),
        target("popup", "page", Some("mine")),
    ];
    let tracked = [&TargetId::from("own"), &TargetId::from("closing")];
    let context = BrowserContextId::from("mine");

    let opened: Vec<_> = opened_pages(&listed, &context, &tracked)
        .map(|target| target.target_id.clone())
        .collect();

    assert_eq!(opened, [TargetId::from("popup")]);
}
