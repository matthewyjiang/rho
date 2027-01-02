//! What a file with providers or tools can say. These types are the description: Rho
//! reads files into them, and the reference on the docs site is made of their
//! comments, which are for people who write extensions.
//!
//! A value of an enum is written as its serde name, `Format.ANTHROPIC`. A
//! struct is a call by its serde name, `api_key(env = "...")`.
#![deny(missing_docs)]
use std::{collections::BTreeMap, sync::LazyLock};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::things::{Call, Choice, Function, Thing};

/// The calls that `extension()` can hold, itself included.
pub(crate) static THINGS: LazyLock<Vec<Thing>> = LazyLock::new(|| {
    vec![
        Thing::of::<Extension>(),
        Thing::of::<Provider>(),
        Thing::of::<Prices>(),
        Thing::of::<ApiKey>(),
        Thing::of::<BrowserKey>(),
        Thing::of::<Account>(),
        Thing::of::<Level>().first("level"),
        Thing::of::<Effort>(),
        Thing::of::<ListedThinking>(),
        Thing::of::<Limits>(),
        Thing::of::<Tool>(),
        Thing::of::<Text>().first("description"),
        Thing::of::<Number>().first("description"),
        Thing::of::<Boolean>().first("description"),
        Thing::of::<OneOf>().first("choices"),
    ]
});

/// The fixed choices.
pub(crate) static CHOICES: LazyLock<Vec<Choice>> = LazyLock::new(|| {
    vec![
        Choice::of::<Format>(),
        Choice::of::<ToolCalls>(),
        Choice::of::<ReasoningLevel>(),
        Choice::of::<EffortField>(),
        Choice::of::<PastThinking>(),
        Choice::of::<Access>(),
        Choice::of::<Loading>(),
    ]
});

/// Declares the extension at the top of every file and what it adds to Rho.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "extension", deny_unknown_fields)]
pub struct Extension {
    /// The name people see.
    pub name: String,
    /// The extension's version, such as `0.1.0`.
    pub version: String,
    /// The extension API version this file is written for: `experimental-1`.
    pub api: String,
    /// Short one-sentence summary of what the extension does.
    pub description: String,
    /// Programs this extension's functions may start with `run()`, by name.
    #[serde(default)]
    pub runs: Vec<String>,
    /// The model providers it adds.
    #[serde(default)]
    pub providers: Vec<Call<Provider>>,
    /// Tools this extension provides to the agent.
    #[serde(default)]
    pub tools: Vec<Call<Tool>>,
}

/// A tool the agent can call.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename = "tool", deny_unknown_fields)]
pub struct Tool {
    /// Tool name the model calls: lowercase letters, digits and `_`, starting with a letter.
    pub name: String,
    /// Tells the model what the tool does and when to use it.
    pub description: String,
    /// Dictionary of named arguments the model passes to the tool.
    #[serde(default)]
    pub arguments: BTreeMap<String, Input>,
    /// Function called with `call` that returns the result; strings go to the model as text, other values as JSON.
    pub run: Function,
    /// What the tool can change, determining whether Rho asks before running it.
    #[serde(default)]
    pub access: Access,
    /// Whether the model sees the tool in every request or discovers it on demand.
    #[serde(default)]
    pub loading: Loading,
}

/// What a tool can change, including through any programs it starts.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum Access {
    /// Changes nothing; runs without asking, including in Plan mode.
    #[serde(rename = "Access.READ")]
    Read,
    /// Reads from the network and changes nothing; runs without asking, including in Plan mode.
    #[serde(rename = "Access.NETWORK")]
    Network,
    /// Can make changes; follows the permission mode like a shell command and is refused in Plan mode.
    #[default]
    #[serde(rename = "Access.WRITE")]
    Write,
}

/// When the model receives a tool's description.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum Loading {
    /// Included in every request (uses tokens on each turn).
    #[serde(rename = "Loading.ALWAYS")]
    Always,
    /// Loaded only when the model searches for it with `tool_search`.
    #[default]
    #[serde(rename = "Loading.ON_DEMAND")]
    OnDemand,
}

/// One argument of a tool.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    /// Text.
    Text(Text),
    /// A whole number.
    Number(Number),
    /// `True` or `False`.
    Boolean(Boolean),
    /// One of fixed texts.
    Choice(OneOf),
}

/// String argument.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename = "text", deny_unknown_fields)]
pub struct Text {
    /// Tells the model what to pass.
    pub description: String,
    /// Value used when the model omits the argument; omit to make the argument required, or pass `None` for an optional argument with no default value.
    #[serde(default, deserialize_with = "given")]
    pub default: Option<Option<String>>,
}

/// Whole number argument.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename = "number", deny_unknown_fields)]
pub struct Number {
    /// Tells the model what to pass.
    pub description: String,
    /// Value used when the model omits the argument; omit to make the argument required, or pass `None` for an optional argument with no default value.
    #[serde(default, deserialize_with = "given")]
    pub default: Option<Option<i64>>,
}

/// Boolean argument (`True` or `False`).
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename = "boolean", deny_unknown_fields)]
pub struct Boolean {
    /// Tells the model what to pass.
    pub description: String,
    /// Value used when the model omits the argument; omit to make the argument required, or pass `None` for an optional argument with no default value.
    #[serde(default, deserialize_with = "given")]
    pub default: Option<Option<bool>>,
}

/// String argument restricted to a fixed list of values.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(rename = "choice", deny_unknown_fields)]
pub struct OneOf {
    /// Allowed string values the model can pass.
    pub choices: Vec<String>,
    /// Tells the model what to pass.
    pub description: String,
    /// Value used when the model omits the argument; omit to make the argument required, or pass `None` for an optional argument with no default value.
    #[serde(default, deserialize_with = "given")]
    pub default: Option<Option<String>>,
}

/// Tells `default = None` from no default.
fn given<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(value).map(Some)
}

/// A model provider with one base URL, model list, and pricing source.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "provider", deny_unknown_fields)]
pub struct Provider {
    /// Short identifier used in commands like `/model poolside/...`; saved sessions store it, so don't rename it later.
    pub id: String,
    /// Name people see; defaults to the extension's name.
    pub name: Option<String>,
    /// API request format the provider expects.
    pub format: Format,
    /// Set to `True` when models use different API formats; Rho checks models.dev per model and falls back to `format`.
    #[serde(default)]
    pub formats_by_model: bool,
    /// Base URL for API requests.
    pub url: String,
    /// Provider name on models.dev used to look up prices, context limits, and reasoning levels.
    pub catalog: String,
    /// Pricing taken from another provider, for plans that don't list prices of their own.
    pub prices: Option<Call<Prices>>,
    /// Prefix added to model names in API requests and stripped everywhere else.
    pub model_prefix: Option<String>,
    /// Set to `True` when model IDs include a vendor prefix like `maker/model`, as on OpenRouter.
    #[serde(default)]
    pub models_by_maker: bool,
    /// Set to `True` to leave out models that models.dev lists as free.
    #[serde(default)]
    pub skip_free_models: bool,
    /// Model ID selected by default.
    pub default_model: Option<String>,
    /// Supported sign-in methods for this provider.
    pub logins: Vec<Login>,
    /// Another provider's ID whose `/login` entry also includes these sign-in methods.
    pub login_entry: Option<String>,
    /// Supported reasoning levels and the extra request fields each sends; omit to use levels from models.dev.
    pub thinking: Option<Vec<Call<Level>>>,
    /// Where to place the reasoning level in requests when levels come from models.dev.
    pub effort: Option<Call<Effort>>,
    /// Use when the provider's own model list reports each model's reasoning capabilities (as Anthropic's does) instead of models.dev.
    pub listed_thinking: Option<Call<ListedThinking>>,
    /// Where requests include reasoning from earlier assistant messages.
    #[serde(default)]
    pub past_thinking: PastThinking,
    /// Whether the provider always sends complete tool-call fields or needs Rho to fill missing ones.
    #[serde(default)]
    pub tool_calls: ToolCalls,
    /// Request header that carries an ID for the conversation, for providers that use it for routing and caching.
    pub session_header: Option<String>,
    /// Maximum state size to send for `Format.SYSTEM_ONE`, measured in Rho's estimated tokens.
    pub max_state_tokens: Option<u64>,
    /// Endpoint and parser for showing plan usage in `/limits`.
    pub limits: Option<Call<Limits>>,
    /// URL paths under `url` that accept gzip-compressed request bodies.
    #[serde(default)]
    pub gzip: Vec<String>,
    /// How many seconds the provider keeps a cached prompt after its last use.
    pub prompt_cache_seconds: Option<u32>,
}

/// API wire format used for provider requests.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum Format {
    /// OpenAI Chat Completions API, supported by most providers.
    #[serde(rename = "Format.CHAT_COMPLETIONS")]
    ChatCompletions,
    /// Anthropic Messages API.
    #[serde(rename = "Format.ANTHROPIC")]
    Anthropic,
    /// TypeSafe's System One API, for models that pick from given options instead of writing text, such as Jev.
    #[serde(rename = "Format.SYSTEM_ONE")]
    SystemOne,
}

/// How strictly Rho validates tool calls returned by the provider.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum ToolCalls {
    /// Expects every tool call to include both an ID and arguments.
    #[default]
    #[serde(rename = "ToolCalls.STRICT")]
    Strict,
    /// Allows missing tool-call IDs or arguments and fills in defaults.
    #[serde(rename = "ToolCalls.LENIENT")]
    Lenient,
}

/// Borrows model pricing from another provider on models.dev.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "prices", deny_unknown_fields)]
pub struct Prices {
    /// The provider's name on models.dev.
    pub catalog: String,
    /// Prefix that the pricing catalog puts in front of the same model names.
    #[serde(default)]
    pub prefix: String,
}

/// One reasoning level and any extra request fields it sends.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "level", deny_unknown_fields)]
pub struct Level {
    /// The reasoning level.
    pub level: ReasoningLevel,
    /// Extra JSON fields merged into the request body for this level.
    #[serde(default)]
    pub request: Map<String, Json>,
}

/// How much reasoning effort a model uses.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum ReasoningLevel {
    /// Reasoning turned off.
    #[serde(rename = "ReasoningLevel.OFF")]
    Off,
    /// Minimal reasoning effort.
    #[serde(rename = "ReasoningLevel.MINIMAL")]
    Minimal,
    /// Low reasoning effort.
    #[serde(rename = "ReasoningLevel.LOW")]
    Low,
    /// Medium reasoning effort.
    #[serde(rename = "ReasoningLevel.MEDIUM")]
    Medium,
    /// High reasoning effort.
    #[serde(rename = "ReasoningLevel.HIGH")]
    High,
    /// Extra-high reasoning effort.
    #[serde(rename = "ReasoningLevel.XHIGH")]
    Xhigh,
    /// Maximum reasoning effort the model supports.
    #[serde(rename = "ReasoningLevel.MAX")]
    Max,
}

impl From<ReasoningLevel> for rho_sdk::ReasoningLevel {
    fn from(level: ReasoningLevel) -> Self {
        match level {
            ReasoningLevel::Off => Self::Off,
            ReasoningLevel::Minimal => Self::Minimal,
            ReasoningLevel::Low => Self::Low,
            ReasoningLevel::Medium => Self::Medium,
            ReasoningLevel::High => Self::High,
            ReasoningLevel::Xhigh => Self::Xhigh,
            ReasoningLevel::Max => Self::Max,
        }
    }
}

/// How requests send the chosen reasoning level.
#[derive(Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename = "effort", deny_unknown_fields)]
pub struct Effort {
    /// Which `EffortField` holds the reasoning level in the request.
    pub field: EffortField,
    /// Set to `True` if all reasoning models accept `"none"` to turn reasoning off; otherwise `"none"` is sent only to models that list it.
    #[serde(default)]
    pub off_as_none: bool,
    /// Model IDs that receive the chosen reasoning level even when unlisted on models.dev; `"*"` matches all models.
    #[serde(default)]
    pub send_unknown: Vec<String>,
}

impl Effort {
    /// Whether `model` gets the chosen level while models.dev doesn't know it.
    pub fn sends_unknown(&self, model: &str) -> bool {
        let mut known = self.send_unknown.iter();
        known.any(|known| known == "*" || known == model)
    }
}

/// JSON field used to send the reasoning level.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum EffortField {
    /// Top-level `reasoning_effort` field, as in Chat Completions.
    #[serde(rename = "EffortField.REASONING_EFFORT")]
    ReasoningEffort,
    /// Nested `reasoning.effort` field, as on OpenRouter.
    #[serde(rename = "EffortField.REASONING_OBJECT")]
    ReasoningObject,
}

/// Where a request includes reasoning from earlier assistant messages.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq, Serialize)]
pub enum PastThinking {
    /// In the message's `reasoning_content` field.
    #[default]
    #[serde(rename = "PastThinking.REASONING_CONTENT")]
    ReasoningContent,
    /// In a `thinking` part at the start of the message's `content`, as on Mistral.
    #[serde(rename = "PastThinking.CONTENT")]
    Content,
}

/// A way to sign in.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Login {
    /// Sign in with a pasted or environment-variable API key.
    ApiKey(ApiKey),
    /// Sign in through a browser page that returns an API key to Rho.
    BrowserKey(BrowserKey),
    /// Sign in with an account by entering a short code on a web page.
    Account(Account),
}

/// Sign-in using an API key pasted by the user or read from an environment variable.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "api_key", deny_unknown_fields)]
pub struct ApiKey {
    /// Environment variable Rho can read the API key from instead.
    pub env: String,
    /// Label shown for the key; defaults to the extension's name plus "API key".
    pub label: Option<String>,
    /// Name of this sign-in method when a `/login` entry offers more than one; defaults to "API Key".
    pub method: Option<String>,
    /// Another provider's ID that accepts the same key, letting Rho reuse a key saved there.
    pub shared_with: Option<String>,
    /// URL where users can create or find an API key.
    pub page: Option<String>,
    /// Short prompt shown before `page`; defaults to "Get a key at".
    pub hint: Option<String>,
}

/// Browser sign-in flow that returns an API key to Rho.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "browser_key", deny_unknown_fields)]
pub struct BrowserKey {
    /// Environment variable Rho can read the API key from instead.
    pub env: String,
    /// URL of the browser sign-in page.
    pub authorize: String,
    /// URL Rho calls to exchange the browser callback for an API key.
    pub exchange: String,
}

/// Account sign-in where the user enters a short device code on a web page.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "account", deny_unknown_fields)]
pub struct Account {
    /// Identifier used by `/login` and saved credentials; don't change it later.
    pub id: String,
    /// Environment variable Rho can read an access token from instead.
    pub env: String,
    /// OAuth client ID issued by the provider.
    pub client_id: String,
    /// URL that starts sign-in and issues the short code.
    pub device: String,
    /// URL that issues and refreshes access tokens.
    pub token: String,
}

/// Reads reasoning capabilities from the provider's model list and fills in whether reasoning can be turned off when the list omits it.
///
/// Each entry matches that exact model ID and longer IDs that continue with `-` (for example, `claude-opus-5` matches `claude-opus-5-20260724` but not `claude-opus-50`). When more than one entry matches, the longest prefix wins.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename = "listed_thinking", deny_unknown_fields)]
pub struct ListedThinking {
    /// Model ID prefixes whose reasoning can be turned off when the provider's model list doesn't say.
    #[serde(default)]
    pub can_turn_off: Vec<String>,
    /// Model ID prefixes whose reasoning is always on when the provider's model list doesn't say.
    #[serde(default)]
    pub always_on: Vec<String>,
}

/// Endpoint and parser for reading remaining plan quota.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename = "limits", deny_unknown_fields)]
pub struct Limits {
    /// HTTPS URL to fetch usage from; Rho attaches the user's credentials automatically.
    pub url: String,
    /// Function that takes the parsed JSON response and returns a list of `bar()` entries (use `None` for a bar that couldn't be read).
    pub read: Function,
}

/// One usage bar shown in `/limits`.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(rename = "bar", deny_unknown_fields)]
pub struct Bar {
    /// Limit window length in seconds, or a label such as `"Weekly"`.
    pub window: BarWindow,
    /// Fraction of quota remaining, from `0` to `1`.
    pub left: f64,
    /// ISO 8601 timestamp when the limit resets, such as `"2027-01-02T03:04:05Z"`.
    pub resets: Option<String>,
    /// Optional short note shown beside the bar.
    pub note: Option<String>,
}

/// How a usage bar's window is described.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum BarWindow {
    /// Duration in seconds.
    Seconds(i64),
    /// A named period such as `"Weekly"`.
    Named(String),
}
