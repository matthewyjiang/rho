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
use crate::methods::*;

const REGENERATE: &str = "regenerate it with `cargo run -p rho-protocol --example protocol_schema > crates/rho-protocol/schema/protocol.json`";

// Covers: the committed schema/protocol.json is what the wire types
// generate, so clients that generate types from it speak the daemon's wire,
// laid out as the example prints it, so concurrent additions merge cleanly.
// Owner: protocol schema.
#[test]
fn the_committed_schema_matches_the_wire_types() {
    let committed = include_str!("../schema/protocol.json");
    let parsed: Value = serde_json::from_str(committed).expect("schema/protocol.json is JSON");
    assert_eq!(
        parsed,
        super::document(),
        "schema/protocol.json is stale; {REGENERATE}"
    );
    assert!(
        committed.replace("\r\n", "\n") == super::document_text(),
        "schema/protocol.json is not laid out as the example prints it; {REGENERATE}"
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

// Covers: a client that forgets `value` must not erase a saved override.
// Owner: protocol wire decoding; the schema's two directions alone cannot catch this.
#[test]
fn resetting_an_extension_setting_requires_explicit_null() {
    let mut params = json!({"id": "user/rtk", "revision": "rev", "key": "verbose"});
    assert!(serde_json::from_value::<ExtensionsSetSettingParams>(params.clone()).is_err());

    params["value"] = json!(1.5);
    let future = serde_json::from_value::<ExtensionsSetSettingParams>(params.clone()).unwrap();
    assert_eq!(future.value, Some(ExtensionSettingValue::Unknown));
    assert!(serde_json::to_value(future).is_err());

    params["value"] = Value::Null;
    let reset = serde_json::from_value::<ExtensionsSetSettingParams>(params.clone()).unwrap();
    assert_eq!(reset.value, None);
    assert_eq!(serde_json::to_value(reset).unwrap(), params);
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
    let cases = [
        ("AboutAct", reads_as(unseen_kind(), AboutAct::Unknown)),
        ("AboutAuthor", reads_as(unseen(), AboutAuthor::Unknown)),
        ("AgentAccess", reads_as(unseen(), AgentAccess::Unknown)),
        (
            "AgentModelPolicy",
            reads_as(unseen(), AgentModelPolicy::Unknown),
        ),
        ("AgentOrigin", reads_as(unseen(), AgentOrigin::Unknown)),
        (
            "AgentPromptPolicy",
            reads_as(unseen(), AgentPromptPolicy::Unknown),
        ),
        ("AgentRuntime", reads_as(unseen(), AgentRuntime::Unknown)),
        ("AgentTools", reads_as(unseen_tag(), AgentTools::Unknown)),
        ("AnswerStop", reads_as(unseen(), AnswerStop::Unknown)),
        ("Applies", reads_as(unseen(), Applies::Unknown)),
        (
            "ApprovalSource",
            reads_as(unseen_kind(), ApprovalSource::Unknown),
        ),
        ("Ask", reads_as(unseen_kind(), Ask::Unknown)),
        ("AuthKind", reads_as(unseen(), AuthKind::Unknown)),
        ("AuthStatus", reads_as(unseen(), AuthStatus::Unknown)),
        ("AwayReason", reads_as(unseen(), AwayReason::Unknown)),
        (
            "BackgroundItem",
            reads_as(unseen_kind(), BackgroundItem::Unknown),
        ),
        (
            "BackgroundStatus",
            reads_as(unseen(), BackgroundStatus::Unknown),
        ),
        ("BotAction", reads_as(unseen_kind(), BotAction::Unknown)),
        (
            "BotConnection",
            reads_as(unseen_kind(), BotConnection::Unknown),
        ),
        ("BotFace", reads_as(unseen(), BotFace::Unknown)),
        ("BotLevel", reads_as(unseen(), BotLevel::Unknown)),
        (
            "BotLinkedFolderResponse",
            reads_as(unseen_kind(), BotLinkedFolderResponse::Unknown),
        ),
        (
            "BotLinkedReadResponse",
            reads_as(unseen_kind(), BotLinkedReadResponse::Unknown),
        ),
        (
            "BotLinkedWork",
            reads_as(unseen_kind(), BotLinkedWork::Unknown),
        ),
        ("BotReadTool", reads_as(unseen(), BotReadTool::Unknown)),
        (
            "BranchLookup",
            reads_as(unseen_kind(), BranchLookup::Unknown),
        ),
        ("BrowserCursor", reads_as(unseen(), BrowserCursor::Unknown)),
        ("BrowserDriver", reads_as(unseen(), BrowserDriver::Unknown)),
        ("BrowserState", reads_as(unseen(), BrowserState::Unknown)),
        ("Budget", reads_as(unseen(), Budget::Unknown)),
        ("CardTone", reads_as(unseen(), CardTone::Unknown)),
        ("ChildRole", reads_as(unseen(), ChildRole::Unknown)),
        (
            "CliProxyApiKeyState",
            reads_as(unseen(), CliProxyApiKeyState::Unknown),
        ),
        (
            "CliProxyApiWire",
            reads_as(unseen(), CliProxyApiWire::Unknown),
        ),
        ("CodeWindow", reads_as(unseen(), CodeWindow::Unknown)),
        (
            "CommandAudience",
            reads_as(unseen(), CommandAudience::Unknown),
        ),
        ("CommandKind", reads_as(unseen(), CommandKind::Unknown)),
        (
            "CompactionExtent",
            reads_as(unseen(), CompactionExtent::Unknown),
        ),
        (
            "CompactionRunOutcome",
            reads_as(unseen(), CompactionRunOutcome::Unknown),
        ),
        (
            "CompactionRunTrigger",
            reads_as(unseen(), CompactionRunTrigger::Unknown),
        ),
        (
            "CompactionSkipReason",
            reads_as(unseen(), CompactionSkipReason::Unknown),
        ),
        (
            "CompactionStatus",
            reads_as(unseen_tag(), CompactionStatus::Unknown),
        ),
        (
            "CompactionThreshold",
            reads_as(unseen_tag(), CompactionThreshold::Unknown),
        ),
        (
            "CompactionTier",
            reads_as(unseen(), CompactionTier::Unknown),
        ),
        (
            "CompactionTrigger",
            reads_as(unseen(), CompactionTrigger::Unknown),
        ),
        ("CompareState", reads_as(unseen(), CompareState::Unknown)),
        ("Compression", reads_as(unseen(), Compression::Unknown)),
        ("ConfigLayer", reads_as(unseen(), ConfigLayer::Unknown)),
        (
            "ConfigNamespace",
            reads_as(unseen_kind(), ConfigNamespace::Unknown),
        ),
        ("ConfigTable", reads_as(unseen(), ConfigTable::Unknown)),
        (
            "ContentBlock",
            reads_as(unseen_tag(), ContentBlock::Unknown),
        ),
        ("ContextBasis", reads_as(unseen(), ContextBasis::Unknown)),
        (
            "ContextMessageKind",
            reads_as(unseen(), ContextMessageKind::Unknown),
        ),
        (
            "ControlFailureKind",
            reads_as(unseen(), ControlFailureKind::Unknown),
        ),
        (
            "CredentialStoreKind",
            reads_as(unseen(), CredentialStoreKind::Unknown),
        ),
        (
            "DaemonEnding",
            reads_as(unseen_kind(), DaemonEnding::Unknown),
        ),
        ("DaemonFeature", reads_as(unseen(), DaemonFeature::Unknown)),
        ("DefaultStyle", reads_as(unseen(), DefaultStyle::Unknown)),
        ("DeferredKind", reads_as(unseen(), DeferredKind::Unknown)),
        ("DetachReason", reads_as(unseen(), DetachReason::Unknown)),
        ("DeviceKind", reads_as(unseen(), DeviceKind::Unknown)),
        ("DiffRowKind", reads_as(unseen(), DiffRowKind::Unknown)),
        ("ExcerptRole", reads_as(unseen(), ExcerptRole::Unknown)),
        (
            "ExtensionAction",
            reads_as(unseen_kind(), ExtensionAction::Unknown),
        ),
        (
            "ExtensionOrigin",
            reads_as(unseen(), ExtensionOrigin::Unknown),
        ),
        (
            "ExtensionSettingValue",
            reads_as(json!(["future"]), ExtensionSettingValue::Unknown),
        ),
        (
            "ExtensionStatus",
            reads_as(unseen_kind(), ExtensionStatus::Unknown),
        ),
        (
            "ExtensionsPrepareResponse",
            reads_as(unseen_kind(), ExtensionsPrepareResponse::Unknown),
        ),
        ("ForgeDiff", reads_as(unseen_kind(), ForgeDiff::Unknown)),
        ("ForgeKind", reads_as(unseen_kind(), ForgeKind::Unknown)),
        (
            "ForgePullRequestAction",
            reads_as(unseen_kind(), ForgePullRequestAction::Unknown),
        ),
        ("ForgeSource", reads_as(unseen(), ForgeSource::Unknown)),
        ("ForgeState", reads_as(unseen_kind(), ForgeState::Unknown)),
        ("FsListing", reads_as(unseen_kind(), FsListing::Unknown)),
        ("FsRead", reads_as(unseen_kind(), FsRead::Unknown)),
        (
            "FsReadContent",
            reads_as(unseen_kind(), FsReadContent::Unknown),
        ),
        ("FsResolved", reads_as(unseen_kind(), FsResolved::Unknown)),
        ("FsWrite", reads_as(unseen_kind(), FsWrite::Unknown)),
        ("GhAuth", reads_as(unseen_kind(), GhAuth::Unknown)),
        ("GhFoundBy", reads_as(unseen(), GhFoundBy::Unknown)),
        ("GhState", reads_as(unseen_kind(), GhState::Unknown)),
        ("GhStatus", reads_as(unseen_kind(), GhStatus::Unknown)),
        (
            "GhTokenSource",
            reads_as(unseen_kind(), GhTokenSource::Unknown),
        ),
        ("GitDiff", reads_as(unseen_kind(), GitDiff::Unknown)),
        ("GitHead", reads_as(unseen_kind(), GitHead::Unknown)),
        ("GuestAccess", reads_as(unseen(), GuestAccess::Unknown)),
        ("HookEvent", reads_as(unseen(), HookEvent::Unknown)),
        ("HookOutcome", reads_as(unseen_tag(), HookOutcome::Unknown)),
        ("HookStatus", reads_as(unseen(), HookStatus::Unknown)),
        ("HookTools", reads_as(unseen_tag(), HookTools::Unknown)),
        ("HookWarning", reads_as(unseen_tag(), HookWarning::Unknown)),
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
        (
            "HooksReloadOutcome",
            reads_as(unseen_tag(), HooksReloadOutcome::Unknown),
        ),
        (
            "HostStreamEnd",
            reads_as(unseen_kind(), HostStreamEnd::Unknown),
        ),
        (
            "ImportOutcome",
            reads_as(unseen_tag(), ImportOutcome::Unknown),
        ),
        ("InputAsker", reads_as(unseen(), InputAsker::Unknown)),
        ("IntegerUnit", reads_as(unseen(), IntegerUnit::Unknown)),
        ("JobKind", reads_as(unseen(), JobKind::Unknown)),
        ("JobState", reads_as(unseen(), JobState::Unknown)),
        ("JoinOutcome", reads_as(unseen_kind(), JoinOutcome::Unknown)),
        ("LeftOutWhy", reads_as(unseen(), LeftOutWhy::Unknown)),
        ("LimitsFailure", reads_as(unseen(), LimitsFailure::Unknown)),
        ("LimitsOrigin", reads_as(unseen(), LimitsOrigin::Unknown)),
        (
            "LimitsProxyKind",
            reads_as(unseen(), LimitsProxyKind::Unknown),
        ),
        (
            "LimitsProxyProvider",
            reads_as(unseen(), LimitsProxyProvider::Unknown),
        ),
        ("LimitsScope", reads_as(unseen(), LimitsScope::Unknown)),
        (
            "LinkGrantFolders",
            reads_as(unseen_kind(), LinkGrantFolders::Unknown),
        ),
        ("LinkOpener", reads_as(unseen(), LinkOpener::Unknown)),
        ("LinkPath", reads_as(unseen(), LinkPath::Unknown)),
        ("LinkState", reads_as(unseen_kind(), LinkState::Unknown)),
        (
            "ListenRefusal",
            reads_as(unseen_kind(), ListenRefusal::Unknown),
        ),
        (
            "LoginOutcome",
            reads_as(unseen_tag(), LoginOutcome::Unknown),
        ),
        (
            "McpProbeOutcome",
            reads_as(unseen_tag(), McpProbeOutcome::Unknown),
        ),
        ("McpSecretKind", reads_as(unseen(), McpSecretKind::Unknown)),
        (
            "McpSeenOutcome",
            reads_as(unseen_tag(), McpSeenOutcome::Unknown),
        ),
        (
            "McpServeDeliveryResult",
            reads_as(unseen_kind(), McpServeDeliveryResult::Unknown),
        ),
        (
            "McpServeTransport",
            reads_as(unseen_kind(), McpServeTransport::Unknown),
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
            "MeshNoticeEvent",
            reads_as(unseen_kind(), MeshNoticeEvent::Unknown),
        ),
        ("MeshReport", reads_as(unseen(), MeshReport::Unknown)),
        (
            "MessageOrigin",
            reads_as(unseen_kind(), MessageOrigin::Unknown),
        ),
        ("ModelListKind", reads_as(unseen(), ModelListKind::Unknown)),
        (
            "ModelPromptMode",
            reads_as(unseen(), ModelPromptMode::Unknown),
        ),
        (
            "ModelPromptStatus",
            reads_as(unseen_tag(), ModelPromptStatus::Unknown),
        ),
        (
            "ModelRefreshOutcome",
            reads_as(unseen_tag(), ModelRefreshOutcome::Unknown),
        ),
        ("ModelRuntime", reads_as(unseen(), ModelRuntime::Unknown)),
        (
            "MonitorFailure",
            reads_as(unseen_kind(), MonitorFailure::Unknown),
        ),
        ("MonitorState", reads_as(unseen(), MonitorState::Unknown)),
        (
            "MonitorValidateResponse",
            reads_as(json!({"status":"new"}), MonitorValidateResponse::Unknown),
        ),
        (
            "NetworkService",
            reads_as(unseen(), NetworkService::Unknown),
        ),
        (
            "NotificationDelivery",
            reads_as(unseen(), NotificationDelivery::Unknown),
        ),
        (
            "NotificationOutcome",
            reads_as(unseen(), NotificationOutcome::Unknown),
        ),
        (
            "NotificationPreview",
            reads_as(unseen(), NotificationPreview::Unknown),
        ),
        (
            "NotificationSubject",
            reads_as(unseen_kind(), NotificationSubject::Unknown),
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
            "NotificationVisibility",
            reads_as(unseen(), NotificationVisibility::Unknown),
        ),
        ("Operation", reads_as(unseen_kind(), Operation::Unknown)),
        ("OwnedAs", reads_as(unseen(), OwnedAs::Unknown)),
        ("PastEnd", reads_as(unseen(), PastEnd::Unknown)),
        ("PathScope", reads_as(unseen_kind(), PathScope::Unknown)),
        ("PathStyle", reads_as(unseen(), PathStyle::Unknown)),
        (
            "PendingRevokeState",
            reads_as(unseen_kind(), PendingRevokeState::Unknown),
        ),
        (
            "PermissionMode",
            reads_as(unseen(), PermissionMode::Unknown),
        ),
        ("PlanStatus", reads_as(unseen(), PlanStatus::Unknown)),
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
        ("ProcessState", reads_as(unseen(), ProcessState::Unknown)),
        ("ProcessStream", reads_as(unseen(), ProcessStream::Unknown)),
        ("PromptAuthor", reads_as(unseen(), PromptAuthor::Unknown)),
        (
            "PromptSourceKind",
            reads_as(unseen(), PromptSourceKind::Unknown),
        ),
        (
            "PromptTemplateOverride",
            reads_as(unseen_tag(), PromptTemplateOverride::Unknown),
        ),
        (
            "PromptTemplateSource",
            reads_as(unseen_tag(), PromptTemplateSource::Unknown),
        ),
        (
            "PromptTemplateStatus",
            reads_as(unseen_tag(), PromptTemplateStatus::Unknown),
        ),
        ("PromptedBy", reads_as(unseen(), PromptedBy::Unknown)),
        (
            "ProviderSetupResponse",
            reads_as(unseen_kind(), ProviderSetupResponse::Unknown),
        ),
        (
            "PullRequestActionKind",
            reads_as(unseen(), PullRequestActionKind::Unknown),
        ),
        (
            "PullRequestCheckStatus",
            reads_as(unseen(), PullRequestCheckStatus::Unknown),
        ),
        (
            "PullRequestLinkOrigin",
            reads_as(unseen(), PullRequestLinkOrigin::Unknown),
        ),
        (
            "PullRequestMergeMethod",
            reads_as(unseen(), PullRequestMergeMethod::Unknown),
        ),
        (
            "PullRequestMergeable",
            reads_as(unseen(), PullRequestMergeable::Unknown),
        ),
        (
            "PullRequestReview",
            reads_as(unseen(), PullRequestReview::Unknown),
        ),
        (
            "PullRequestRollup",
            reads_as(unseen(), PullRequestRollup::Unknown),
        ),
        (
            "PullRequestState",
            reads_as(unseen(), PullRequestState::Unknown),
        ),
        (
            "PullRequestThreadSide",
            reads_as(unseen(), PullRequestThreadSide::Unknown),
        ),
        (
            "PullRequestThreadState",
            reads_as(unseen(), PullRequestThreadState::Unknown),
        ),
        (
            "PullRequestTrouble",
            reads_as(unseen_kind(), PullRequestTrouble::Unknown),
        ),
        (
            "PullRequestVerdict",
            reads_as(unseen(), PullRequestVerdict::Unknown),
        ),
        (
            "PushEnvironment",
            reads_as(unseen(), PushEnvironment::Unknown),
        ),
        ("QueueRemoval", reads_as(unseen(), QueueRemoval::Unknown)),
        (
            "ReasoningLevel",
            reads_as(unseen(), ReasoningLevel::Unknown),
        ),
        ("Resolution", reads_as(unseen(), Resolution::Unknown)),
        ("RetryReason", reads_as(unseen(), RetryReason::Unknown)),
        (
            "RevertOutcome",
            reads_as(unseen_tag(), RevertOutcome::Unknown),
        ),
        ("RewindAction", reads_as(unseen(), RewindAction::Unknown)),
        (
            "RewindConversation",
            reads_as(unseen_kind(), RewindConversation::Unknown),
        ),
        (
            "RewoundConversation",
            reads_as(unseen_kind(), RewoundConversation::Unknown),
        ),
        (
            "RewoundFileResult",
            reads_as(unseen_kind(), RewoundFileResult::Unknown),
        ),
        ("RhoNotice", reads_as(unseen(), RhoNotice::Unknown)),
        (
            "RuntimeLogoutOutcome",
            reads_as(unseen(), RuntimeLogoutOutcome::Unknown),
        ),
        (
            "RuntimeModels",
            reads_as(
                json!({ "source": "from_a_newer_daemon", "models": [] }),
                RuntimeModels::Unknown,
            ),
        ),
        (
            "RuntimeSignInState",
            reads_as(unseen(), RuntimeSignInState::Unknown),
        ),
        ("SealSuite", reads_as(unseen(), SealSuite::Unknown)),
        (
            "SearchLocation",
            reads_as(unseen_kind(), SearchLocation::Unknown),
        ),
        (
            "SecretDestination",
            reads_as(unseen_kind(), crate::SecretDestination::Unknown),
        ),
        ("SecretItem", reads_as(unseen_tag(), SecretItem::Unknown)),
        ("Selection", reads_as(unseen(), Selection::Unknown)),
        ("ServiceState", reads_as(unseen(), ServiceState::Unknown)),
        (
            "SessionActivity",
            reads_as(unseen(), SessionActivity::Unknown),
        ),
        ("SessionCall", reads_as(unseen(), SessionCall::Unknown)),
        (
            "SessionCapability",
            reads_as(unseen(), SessionCapability::Unknown),
        ),
        (
            "SessionControlAction",
            reads_as(unseen(), SessionControlAction::Unknown),
        ),
        (
            "SessionEvent",
            reads_as(unseen_tag(), SessionEvent::Unknown),
        ),
        ("SessionMark", reads_as(unseen_kind(), SessionMark::Unknown)),
        (
            "SessionMcpMode",
            reads_as(unseen(), SessionMcpMode::Unknown),
        ),
        (
            "SessionMcpReloadOutcome",
            reads_as(unseen_tag(), SessionMcpReloadOutcome::Unknown),
        ),
        (
            "SessionMcpResourceContent",
            reads_as(unseen_tag(), SessionMcpResourceContent::Unknown),
        ),
        (
            "SessionMcpStatus",
            reads_as(unseen(), SessionMcpStatus::Unknown),
        ),
        (
            "SessionReportData",
            reads_as(unseen_tag(), SessionReportData::Unknown),
        ),
        ("SettingKind", reads_as(unseen_kind(), SettingKind::Unknown)),
        ("SetupInput", reads_as(unseen_kind(), SetupInput::Unknown)),
        ("SetupKey", reads_as(unseen(), SetupKey::Unknown)),
        ("SetupKeyScope", reads_as(unseen(), SetupKeyScope::Unknown)),
        ("SetupKind", reads_as(unseen(), SetupKind::Unknown)),
        ("SetupPurpose", reads_as(unseen(), SetupPurpose::Unknown)),
        (
            "SharedEffect",
            reads_as(unseen_kind(), SharedEffect::Unknown),
        ),
        (
            "SharedSettings",
            reads_as(unseen_kind(), SharedSettings::Unknown),
        ),
        (
            "SharedStatus",
            reads_as(unseen_kind(), SharedStatus::Unknown),
        ),
        (
            "SharedUnavailable",
            reads_as(unseen_kind(), SharedUnavailable::Unknown),
        ),
        ("SkillAccess", reads_as(unseen(), SkillAccess::Unknown)),
        ("SkillFolder", reads_as(unseen(), SkillFolder::Unknown)),
        ("SkillSource", reads_as(unseen_tag(), SkillSource::Unknown)),
        ("SkillStatus", reads_as(unseen_tag(), SkillStatus::Unknown)),
        (
            "StoreSelectedBy",
            reads_as(unseen(), StoreSelectedBy::Unknown),
        ),
        (
            "SummaryRequestPath",
            reads_as(unseen(), SummaryRequestPath::Unknown),
        ),
        ("SyncItem", reads_as(unseen_tag(), SyncItem::Unknown)),
        ("SyncItemState", reads_as(unseen(), SyncItemState::Unknown)),
        (
            "ToolCardStatus",
            reads_as(unseen(), ToolCardStatus::Unknown),
        ),
        ("ToolContent", reads_as(unseen_tag(), ToolContent::Unknown)),
        ("ToolFact", reads_as(unseen_kind(), ToolFact::Unknown)),
        ("ToolFamily", reads_as(unseen(), ToolFamily::Unknown)),
        ("ToolHeader", reads_as(unseen_kind(), ToolHeader::Unknown)),
        ("ToolKind", reads_as(unseen(), ToolKind::Unknown)),
        (
            "ToolSchemaOrigin",
            reads_as(unseen_tag(), ToolSchemaOrigin::Unknown),
        ),
        ("ToolStatus", reads_as(unseen(), ToolStatus::Unknown)),
        (
            "TranscriptBudget",
            reads_as(unseen(), TranscriptBudget::Unknown),
        ),
        (
            "TranscriptFailure",
            reads_as(unseen_kind(), TranscriptFailure::Unknown),
        ),
        (
            "TreePromptSource",
            reads_as(unseen(), TreePromptSource::Unknown),
        ),
        (
            "TreeRowContent",
            reads_as(unseen_kind(), TreeRowContent::Unknown),
        ),
        ("TreeTurnEnd", reads_as(unseen(), TreeTurnEnd::Unknown)),
        ("TriggerHold", reads_as(unseen_kind(), TriggerHold::Unknown)),
        (
            "TriggerRunAnswer",
            reads_as(unseen_kind(), TriggerRunAnswer::Unknown),
        ),
        (
            "TriggerTarget",
            reads_as(unseen_kind(), TriggerTarget::Unknown),
        ),
        ("TriggerTime", reads_as(unseen_kind(), TriggerTime::Unknown)),
        ("TurnErrorKind", reads_as(unseen(), TurnErrorKind::Unknown)),
        ("TurnOutcome", reads_as(unseen_tag(), TurnOutcome::Unknown)),
        (
            "UncheckedReason",
            reads_as(unseen(), UncheckedReason::Unknown),
        ),
        (
            "UnsteerOutcome",
            reads_as(unseen(), UnsteerOutcome::Unknown),
        ),
        (
            "UntrackedEffectKind",
            reads_as(unseen(), UntrackedEffectKind::Unknown),
        ),
        ("UpdateMethod", reads_as(unseen(), UpdateMethod::Unknown)),
        (
            "UpdateOutcome",
            reads_as(unseen_kind(), UpdateOutcome::Unknown),
        ),
        ("UpdateRestart", reads_as(unseen(), UpdateRestart::Unknown)),
        (
            "UpdateRestarting",
            reads_as(unseen_kind(), UpdateRestarting::Unknown),
        ),
        ("UsageProvider", reads_as(unseen(), UsageProvider::Unknown)),
        ("ValueSource", reads_as(unseen(), ValueSource::Unknown)),
        (
            "VouchRefusal",
            reads_as(unseen_kind(), VouchRefusal::Unknown),
        ),
        (
            "VouchedLinkOutcome",
            reads_as(unseen_kind(), VouchedLinkOutcome::Unknown),
        ),
        (
            "WorktreeContents",
            reads_as(unseen_kind(), WorktreeContents::Unknown),
        ),
        (
            "WorktreeDeleteOutcome",
            reads_as(unseen_kind(), WorktreeDeleteOutcome::Unknown),
        ),
        (
            "WorktreeDeletion",
            reads_as(unseen_kind(), WorktreeDeletion::Unknown),
        ),
        (
            "WorktreeHead",
            reads_as(unseen_kind(), WorktreeHead::Unknown),
        ),
        (
            "WorktreeInFolderLoss",
            reads_as(unseen_kind(), WorktreeInFolderLoss::Unknown),
        ),
        (
            "WorktreeInFolderRefusal",
            reads_as(unseen_kind(), WorktreeInFolderRefusal::Unknown),
        ),
        (
            "WorktreeInFolderVerdict",
            reads_as(unseen_kind(), WorktreeInFolderVerdict::Unknown),
        ),
        (
            "WorktreeLoss",
            reads_as(unseen_kind(), WorktreeLoss::Unknown),
        ),
        (
            "WorktreeRefusal",
            reads_as(unseen_kind(), WorktreeRefusal::Unknown),
        ),
        (
            "WorktreeVerdict",
            reads_as(unseen_kind(), WorktreeVerdict::Unknown),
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
    assert!(
        cases.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "list each case at its enum's name, so two changes that each add one merge cleanly"
    );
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
