//! Aggregate recorded requests in this home, not remaining quota or a bill.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const USAGE_HISTORY_READ: &str = "rho/usage/history/read";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct UsageHistoryReadParams {
    pub period: UsagePeriod,
}

impl UsageHistoryReadParams {
    pub fn new(period: UsagePeriod) -> Self {
        Self { period }
    }
}

/// Completed UTC hours or UTC dates ending with the last completed hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UsagePeriod {
    Hours24,
    Days7,
    Days30,
    Days90,
}

impl UsagePeriod {
    /// The shared bucket edges at `now_ms` (Unix milliseconds), or `None`
    /// if the start cannot be represented. At midnight the last date is yesterday.
    pub fn edges_ms(self, now_ms: i64) -> Option<Vec<i64>> {
        const HOUR: i64 = 3_600_000;
        const DAY: i64 = 24 * HOUR;
        let end = now_ms.checked_sub(now_ms.rem_euclid(HOUR))?;
        let (count, step) = match self {
            Self::Hours24 => (24, HOUR),
            Self::Days7 => (7, DAY),
            Self::Days30 => (30, DAY),
            Self::Days90 => (90, DAY),
        };
        let last = end.checked_sub(1)?.div_euclid(step);
        let start = (last + 1 - count).checked_mul(step)?;
        Some((0..count).map(|i| start + i * step).chain([end]).collect())
    }
}

/// Public built-in routes only. Custom and private routes share `Other`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum UsageProvider {
    Ollama,
    OllamaCloud,
    OpenAi,
    OpenAiCodex,
    Anthropic,
    Google,
    GithubCopilot,
    Xai,
    Moonshot,
    Poolside,
    OpenRouter,
    KimiCode,
    QwenTokenPlan,
    Meta,
    OpenCodeGo,
    OpenCode,
    MiniMax,
    TypeSafe,
    Mistral,
    Other,
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UsageHistoryReadResponse {
    /// Half-open edges in Unix milliseconds. Combine only identical grids.
    pub edges_ms: Vec<i64>,
    /// Across the entire period and all providers, not the sum of series counts.
    pub sessions: UsageSessions,
    /// One series per active group. Empty when there were no recorded requests.
    pub providers: Vec<UsageSeries>,
}

impl UsageHistoryReadResponse {
    pub fn empty(edges_ms: Vec<i64>) -> Self {
        Self {
            edges_ms,
            sessions: UsageSessions::default(),
            providers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UsageSeries {
    pub provider: UsageProvider,
    pub sessions: UsageSessions,
    /// One per interval, including empty intervals, oldest first.
    pub buckets: Vec<UsageBucket>,
}

impl UsageSeries {
    pub fn empty(provider: UsageProvider, bucket_count: usize) -> Self {
        Self {
            provider,
            sessions: UsageSessions::default(),
            buckets: vec![UsageBucket::default(); bucket_count],
        }
    }
}

/// Distinct known workspace/session pairs over the whole selection, including helpers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UsageSessions {
    pub distinct: u64,
    pub missing_requests: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UsageBucket {
    pub requests: u64,
    /// Recorded total or the sum of available parts, never both.
    pub total: UsageTokens,
    /// Uncached input only.
    pub input: UsageTokens,
    pub output: UsageTokens,
    pub cache_read: UsageTokens,
    pub cache_write: UsageTokens,
    pub cost: UsageCost,
}

/// Known subtotal and number of attempts without this measure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UsageTokens {
    pub tokens: u64,
    pub missing_requests: u64,
}

/// The four request counts partition the bucket. Estimates use cached API rates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct UsageCost {
    pub reported_usd_micros: u64,
    pub estimated_usd_micros: u64,
    pub reported_requests: u64,
    pub estimated_requests: u64,
    /// Estimates missing component counts or applicable rates.
    pub incomplete_estimates: u64,
    /// Estimates using another route's price. May overlap incomplete estimates.
    pub borrowed_estimates: u64,
    pub local_requests: u64,
    pub unpriced_requests: u64,
}
