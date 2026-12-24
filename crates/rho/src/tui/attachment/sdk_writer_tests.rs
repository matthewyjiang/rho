use std::{path::PathBuf, time::Duration};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::*;
use crate::{
    run_artifacts::{AttachmentEvent, AttachmentReader},
    subagent,
    tui::compaction_display::{
        compaction_call_id, completed_card, running_card, CompactionDisplayFacts,
        CompactionUiOutcome,
    },
};

#[test]
fn attachment_stream_round_trips_view_events() {
    let directory = TempDir::new().unwrap();
    let result_path = directory.path().join(subagent::RESULT_FILE_NAME);
    let mut writer = SdkAttachmentWriter::new(
        &result_path,
        PathBuf::from("/workspace"),
        "inspect the code",
    )
    .unwrap();
    writer
        .on_event(&rho_sdk::RunEvent::AssistantTextDelta {
            text: "found it".into(),
        })
        .unwrap();
    // Message metadata must survive view projection and the on-disk journal,
    // not just the in-memory tool card.
    let message = Box::new(rho_protocol::display::NotificationCard {
        title: "Inspect routing".into(),
        sender: "parent".into(),
        recipient: "reviewer".into(),
        delivery: rho_protocol::display::NotificationDelivery::Queued,
        tone: rho_protocol::display::NotificationTone::Neutral,
        preview: rho_protocol::display::NotificationPreview::Truncated,
        visibility: rho_protocol::display::NotificationVisibility::Activity,
        reference: None,
        subtitle: None,
        body: "Check the queued route.\nKeep the full body.".into(),
        output: None,
        details: vec!["run: abc123".into()],
    });
    let finished = attachment_update(
        &mut writer.adapter,
        ViewModelEvent::ToolFinished {
            call_id: rho_sdk::ToolCallId::from_string("message-call").unwrap(),
            presentation: rho_protocol::display::Presentation::Notification(message.clone()),
            image_asset: None,
        },
    )
    .unwrap();
    writer.writer.write_event(&finished).unwrap();
    drop(writer);

    let mut reader = AttachmentReader::new(directory.path().join(subagent::ATTACHMENT_FILE_NAME));
    let events = reader.read_new().unwrap();

    assert_eq!(
        events,
        vec![
            AttachmentEvent::Prompt("inspect the code".into()),
            AttachmentEvent::AssistantTextDelta("found it".into()),
            AttachmentEvent::ToolFinished {
                key: Some("message-call".into()),
                presentation: rho_protocol::display::Presentation::Notification(message),
            },
        ]
    );
    assert!(reader.read_new().unwrap().is_empty());
}

#[test]
fn compaction_run_events_project_to_tool_attachment_blocks() {
    let mut adapter = SdkEventAdapter::new(PathBuf::from("/workspace"), Default::default());

    let started = translate_run_event(
        &mut adapter,
        &rho_sdk::RunEvent::CompactionStarted {
            trigger: rho_sdk::CompactionTrigger::Automatic,
            message_count: 3,
        },
    );
    let running = running_card();
    let key = Some(compaction_call_id().to_string());
    assert_eq!(
        started,
        vec![AttachmentEvent::ToolStarted {
            key: key.clone(),
            card: running,
        }]
    );

    // Completion is already tool-shaped at the view-model boundary; attach only
    // projects ToolFinished structurally.
    let facts = CompactionDisplayFacts {
        previous_messages: 12,
        current_messages: 4,
        previous_tokens: 12_400,
        current_tokens: 3_100,
        cost_usd_micros: None,
    };
    let card = completed_card(facts);
    assert_eq!(
        attachment_update(
            &mut adapter,
            ViewModelEvent::ToolFinished {
                call_id: compaction_call_id(),
                presentation: card.clone().into(),
                image_asset: None,
            }
        ),
        Some(AttachmentEvent::ToolFinished {
            key,
            presentation: card.into(),
        })
    );
}

#[test]
fn open_compaction_failure_emits_tool_finish_then_failed() {
    let mut adapter = SdkEventAdapter::new(PathBuf::from("/workspace"), Default::default());
    let _ = translate_run_event(
        &mut adapter,
        &rho_sdk::RunEvent::CompactionStarted {
            trigger: rho_sdk::CompactionTrigger::Automatic,
            message_count: 1,
        },
    );

    let events = translate_run_event(
        &mut adapter,
        &rho_sdk::RunEvent::Failed {
            message: "provider unavailable".into(),
            retryability: rho_sdk::Retryability::Retryable,
            revision: rho_sdk::Revision::INITIAL,
        },
    );
    assert_eq!(events.len(), 2);
    let failed = CompactionUiOutcome::Failed {
        detail: "provider unavailable".into(),
    }
    .card();
    assert_eq!(
        events[0],
        AttachmentEvent::ToolFinished {
            key: Some(compaction_call_id().to_string()),
            presentation: failed.into(),
        }
    );
    assert_eq!(
        events[1],
        AttachmentEvent::Failed("provider unavailable".into())
    );
}

#[test]
fn call_id_less_preview_and_later_update_reuse_the_same_key() {
    use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFamily, ToolHeader};

    let mut adapter = SdkEventAdapter::default();
    let preview = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::Default,
        ToolHeader::call("read_file", /*primary*/ None),
    );
    let with_id = ToolCard::new(
        ToolCardStatus::Running,
        ToolFamily::Default,
        ToolHeader::call("read_file", /*primary*/ Some("src/main.rs".into())),
    );
    let call_id = rho_sdk::ToolCallId::from_string("call-stable").unwrap();

    let first = attachment_update(
        &mut adapter,
        ViewModelEvent::ToolCallUpdated {
            index: 0,
            call_id: None,
            card: Some(preview.clone()),
        },
    );
    let second = attachment_update(
        &mut adapter,
        ViewModelEvent::ToolCallUpdated {
            index: 0,
            call_id: Some(call_id.clone()),
            card: Some(with_id.clone()),
        },
    );
    let finished = attachment_update(
        &mut adapter,
        ViewModelEvent::ToolFinished {
            call_id,
            presentation: with_id.clone().into(),
            image_asset: None,
        },
    );

    assert_eq!(
        first,
        Some(AttachmentEvent::ToolPreview {
            key: "preview:0".into(),
            card: preview,
        })
    );
    assert_eq!(
        second,
        Some(AttachmentEvent::ToolPreview {
            key: "preview:0".into(),
            card: with_id.clone(),
        })
    );
    assert_eq!(
        finished,
        Some(AttachmentEvent::ToolFinished {
            key: Some("preview:0".into()),
            presentation: with_id.into(),
        })
    );
}

fn model_call_completed(
    output_tokens: Option<u64>,
    generation_time: Option<Duration>,
    generation_output_tokens: Option<rho_sdk::model::GenerationOutputTokens>,
) -> rho_sdk::RunEvent {
    rho_sdk::RunEvent::ModelCallCompleted {
        profile: rho_sdk::ModelCallProfile {
            provider: "openai".into(),
            model: "gpt".into(),
            reasoning: rho_sdk::ReasoningLevel::Medium,
            service_tier: None,
        },
        metrics: rho_sdk::ModelCallMetrics {
            output_tokens,
            time_to_first_token: Some(Duration::from_millis(200)),
            generation_time,
            total_latency: Duration::from_millis(2_200),
            generation_output_tokens,
        },
    }
}

// Covers: attach journals resolved generation tokens and time from metrics, and
// omits model-call lines without both.
// Owner: attach SDK writer
#[test]
fn model_call_completed_journals_only_resolved_tokens_and_time() {
    use rho_sdk::model::GenerationOutputTokens;
    let journaled = |generation_output_tokens| {
        vec![AttachmentEvent::ModelCallCompleted {
            generation_output_tokens,
            generation_time_ms: 2_000,
        }]
    };
    let two_secs = Some(Duration::from_secs(2));
    for (case, event, expected) in [
        (
            "output tokens fallback",
            model_call_completed(Some(100), two_secs, None),
            journaled(100),
        ),
        (
            "reported generation tokens win",
            model_call_completed(
                Some(100),
                two_secs,
                Some(GenerationOutputTokens::Reported(80)),
            ),
            journaled(80),
        ),
        (
            "unavailable generation tokens",
            model_call_completed(
                Some(100),
                two_secs,
                Some(GenerationOutputTokens::Unavailable),
            ),
            Vec::new(),
        ),
        (
            "missing generation time",
            model_call_completed(Some(100), None, None),
            Vec::new(),
        ),
    ] {
        let mut adapter = SdkEventAdapter::default();
        assert_eq!(
            translate_run_event(&mut adapter, &event),
            expected,
            "{case}"
        );
    }
}

// Covers: a questionnaire call's finished card says how it got its answers,
// and says nothing of the kind when it got none.
// Owner: attach SDK writer
#[test]
fn a_finished_question_says_how_it_was_answered() {
    use rho_protocol::display::{Presentation, ToolCardStatus, ToolFact};
    use rho_sdk::{
        tool::{OperationKind, ToolMetadata, ToolOutput},
        HostInputSource, RunEvent, ToolCompletion,
    };

    let completed = |source| {
        let response = crate::questionnaire::QuestionnaireResponse::new(Vec::new(), source);
        ToolCompletion::Completed(
            ToolOutput::text(crate::questionnaire::response_content(&response)).metadata(
                ToolMetadata::new().operation(OperationKind::Other("questionnaire".into())),
            ),
        )
    };
    let shown = |result| {
        let mut events = translate_run_event(
            &mut SdkEventAdapter::default(),
            &RunEvent::ToolFinished {
                call_id: rho_sdk::ToolCallId::from_string("ask").unwrap(),
                result,
            },
        );
        match events.pop() {
            Some(AttachmentEvent::ToolFinished {
                presentation: Presentation::Card(card),
                ..
            }) => (card.status, card.facts.into_iter().next()),
            other => panic!("no card: {other:?}"),
        }
    };
    let fact = |text: &str| Some(ToolFact::Text { text: text.into() });

    assert_eq!(
        [
            shown(completed(HostInputSource::User)),
            shown(completed(HostInputSource::TimeoutFallback)),
        ],
        [
            (ToolCardStatus::Ok, fact("answered")),
            (ToolCardStatus::Ok, fact("timed out")),
        ]
    );
    let (status, first) = shown(ToolCompletion::Unavailable);
    assert_eq!(status, ToolCardStatus::Error);
    assert!(![fact("answered"), fact("timed out")].contains(&first));
}
