use pretty_assertions::assert_eq;
use serde_json::Value;

use super::*;
use crate::app::pull_requests::{
    forge::Forge as _,
    model::{FetchPlan, Post, Thread, GITHUB},
    ScriptedForge,
};

// Covers: people who aren't the user told whose sign-in read it; text its page
// hides reaching the model; or checks still to come read as finished
// Owner: the text of a shared read
#[tokio::test]
async fn it_tells_what_the_page_shows_and_nothing_of_the_user() {
    let forge = ScriptedForge::new();
    forge.set_open("acme/widgets#12", &[], &["lint"]);
    let plan = FetchPlan {
        details: vec![PrId::parse("acme/widgets#12", None).unwrap()],
        ..FetchPlan::default()
    };
    let batch = forge.read(GITHUB, &plan).await.unwrap();
    let mut detail = batch.details.into_iter().next().unwrap().1.unwrap();
    let post = |body: &str| Post {
        id: String::new(),
        author: "ann".into(),
        author_association: None,
        avatar_url: None,
        at: 1_700_000_000,
        body: body.into(),
        verdict: None,
        url: String::new(),
        restricted: false,
    };
    let thread = |body: &str, state| Thread {
        id: String::new(),
        path: "src/lib.rs".into(),
        line: Some(7),
        side: None,
        state,
        comments: vec![post(body)],
        more_comments: 0,
    };
    detail.viewer = Viewer::Login("the-owner".into());
    detail.queued_workflows = 2;
    detail.body = "Adds `<!--` widgets.\n<!-- hidden".into();
    let restricted = |body: &str| Post {
        restricted: true,
        ..post(body)
    };
    detail.posts = vec![post("<!-- hidden -->Nice"), restricted("hidden note")];
    detail.threads = vec![
        thread("Done?", ThreadState::Resolved),
        thread("Why?<!-- hidden -->", ThreadState::Open),
        thread("", ThreadState::Open),
    ];
    detail.threads[1].comments.push(restricted("hidden reply"));
    detail.threads[2].comments = vec![restricted("hidden draft")];

    let told = text(Detailed { detail, at: 0 });
    assert!(
        !told.contains("the-owner") && !told.contains("hidden"),
        "{told}"
    );
    let (first, sent) = told.split_once('\n').unwrap();
    assert!(first.contains("start: 2"), "{first}");
    let sent: Value = serde_json::from_str(sent).unwrap();
    assert_eq!(sent["checks"][0]["name"], "lint");
    assert_eq!(sent["body"], "Adds `<!--` widgets.\n");
    assert_eq!(sent["posts"][0]["body"], " Nice");
    assert_eq!(sent["threads"].as_array().unwrap().len(), 1);
    assert_eq!(sent["threads"][0]["comments"].as_array().unwrap().len(), 1);
    assert_eq!(sent["actions"].as_array().map_or(0, Vec::len), 0);
}
