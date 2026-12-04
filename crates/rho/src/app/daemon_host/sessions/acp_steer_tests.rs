use super::*;
use crate::cli_runtime::parent_messages::message_channel;
use pretty_assertions::assert_eq;

// Covers: a steer outside a turn is not steerable; one in a turn reaches
// its run's inbox with its text and attachments, and its person may
// withdraw it until the run takes it, after which the outcome says how far
// it got: sent, or taken by the agent; an id the turn never had is not
// found.
// Owner: daemon ACP steer port (acp_steer.rs).
#[tokio::test]
async fn a_steer_reaches_the_turn_and_is_withdrawn_until_the_run_takes_it() {
    let steers = AcpSteers::default();
    let content = CliPrompt::text("go left");
    let shown = || {
        vec![ContentBlock::Text {
            text: "go left".to_owned(),
        }]
    };
    let closed = steers
        .steer(&content, shown())
        .map_err(|error| error.error_code());

    let (messages, mut inbox) = message_channel();
    steers.open(messages);
    let withdrawn = steers.steer(&content, shown()).unwrap();
    let sent = steers.steer(&content, shown()).unwrap();
    let withdrew = steers.unsteer(&withdrawn).unwrap();
    // The run takes the next steer, skipping the withdrawn one.
    let taken = inbox.recv().await.unwrap();
    let before_taken = steers.unsteer(&sent).unwrap();
    let shown_events = taken.settle(crate::cli_runtime::parent_messages::Delivered::Steered);
    let after_taken = steers.unsteer(&sent).unwrap();
    let unknown = steers.unsteer(&SteerId::new("acp-steer-other")).unwrap();
    steers.close();

    assert_eq!(
        (
            closed,
            withdrew,
            before_taken,
            after_taken,
            unknown,
            shown_events
        ),
        (
            Err(Some(ErrorCode::NotSteerable)),
            UnsteerOutcome::Withdrawn,
            UnsteerOutcome::Delivered,
            UnsteerOutcome::Applied,
            UnsteerOutcome::NotFound,
            vec![AttachmentEvent::Steered {
                steer: sent.as_str().to_owned(),
                content: shown(),
            }],
        )
    );
}
