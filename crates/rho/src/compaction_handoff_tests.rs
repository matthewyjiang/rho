use pretty_assertions::assert_eq;
use rho_providers::model::{AssistantMessage, Message, ModelIdentity};
use rho_sdk::model::{ProviderContextBlock, ReplayScope};

use super::CompactionScope;

/// A reply carrying a native block that only its own model can replay.
fn native_reply(text: &str) -> Message {
    let identity = ModelIdentity::new("anthropic", "anthropic-messages", "claude-out");
    Message::assistant(AssistantMessage {
        content: vec![rho_providers::model::ContentBlock::Text(text.into())],
        provenance: Some(identity.clone()),
        reasoning_summary: None,
        provider_context: vec![ProviderContextBlock {
            identity,
            kind: "anthropic_content_block".into(),
            position: Some(0),
            data: serde_json::json!({"type": "thinking", "signature": "sig"}),
            replay: ReplayScope::ExactModel,
        }],
    })
}

// Covers: a handoff keeps only portable messages (system, a first turn within
// budget, the summary, a prompt no reply answers yet) and no recent tail; an
// earlier summary is updated; a history that is already a bare handoff
// result, alone or with a new prompt, needs no summary.
// Owner: compaction partition
#[test]
fn handoff_partition_keeps_only_portable_messages() {
    struct Case {
        name: &'static str,
        messages: Vec<Message>,
        /// `None` when there is nothing to hand off.
        expected: Option<Expected>,
    }
    struct Expected {
        previous_summary: Option<&'static str>,
        summarized: Vec<Message>,
        replacement: Vec<Message>,
    }
    let system = Message::System("system".into());
    let task = Message::user_text("do the task");
    let huge = Message::user_text("x".repeat(20_000));
    let reply = native_reply("done the first part");
    let follow_up = Message::user_text("now do the second part");
    let notice = Message::model_context("[conversation model switched]");
    let earlier = Message::compaction_summary(rho_sdk::CompactionTrigger::Manual, "earlier");
    let summary = Message::compaction_summary(rho_sdk::CompactionTrigger::Manual, "new");
    let summarized = |previous_summary, summarized: &[&Message], replacement: &[&Message]| {
        Some(Expected {
            previous_summary,
            summarized: summarized.iter().copied().cloned().collect(),
            replacement: replacement.iter().copied().cloned().collect(),
        })
    };
    let cases = [
        Case {
            name: "unanswered prompt stays after the summary",
            messages: vec![
                system.clone(),
                task.clone(),
                reply.clone(),
                follow_up.clone(),
            ],
            expected: summarized(
                None,
                &[&reply, &follow_up],
                &[&system, &task, &summary, &follow_up],
            ),
        },
        Case {
            name: "answered prompt is only summarized, with no tail",
            messages: vec![
                system.clone(),
                task.clone(),
                reply.clone(),
                follow_up.clone(),
                reply.clone(),
            ],
            expected: summarized(
                None,
                &[&reply, &follow_up, &reply],
                &[&system, &task, &summary],
            ),
        },
        Case {
            name: "a host notice does not answer the prompt",
            messages: vec![
                system.clone(),
                task.clone(),
                reply.clone(),
                follow_up.clone(),
                notice.clone(),
            ],
            expected: summarized(
                None,
                &[&reply, &follow_up, &notice],
                &[&system, &task, &summary, &follow_up],
            ),
        },
        Case {
            name: "oversized first turn is only summarized",
            messages: vec![system.clone(), huge.clone(), reply.clone()],
            expected: summarized(None, &[&huge, &reply], &[&system, &summary]),
        },
        Case {
            name: "unanswered prompt stays at any size",
            messages: vec![system.clone(), task.clone(), reply.clone(), huge.clone()],
            expected: summarized(None, &[&reply, &huge], &[&system, &task, &summary, &huge]),
        },
        Case {
            name: "earlier summary is updated, not summarized",
            messages: vec![system.clone(), task.clone(), earlier.clone(), reply.clone()],
            expected: summarized(Some("earlier"), &[&reply], &[&system, &task, &summary]),
        },
        Case {
            name: "system prompt only",
            messages: vec![system.clone()],
            expected: None,
        },
        Case {
            name: "first prompt not yet answered",
            messages: vec![system.clone(), task.clone()],
            expected: None,
        },
        Case {
            name: "bare handoff result",
            messages: vec![system.clone(), task.clone(), earlier.clone()],
            expected: None,
        },
        Case {
            name: "bare handoff result and a new prompt",
            messages: vec![
                system.clone(),
                task.clone(),
                earlier.clone(),
                follow_up.clone(),
            ],
            expected: None,
        },
    ];

    for case in cases {
        let partition = CompactionScope::Handoff.partition(&case.messages, &[]);
        let Some(expected) = case.expected else {
            assert!(partition.is_none(), "{}", case.name);
            continue;
        };
        let partition = partition.unwrap_or_else(|| panic!("{}: nothing summarized", case.name));
        assert_eq!(
            partition.previous_summary(),
            expected.previous_summary,
            "{}",
            case.name
        );
        assert_eq!(
            partition.summarized().cloned().collect::<Vec<_>>(),
            expected.summarized,
            "{}",
            case.name
        );
        assert_eq!(
            partition.replacement(summary.clone()),
            expected.replacement,
            "{}",
            case.name
        );
    }
}
