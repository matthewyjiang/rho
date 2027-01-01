//! Actions by name, with JSON in and out, for front ends that expose them
//! as tools: each action's description and input schema, and how their
//! arguments parse.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::caller_context::Access;

pub mod params;

use params::{
    AnswerParams, InvalidArguments, ListParams, NamedSessionParams, NewParams, PromptParams,
    ReadParams, SteerParams, WaitParams,
};

/// One session-control action. Each maps one to one onto the protocol:
/// `rho/job/list`, an attach's replay, `rho/session/new` and `prompt`,
/// `steer`, `cancel`, an attach followed until the turn ends, and
/// `rho/session/answer_question`, or for an agent outside any session
/// `rho/session/answer_question_by_agent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    List,
    Read,
    New,
    Prompt,
    Steer,
    Cancel,
    Done,
    Wait,
    /// Answer a question a session asks: a calling session one a session
    /// it started asks, and an agent outside any session one of any session
    /// its grant reaches.
    Answer,
}

impl Action {
    /// Every action, in the order adapters present them.
    pub const ALL: [Self; 9] = [
        Self::List,
        Self::Read,
        Self::New,
        Self::Prompt,
        Self::Steer,
        Self::Cancel,
        Self::Done,
        Self::Wait,
        Self::Answer,
    ];

    /// The action's name, as adapters expose it.
    pub fn name(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Read => "read",
            Self::New => "new",
            Self::Prompt => "prompt",
            Self::Steer => "steer",
            Self::Cancel => "cancel",
            Self::Done => "done",
            Self::Wait => "wait",
            Self::Answer => "answer",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.name() == name)
    }

    /// The access the action needs: watching, or acting on a session.
    pub fn needs(self) -> Access {
        match self {
            Self::List | Self::Read | Self::Wait => Access::Read,
            Self::New | Self::Prompt | Self::Steer | Self::Cancel | Self::Done | Self::Answer => {
                Access::Write
            }
        }
    }

    /// What the action does, for the model choosing a tool.
    pub fn description(self) -> &'static str {
        match self {
            Self::List => {
                "List the rho daemon's sessions, most recently changed first, with each one's \
                 workspace, state (idle, running, waiting_for_input, completed, failed, \
                 cancelled, timed_out, interrupted), who opened it (`opened_by`: a person, as \
                 from the TUI, or an agent), and its title once it has one."
            }
            Self::Read => {
                "Read a rho session's transcript as text, a window of characters at a time, \
                 its turn in progress included. Pass `next_start` back as `start` to page on."
            }
            Self::New => {
                "Start a rho session in a workspace, or a `lead` in a folder of its own, and \
                 send it its first prompt. Returns the \
                 session id once the turn starts; call `wait` to follow the turn."
            }
            Self::Prompt => {
                "Send a rho session a message. `turn: queued` means accepted, not read. \
                 Don't resend it. A linked prompt waits for a start or joins a running turn. Older daemons return `started` or `joined`. At the session \
                 limit a message can still join a running turn."
            }
            Self::Steer => {
                "Send input to a rho session's running turn, which it reads at its next model \
                 request, or fail when no turn takes it."
            }
            Self::Done => "Mark an inactive session you started or one under it as done.",
            Self::Cancel => "Cancel a rho session's turn in progress.",
            Self::Wait => {
                "Wait, up to `timeout_secs`, for a rho session to settle, with no turn running \
                 and none rho will start for its background work, or to stop for a person's \
                 input, a subagent's question included. Returns its state, how its last turn \
                 ended with its final answer when it did, and a `cursor`; while `done` is false, \
                 call again with the cursor. `inputs` lists what it waits on, each with its \
                 `id`. Answer a question with `answer`; approvals and plan approvals can only \
                 be answered by a person in rho."
            }
            // `rho mcp serve`'s; the native `sessions` tool describes its own.
            Self::Answer => {
                "Answer a question a rho session waits on: a `question` in the `inputs` `wait` \
                 returned, by its `id` as `request`. Give `answers` by question id, or \
                 `decline: true`. For a session a person opened, answer only with what they \
                 chose. Approvals and plan approvals can only be answered by a person in rho. \
                 The first answer wins: a question already answered, timed out, or withdrawn is \
                 refused."
            }
        }
    }

    /// The JSON Schema of the action's arguments.
    pub fn input_schema(self) -> Map<String, Value> {
        match self {
            Self::List => schema_of::<ListParams>(),
            Self::Read => schema_of::<ReadParams>(),
            Self::New => schema_of::<NewParams>(),
            Self::Prompt => schema_of::<PromptParams>(),
            Self::Steer => schema_of::<SteerParams>(),
            Self::Cancel | Self::Done => schema_of::<NamedSessionParams>(),
            Self::Wait => schema_of::<WaitParams>(),
            Self::Answer => schema_of::<AnswerParams>(),
        }
    }

    /// Refuses `arguments` the action's params do not take, with the error
    /// the core gives them, and runs nothing: for a hub to check a call as
    /// a local session would before it forwards it.
    pub fn check_arguments(self, arguments: &Map<String, Value>) -> Result<(), InvalidArguments> {
        fn parse<T: DeserializeOwned>(
            action: Action,
            arguments: &Map<String, Value>,
        ) -> Result<(), InvalidArguments> {
            parse_arguments::<T>(action.name(), arguments.clone()).map(drop)
        }
        match self {
            Self::List => parse::<ListParams>(self, arguments),
            Self::Read => parse::<ReadParams>(self, arguments),
            Self::New => parse::<NewParams>(self, arguments),
            Self::Prompt => parse::<PromptParams>(self, arguments),
            Self::Steer => parse::<SteerParams>(self, arguments),
            Self::Cancel | Self::Done => parse::<NamedSessionParams>(self, arguments),
            Self::Wait => parse::<WaitParams>(self, arguments),
            Self::Answer => parse::<AnswerParams>(self, arguments),
        }
    }
}

/// The JSON Schema of `T`, as a tool's input schema.
pub fn schema_of<T: JsonSchema>() -> Map<String, Value> {
    match serde_json::to_value(schemars::schema_for!(T)) {
        Ok(Value::Object(schema)) => schema,
        _ => unreachable!("a derived schema is a JSON object"),
    }
}

/// Tool `tool`'s `arguments` as its params `T`.
pub fn parse_arguments<T: DeserializeOwned>(
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<T, InvalidArguments> {
    serde_json::from_value(Value::Object(arguments))
        .map_err(|error| InvalidArguments(format!("invalid `{tool}` arguments: {error}")))
}

/// What a call did.
pub struct Ran {
    /// Its result, as JSON.
    pub result: Value,
    pub news: News,
}

/// What the calling session hears of the turn its call started or joined,
/// without asking (see `app::peer_sessions`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// The call has no turn to tell of, or its caller is told of none here.
    None,
    /// It started a turn, which tells of its end and its questions.
    Started,
    /// It joined a turn, which tells of its end.
    Joined,
    /// It joined a turn, which does not tell of its end on this call's
    /// account.
    JoinedUntold,
}
