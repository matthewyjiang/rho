//! Provider quota, not token totals or spend. Paired frontends use `stored` scope.

use std::num::{NonZeroU8, NonZeroUsize};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Read the available sections without probing, or explicitly refresh one.
pub const LIMITS_READ: &str = "rho/limits/read";

/// Which credentials the daemon uses. Neither choice supplies a command environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LimitsScope {
    /// The credential view of this connection's latest `rho/model/list` request.
    Models,
    /// This machine's configured credential store, without environment overrides.
    Stored,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Stable within a source view. Match by equality, not by display label.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct LimitsSectionId(String);

impl LimitsSectionId {
    pub fn new(id: String) -> Self {
        Self(id)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LimitsReadParams {
    pub scope: LimitsScope,
    /// Absent for a passive snapshot. Refresh only on an explicit user action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<LimitsSectionId>,
    /// Include this machine's direct providers on a paired connection.
    /// Only send to a daemon advertising [`super::DaemonFeature::DeviceLimits`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_direct: bool,
}

impl LimitsReadParams {
    /// Ask for direct provider limits as well as the anonymous proxy monitor.
    pub fn with_direct_providers(mut self) -> Self {
        self.include_direct = true;
        self
    }

    pub fn snapshot(scope: LimitsScope) -> Self {
        Self {
            scope,
            refresh: None,
            include_direct: false,
        }
    }

    pub fn refresh(scope: LimitsScope, id: LimitsSectionId) -> Self {
        Self {
            scope,
            refresh: Some(id),
            include_direct: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LimitsReadResponse {
    /// Snapshot in display order, or just the requested section (none if disconnected).
    pub sections: Vec<LimitsSection>,
}

impl LimitsReadResponse {
    pub fn new(sections: Vec<LimitsSection>) -> Self {
        Self { sections }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LimitsSection {
    pub id: LimitsSectionId,
    pub label: String,
    pub refreshable: bool,
    /// Last useful reading. Missing is not the same as a successful empty reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<LimitsSample>,
    /// A failed update can still return an earlier sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<LimitsFailure>,
}

impl LimitsSection {
    pub fn new(id: LimitsSectionId, label: String) -> Self {
        Self {
            id,
            label,
            refreshable: false,
            sample: None,
            failure: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LimitsFailure {
    Unavailable,
    /// The installed provider CLI reported that it needs sign-in.
    SignedOut,
    /// The read itself was throttled, not a measure of remaining quota.
    RateLimited,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LimitsOrigin {
    Live,
    Cached,
    Observed,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LimitsSample {
    pub origin: LimitsOrigin,
    /// Unix seconds at the reading, never the time of a subsequent failure.
    pub at_unix: i64,
    /// Known incomplete data. An optional meter not offered by a plan isn't missing data.
    pub partial: bool,
    pub windows: Vec<LimitsWindow>,
}

impl LimitsSample {
    pub fn new(origin: LimitsOrigin, at_unix: i64, windows: Vec<LimitsWindow>) -> Self {
        Self {
            origin,
            at_unix,
            partial: false,
            windows,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LimitsWindow {
    pub label: String,
    /// Percentage left, from 0 to 100. Missing means unknown, not exhausted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_unix: Option<i64>,
    /// Time of this individual observation, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at_unix: Option<i64>,
    /// A safe status such as a warning or overage, never a provider diagnostic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Local CLIProxyAPI grouping hints. Absent on anonymous responses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<LimitsProxyWindow>,
}

impl LimitsWindow {
    pub fn new(label: String) -> Self {
        Self {
            label,
            remaining_percent: None,
            resets_at_unix: None,
            observed_at_unix: None,
            note: None,
            proxy: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct LimitsProxyWindow {
    pub provider: LimitsProxyProvider,
    /// One-based account ordinal within this section's sample only, not an ID.
    pub account: NonZeroUsize,
    /// Absent for diagnostics and windows without a comparable scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<LimitsProxyKind>,
    /// Estimated relative capacity within one provider and kind. Never assume a default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_weight: Option<NonZeroU8>,
}

impl LimitsProxyWindow {
    pub fn new(provider: LimitsProxyProvider, account: NonZeroUsize) -> Self {
        Self {
            provider,
            account,
            kind: None,
            estimated_weight: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LimitsProxyProvider {
    Claude,
    Codex,
    Mistral,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LimitsProxyKind {
    FiveHour,
    Weekly,
    WeeklyFable,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
