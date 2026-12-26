//! The `Target` domain: browser contexts, tabs and the sessions attached to
//! them.

use super::{BrowserContextId, Command, Empty, EventKind, FrameId, SessionId, TargetId};
use serde::{Deserialize, Serialize};

/// `Target.createBrowserContext`: a new isolated context, like an incognito
/// profile. Nothing it stores outlives it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CreateBrowserContext {}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedBrowserContext {
    pub browser_context_id: BrowserContextId,
}

impl Command for CreateBrowserContext {
    const METHOD: &'static str = "Target.createBrowserContext";
    type Response = CreatedBrowserContext;
}

/// `Target.disposeBrowserContext`: closes the context's targets and drops
/// its storage.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisposeBrowserContext {
    pub browser_context_id: BrowserContextId,
}

impl Command for DisposeBrowserContext {
    const METHOD: &'static str = "Target.disposeBrowserContext";
    type Response = Empty;
}

/// `Target.createTarget`: opens a tab at `url`, in the default context when
/// `browser_context_id` is `None`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTarget {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub browser_context_id: Option<BrowserContextId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedTarget {
    pub target_id: TargetId,
}

impl Command for CreateTarget {
    const METHOD: &'static str = "Target.createTarget";
    type Response = CreatedTarget;
}

/// `Target.attachToTarget`, always in flattened mode, so the session's
/// commands and events share the connection, which routes them by session.
/// [`Connection::attach`](crate::Connection::attach) sends it.
#[derive(Debug, Clone)]
pub struct AttachToTarget {
    pub target_id: TargetId,
}

impl Serialize for AttachToTarget {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut params = serializer.serialize_struct("AttachToTarget", 2)?;
        params.serialize_field("targetId", &self.target_id)?;
        params.serialize_field("flatten", &true)?;
        params.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attached {
    pub session_id: SessionId,
}

impl Command for AttachToTarget {
    const METHOD: &'static str = "Target.attachToTarget";
    type Response = Attached;
}

/// `Target.attachToBrowserTarget`: another session of the browser itself, with
/// settings and events of its own.
#[derive(Debug, Clone, Serialize)]
pub struct AttachToBrowserTarget {}

impl Command for AttachToBrowserTarget {
    const METHOD: &'static str = "Target.attachToBrowserTarget";
    type Response = Attached;
}

/// `Target.detachFromTarget`: ends an attached session, and what it
/// started there, such as a screencast. The target stays open.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetachFromTarget {
    pub session_id: SessionId,
}

impl Command for DetachFromTarget {
    const METHOD: &'static str = "Target.detachFromTarget";
    type Response = Empty;
}

/// `Target.closeTarget`: closes a tab.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseTarget {
    pub target_id: TargetId,
}

impl Command for CloseTarget {
    const METHOD: &'static str = "Target.closeTarget";
    type Response = Empty;
}

/// `Target.getTargetInfo`: a target's current title and URL.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GetTargetInfo {
    pub target_id: TargetId,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfoResult {
    pub target_info: TargetInfo,
}

impl Command for GetTargetInfo {
    const METHOD: &'static str = "Target.getTargetInfo";
    type Response = TargetInfoResult;
}

/// `Target.getTargets`: every target the browser has, in every context.
#[derive(Debug, Clone, Serialize)]
pub struct GetTargets {}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Targets {
    pub target_infos: Vec<TargetInfo>,
}

impl Command for GetTargets {
    const METHOD: &'static str = "Target.getTargets";
    type Response = Targets;
}

/// `Target.setAutoAttach`: attach to each related target as it opens, and
/// pause it until its session lets it go: on the browser, each new tab, on a
/// tab, its cross-site frames and its workers.
#[derive(Debug, Clone)]
pub struct SetAutoAttach {
    /// The kinds of target to attach to; the browser's default when `None`.
    pub only: Option<&'static str>,
}

impl Serialize for SetAutoAttach {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut params = serializer.serialize_map(None)?;
        params.serialize_entry("autoAttach", &true)?;
        params.serialize_entry("waitForDebuggerOnStart", &true)?;
        params.serialize_entry("flatten", &true)?;
        if let Some(only) = self.only {
            params.serialize_entry("filter", &[serde_json::json!({ "type": only })])?;
        }
        params.end()
    }
}

impl Command for SetAutoAttach {
    const METHOD: &'static str = "Target.setAutoAttach";
    type Response = Empty;
}

/// `Target.attachedToTarget`: a session opened. It arrives before the
/// response to the attach that caused it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachedToTarget {
    pub session_id: SessionId,
    pub target_info: TargetInfo,
}

impl EventKind for AttachedToTarget {
    const METHOD: &'static str = "Target.attachedToTarget";
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfo {
    pub target_id: TargetId,
    /// `page`, `iframe`, `worker`, and so on.
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub url: String,
    pub browser_context_id: Option<BrowserContextId>,
    /// The frame around an `iframe`, whose target id is its frame's id.
    pub parent_frame_id: Option<FrameId>,
}

/// `Target.detachedFromTarget`: a session ended, for example because its tab
/// closed. The session's event stream ends with it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetachedFromTarget {
    pub session_id: SessionId,
}

impl EventKind for DetachedFromTarget {
    const METHOD: &'static str = "Target.detachedFromTarget";
}

/// `Target.setDiscoverTargets`: send [`TargetInfoChanged`] and the other
/// target events for every target, browser-wide.
#[derive(Debug, Clone, Serialize)]
pub struct SetDiscoverTargets {
    pub discover: bool,
}

impl Command for SetDiscoverTargets {
    const METHOD: &'static str = "Target.setDiscoverTargets";
    type Response = Empty;
}

/// `Target.targetCreated`: a target opened, such as a tab a page opened.
/// Sent only while `Target.setDiscoverTargets` is on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetCreated {
    pub target_info: TargetInfo,
}

impl EventKind for TargetCreated {
    const METHOD: &'static str = "Target.targetCreated";
}

/// `Target.targetInfoChanged`: a target's title or URL changed, as when
/// its page navigated or retitled itself. Sent only while
/// `Target.setDiscoverTargets` is on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInfoChanged {
    pub target_info: TargetInfo,
}

impl EventKind for TargetInfoChanged {
    const METHOD: &'static str = "Target.targetInfoChanged";
}

/// `Target.targetCrashed`: the renderer of a tab, or of a frame with one of its
/// own, died. The browser itself is still up. Comes right after
/// [`InspectorTargetCrashed`]. Sent only while `Target.setDiscoverTargets` is on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetCrashed {
    pub target_id: TargetId,
    pub status: String,
    pub error_code: i64,
}

impl EventKind for TargetCrashed {
    const METHOD: &'static str = "Target.targetCrashed";
}

/// `Inspector.targetCrashed`: the renderer of the session's target died. The
/// session stays, and the target gets another renderer once it loads a page.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InspectorTargetCrashed {}

impl EventKind for InspectorTargetCrashed {
    const METHOD: &'static str = "Inspector.targetCrashed";
}

/// `Inspector.targetReloadedAfterCrash`: the session's target has a renderer
/// again.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InspectorTargetReloadedAfterCrash {}

impl EventKind for InspectorTargetReloadedAfterCrash {
    const METHOD: &'static str = "Inspector.targetReloadedAfterCrash";
}
