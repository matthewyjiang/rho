use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::OTHER;
use crate::display::{
    CodeWindow, DiffRowKind, NotificationDelivery, NotificationOutcome, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationUrgency, NotificationVisibility,
    ToolCardStatus, ToolFact, ToolFamily, ToolHeader,
};
use crate::methods::{AgentRuntime, RuntimeModels, SessionCapability};
use crate::methods::{
    AnswerStop, Applies, ApprovalSource, Ask, AuthKind, AuthStatus, BackgroundItem,
    BackgroundStatus, BranchLookup, Budget, CardTone, ChildRole, CommandAudience, CommandKind,
    CompactionStatus, CompactionTrigger, ConfigLayer, ConfigNamespace, ConfigTable, ContentBlock,
    CredentialStoreKind, DefaultStyle, DetachReason, ExcerptRole, InputAsker, IntegerUnit, JobKind,
    JobState, LoginOutcome, ModelListKind, ModelRefreshOutcome, ModelRuntime, Operation, OwnedAs,
    PathScope, PermissionMode, PlanStatus, ProcessState, ProcessStream, PromptAuthor,
    PullRequestCheckStatus, PullRequestLinkOrigin, PullRequestMergeMethod, PullRequestMergeable,
    PullRequestReview, PullRequestRollup, PullRequestState, PullRequestThreadState,
    PullRequestTrouble, PullRequestVerdict, ReasoningLevel, Resolution, RetryReason,
    SearchLocation, Selection, SessionActivity, SessionControlAction, SessionEvent, SessionMark,
    SessionMcpMode, SessionMcpResourceContent, SessionMcpStatus, SettingKind, StoreSelectedBy,
    ToolContent, ToolKind, ToolStatus, TurnErrorKind, TurnOutcome, UncheckedReason, UnsteerOutcome,
    ValueSource, WorktreeVerdict,
};
use crate::methods::{
    BrowserDriver, BrowserState, CompareState, DaemonEnding, DaemonFeature, ImportOutcome,
    McpSecretKind, RevertOutcome, SealSuite, SecretItem, SyncItem, SyncItemState,
};
use crate::methods::{
    CompactionExtent, CompactionRunOutcome, CompactionRunTrigger, CompactionSkipReason,
    CompactionThreshold, CompactionTier, ContextBasis, ContextMessageKind, HookEvent, HookOutcome,
    HookStatus, HookTools, HookWarning, HooksReloadOutcome, PromptSourceKind,
    SessionMcpReloadOutcome, SessionReportData, SummaryRequestPath, ToolSchemaOrigin,
};
use crate::methods::{
    HooksFileScope, HooksFileStatus, HooksProjectTrust, McpProbeOutcome, McpSeenOutcome,
    McpServerSource, McpTransport, PluginScope, PluginSource, PluginStatus, PluginUpdateOutcome,
};
use crate::methods::{
    RewindAction, RewindConversation, RewoundConversation, RewoundFileResult, TreeRowContent,
    TreeTurnEnd, UntrackedEffectKind,
};

// Covers: the committed schema/protocol.json is what the wire types
// generate, so clients that generate types from it speak the daemon's wire.
// Owner: protocol schema.
#[test]
fn the_committed_schema_matches_the_wire_types() {
    let committed: Value = serde_json::from_str(include_str!("../schema/protocol.json"))
        .expect("schema/protocol.json is JSON");
    assert_eq!(
        committed,
        super::document(),
        "schema/protocol.json is stale; regenerate it with `cargo run -p rho-protocol --example protocol_schema > crates/rho-protocol/schema/protocol.json`"
    );
}

// Covers: one schema describes both what the daemon accepts and what it
// sends, as for an `Option` field serde writes as `null` but reads when
// absent; give such a field `#[serde(default, skip_serializing_if =
// "Option::is_none")]`. Owner: protocol schema.
#[test]
fn every_wire_type_has_one_shape_in_both_directions() {
    assert_eq!(
        super::generate(SchemaSettings::draft2020_12().for_serialize()),
        super::document()
    );
}

// Covers: the enums the schema marks open read every value they do not know
// as `Unknown`, so clients generated from the schema and Rust clients accept
// the same values. Owner: protocol schema.
#[test]
fn enums_marked_open_read_unknown_values_as_unknown() {
    fn reads_as<T: DeserializeOwned + PartialEq>(value: Value, unknown: T) -> bool {
        serde_json::from_value::<T>(value).ok() == Some(unknown)
    }
    let unseen = || json!("from_a_newer_daemon");
    let unseen_tag = || json!({ "type": "from_a_newer_daemon" });
    let unseen_kind = || json!({ "kind": "from_a_newer_daemon" });
    let cases: [(&str, bool); 139] = [
        ("ContextBasis", reads_as(unseen(), ContextBasis::Unknown)),
        (
            "PromptSourceKind",
            reads_as(unseen(), PromptSourceKind::Unknown),
        ),
        (
            "ContextMessageKind",
            reads_as(unseen(), ContextMessageKind::Unknown),
        ),
        ("HookStatus", reads_as(unseen(), HookStatus::Unknown)),
        ("HookEvent", reads_as(unseen(), HookEvent::Unknown)),
        (
            "CompactionRunTrigger",
            reads_as(unseen(), CompactionRunTrigger::Unknown),
        ),
        (
            "CompactionRunOutcome",
            reads_as(unseen(), CompactionRunOutcome::Unknown),
        ),
        (
            "CompactionTier",
            reads_as(unseen(), CompactionTier::Unknown),
        ),
        (
            "SummaryRequestPath",
            reads_as(unseen(), SummaryRequestPath::Unknown),
        ),
        (
            "CompactionSkipReason",
            reads_as(unseen(), CompactionSkipReason::Unknown),
        ),
        (
            "CompactionExtent",
            reads_as(unseen(), CompactionExtent::Unknown),
        ),
        (
            "SessionReportData",
            reads_as(unseen_tag(), SessionReportData::Unknown),
        ),
        (
            "ToolSchemaOrigin",
            reads_as(unseen_tag(), ToolSchemaOrigin::Unknown),
        ),
        ("HookTools", reads_as(unseen_tag(), HookTools::Unknown)),
        ("HookWarning", reads_as(unseen_tag(), HookWarning::Unknown)),
        ("HookOutcome", reads_as(unseen_tag(), HookOutcome::Unknown)),
        (
            "HooksReloadOutcome",
            reads_as(unseen_tag(), HooksReloadOutcome::Unknown),
        ),
        (
            "SessionMcpReloadOutcome",
            reads_as(unseen_tag(), SessionMcpReloadOutcome::Unknown),
        ),
        (
            "SecretDestination",
            reads_as(unseen_kind(), crate::SecretDestination::Unknown),
        ),
        (
            "CompactionThreshold",
            reads_as(unseen_tag(), CompactionThreshold::Unknown),
        ),
        (
            "SessionMcpResourceContent",
            reads_as(unseen_tag(), SessionMcpResourceContent::Unknown),
        ),
        (
            "SessionMcpMode",
            reads_as(unseen(), SessionMcpMode::Unknown),
        ),
        (
            "SessionMcpStatus",
            reads_as(unseen(), SessionMcpStatus::Unknown),
        ),
        ("ProcessState", reads_as(unseen(), ProcessState::Unknown)),
        (
            "BackgroundItem",
            reads_as(unseen_kind(), BackgroundItem::Unknown),
        ),
        ("ExcerptRole", reads_as(unseen(), ExcerptRole::Unknown)),
        (
            "SearchLocation",
            reads_as(unseen_kind(), SearchLocation::Unknown),
        ),
        (
            "BackgroundStatus",
            reads_as(unseen(), BackgroundStatus::Unknown),
        ),
        ("ProcessStream", reads_as(unseen(), ProcessStream::Unknown)),
        ("InputAsker", reads_as(unseen(), InputAsker::Unknown)),
        ("JobKind", reads_as(unseen(), JobKind::Unknown)),
        ("ChildRole", reads_as(unseen(), ChildRole::Unknown)),
        ("OwnedAs", reads_as(unseen(), OwnedAs::Unknown)),
        ("JobState", reads_as(unseen(), JobState::Unknown)),
        ("Budget", reads_as(unseen(), Budget::Unknown)),
        ("ToolKind", reads_as(unseen(), ToolKind::Unknown)),
        ("ToolStatus", reads_as(unseen(), ToolStatus::Unknown)),
        ("PlanStatus", reads_as(unseen(), PlanStatus::Unknown)),
        ("DetachReason", reads_as(unseen(), DetachReason::Unknown)),
        (
            "UnsteerOutcome",
            reads_as(unseen(), UnsteerOutcome::Unknown),
        ),
        (
            "PermissionMode",
            reads_as(unseen(), PermissionMode::Unknown),
        ),
        ("Resolution", reads_as(unseen(), Resolution::Unknown)),
        ("AnswerStop", reads_as(unseen(), AnswerStop::Unknown)),
        ("TurnErrorKind", reads_as(unseen(), TurnErrorKind::Unknown)),
        ("AgentRuntime", reads_as(unseen(), AgentRuntime::Unknown)),
        (
            "RuntimeModels",
            reads_as(
                json!({ "source": "from_a_newer_daemon", "models": [] }),
                RuntimeModels::Unknown,
            ),
        ),
        (
            "SessionCapability",
            reads_as(unseen(), SessionCapability::Unknown),
        ),
        ("TurnOutcome", reads_as(unseen_tag(), TurnOutcome::Unknown)),
        ("Selection", reads_as(unseen(), Selection::Unknown)),
        (
            "SessionControlAction",
            reads_as(unseen(), SessionControlAction::Unknown),
        ),
        ("DefaultStyle", reads_as(unseen(), DefaultStyle::Unknown)),
        ("Ask", reads_as(unseen_kind(), Ask::Unknown)),
        (
            "ApprovalSource",
            reads_as(unseen_kind(), ApprovalSource::Unknown),
        ),
        ("Operation", reads_as(unseen_kind(), Operation::Unknown)),
        ("PathScope", reads_as(unseen_kind(), PathScope::Unknown)),
        (
            "SessionEvent",
            reads_as(unseen_tag(), SessionEvent::Unknown),
        ),
        (
            "SessionActivity",
            reads_as(unseen(), SessionActivity::Unknown),
        ),
        ("ToolContent", reads_as(unseen_tag(), ToolContent::Unknown)),
        (
            "ContentBlock",
            reads_as(unseen_tag(), ContentBlock::Unknown),
        ),
        (
            "CompactionStatus",
            reads_as(unseen_tag(), CompactionStatus::Unknown),
        ),
        (
            "CompactionTrigger",
            reads_as(unseen(), CompactionTrigger::Unknown),
        ),
        ("CardTone", reads_as(unseen(), CardTone::Unknown)),
        ("RetryReason", reads_as(unseen(), RetryReason::Unknown)),
        (
            "UncheckedReason",
            reads_as(unseen(), UncheckedReason::Unknown),
        ),
        (
            "ReasoningLevel",
            reads_as(unseen(), ReasoningLevel::Unknown),
        ),
        ("CommandKind", reads_as(unseen(), CommandKind::Unknown)),
        (
            "CommandAudience",
            reads_as(unseen(), CommandAudience::Unknown),
        ),
        ("AuthKind", reads_as(unseen(), AuthKind::Unknown)),
        ("AuthStatus", reads_as(unseen(), AuthStatus::Unknown)),
        (
            "CredentialStoreKind",
            reads_as(unseen(), CredentialStoreKind::Unknown),
        ),
        (
            "StoreSelectedBy",
            reads_as(unseen(), StoreSelectedBy::Unknown),
        ),
        (
            "LoginOutcome",
            reads_as(unseen_tag(), LoginOutcome::Unknown),
        ),
        ("ToolFamily", reads_as(unseen(), ToolFamily::Unknown)),
        (
            "ToolCardStatus",
            reads_as(unseen(), ToolCardStatus::Unknown),
        ),
        ("ToolHeader", reads_as(unseen_kind(), ToolHeader::Unknown)),
        ("ToolFact", reads_as(unseen_kind(), ToolFact::Unknown)),
        ("DiffRowKind", reads_as(unseen(), DiffRowKind::Unknown)),
        ("CodeWindow", reads_as(unseen(), CodeWindow::Unknown)),
        (
            "NotificationDelivery",
            reads_as(unseen(), NotificationDelivery::Unknown),
        ),
        (
            "NotificationTone",
            reads_as(unseen(), NotificationTone::Unknown),
        ),
        (
            "NotificationUrgency",
            reads_as(unseen(), NotificationUrgency::Unknown),
        ),
        (
            "NotificationOutcome",
            reads_as(unseen(), NotificationOutcome::Unknown),
        ),
        (
            "NotificationSubject",
            reads_as(unseen_kind(), NotificationSubject::Unknown),
        ),
        (
            "NotificationPreview",
            reads_as(unseen(), NotificationPreview::Unknown),
        ),
        (
            "NotificationVisibility",
            reads_as(unseen(), NotificationVisibility::Unknown),
        ),
        ("SettingKind", reads_as(unseen_kind(), SettingKind::Unknown)),
        ("IntegerUnit", reads_as(unseen(), IntegerUnit::Unknown)),
        ("ModelRuntime", reads_as(unseen(), ModelRuntime::Unknown)),
        ("Applies", reads_as(unseen(), Applies::Unknown)),
        (
            "ConfigNamespace",
            reads_as(unseen_kind(), ConfigNamespace::Unknown),
        ),
        ("ValueSource", reads_as(unseen(), ValueSource::Unknown)),
        ("ConfigLayer", reads_as(unseen(), ConfigLayer::Unknown)),
        ("PromptAuthor", reads_as(unseen(), PromptAuthor::Unknown)),
        (
            "WorktreeVerdict",
            reads_as(unseen_kind(), WorktreeVerdict::Unknown),
        ),
        (
            "BranchLookup",
            reads_as(unseen_kind(), BranchLookup::Unknown),
        ),
        (
            "PullRequestLinkOrigin",
            reads_as(unseen(), PullRequestLinkOrigin::Unknown),
        ),
        (
            "PullRequestState",
            reads_as(unseen(), PullRequestState::Unknown),
        ),
        (
            "PullRequestRollup",
            reads_as(unseen(), PullRequestRollup::Unknown),
        ),
        (
            "PullRequestTrouble",
            reads_as(unseen_kind(), PullRequestTrouble::Unknown),
        ),
        (
            "PullRequestReview",
            reads_as(unseen(), PullRequestReview::Unknown),
        ),
        (
            "PullRequestMergeable",
            reads_as(unseen(), PullRequestMergeable::Unknown),
        ),
        (
            "PullRequestMergeMethod",
            reads_as(unseen(), PullRequestMergeMethod::Unknown),
        ),
        (
            "PullRequestCheckStatus",
            reads_as(unseen(), PullRequestCheckStatus::Unknown),
        ),
        (
            "PullRequestVerdict",
            reads_as(unseen(), PullRequestVerdict::Unknown),
        ),
        (
            "PullRequestThreadState",
            reads_as(unseen(), PullRequestThreadState::Unknown),
        ),
        ("ModelListKind", reads_as(unseen(), ModelListKind::Unknown)),
        ("SessionMark", reads_as(unseen_kind(), SessionMark::Unknown)),
        (
            "ModelRefreshOutcome",
            reads_as(unseen_tag(), ModelRefreshOutcome::Unknown),
        ),
        (
            "McpServerSource",
            reads_as(unseen_tag(), McpServerSource::Unknown),
        ),
        (
            "McpTransport",
            reads_as(unseen_tag(), McpTransport::Unknown),
        ),
        (
            "McpProbeOutcome",
            reads_as(unseen_tag(), McpProbeOutcome::Unknown),
        ),
        (
            "McpSeenOutcome",
            reads_as(unseen_tag(), McpSeenOutcome::Unknown),
        ),
        (
            "HooksFileScope",
            reads_as(unseen(), HooksFileScope::Unknown),
        ),
        (
            "HooksFileStatus",
            reads_as(unseen_tag(), HooksFileStatus::Unknown),
        ),
        (
            "HooksProjectTrust",
            reads_as(unseen(), HooksProjectTrust::Unknown),
        ),
        ("ConfigTable", reads_as(unseen(), ConfigTable::Unknown)),
        ("PluginScope", reads_as(unseen(), PluginScope::Unknown)),
        (
            "PluginSource",
            reads_as(unseen_tag(), PluginSource::Unknown),
        ),
        ("PluginStatus", reads_as(unseen(), PluginStatus::Unknown)),
        (
            "PluginUpdateOutcome",
            reads_as(unseen_tag(), PluginUpdateOutcome::Unknown),
        ),
        ("SealSuite", reads_as(unseen(), SealSuite::Unknown)),
        ("SecretItem", reads_as(unseen_tag(), SecretItem::Unknown)),
        ("CompareState", reads_as(unseen(), CompareState::Unknown)),
        ("SyncItem", reads_as(unseen_tag(), SyncItem::Unknown)),
        (
            "ImportOutcome",
            reads_as(unseen_tag(), ImportOutcome::Unknown),
        ),
        ("SyncItemState", reads_as(unseen(), SyncItemState::Unknown)),
        ("McpSecretKind", reads_as(unseen(), McpSecretKind::Unknown)),
        ("DaemonFeature", reads_as(unseen(), DaemonFeature::Unknown)),
        (
            "DaemonEnding",
            reads_as(unseen_kind(), DaemonEnding::Unknown),
        ),
        (
            "RevertOutcome",
            reads_as(unseen_tag(), RevertOutcome::Unknown),
        ),
        (
            "TreeRowContent",
            reads_as(unseen_kind(), TreeRowContent::Unknown),
        ),
        ("TreeTurnEnd", reads_as(unseen(), TreeTurnEnd::Unknown)),
        ("BrowserState", reads_as(unseen(), BrowserState::Unknown)),
        ("BrowserDriver", reads_as(unseen(), BrowserDriver::Unknown)),
        (
            "UntrackedEffectKind",
            reads_as(unseen(), UntrackedEffectKind::Unknown),
        ),
        ("RewindAction", reads_as(unseen(), RewindAction::Unknown)),
        (
            "RewindConversation",
            reads_as(unseen_kind(), RewindConversation::Unknown),
        ),
        (
            "RewoundFileResult",
            reads_as(unseen_kind(), RewoundFileResult::Unknown),
        ),
        (
            "RewoundConversation",
            reads_as(unseen_kind(), RewoundConversation::Unknown),
        ),
    ];

    let document = super::document();
    let open: BTreeSet<&str> = document["$defs"]
        .as_object()
        .expect("$defs is an object")
        .iter()
        .filter(|(_, schema)| {
            schema["anyOf"]
                .as_array()
                .is_some_and(|variants| variants.iter().any(|variant| variant.get(OTHER).is_some()))
        })
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(open, cases.iter().map(|(name, _)| *name).collect());
    for (name, reads_unknown) in cases {
        assert!(
            reads_unknown,
            "{name} does not read an unseen value as Unknown"
        );
    }
    // Marked variants lose their literal `unknown`; one left over is an
    // `Unknown` variant whose enum the schema would publish as closed.
    assert_eq!(
        literal_unknowns(&document["$defs"], "$defs"),
        Vec::<String>::new(),
        "mark each #[serde(other)] variant #[schemars(extend(\"x-rho-other\" = true))]"
    );
}

/// Where under `schema` a value or tag is the literal `"unknown"`.
fn literal_unknowns(schema: &Value, path: &str) -> Vec<String> {
    match schema {
        Value::Object(fields) if fields.get("const") == Some(&json!("unknown")) => {
            vec![path.to_owned()]
        }
        Value::Object(fields) => fields
            .iter()
            .flat_map(|(key, value)| literal_unknowns(value, &format!("{path}/{key}")))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .flat_map(|(index, value)| literal_unknowns(value, &format!("{path}/{index}")))
            .collect(),
        _ => Vec::new(),
    }
}
