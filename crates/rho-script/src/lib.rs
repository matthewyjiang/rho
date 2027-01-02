//! Asks a `.star` file's functions something and reads what they return.
//!
//! - [`read`]: what a file says about itself, without running it. [`language`]
//!   describes everything it can say.
//! - [`json`]: JSON in and out of a script, within its limits.
//! - [`Script`]: a loaded file, whose functions take and return JSON.
//!
//! A caller decides what a call may use ([`Question`]): its time, its limits
//! and how it runs programs. A script reaches nothing else.

pub mod declaration;
mod functions;
pub mod json;
pub mod language;
mod limits;
mod reader;
pub mod reference;
mod things;

use std::{
    any::Any,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use futures_util::future::BoxFuture;
use rho_sdk::CancellationToken;
use serde_json::{Map, Value as Json};
use starlark::{
    environment::{FrozenModule, GlobalsBuilder, Module},
    eval::Evaluator,
    syntax::Dialect,
    values::{structs::AllocStruct, Heap, Value},
};

pub use functions::{command, provider, state, Log};
pub use limits::EngineLimits;
pub use reader::{declared, read};
pub use starlark::{environment::Globals, syntax::AstModule};
pub use things::{Call, Function};

static GLOBALS: LazyLock<Globals> = LazyLock::new(|| globals(functions::asked));

/// What a kind of script can use: Starlark's own functions, `run` and `json`,
/// the fixed choices of [`language`], and what `kind` adds.
pub fn globals(kind: impl FnOnce(&mut GlobalsBuilder)) -> Globals {
    GlobalsBuilder::standard()
        .with(functions::shared)
        .with(functions::json_api)
        .with(|builder| language::CHOICES.iter().for_each(|it| it.add_to(builder)))
        .with(kind)
        .build()
}

/// How long a file's own statements may run.
const LOAD_DEADLINE: Duration = Duration::from_secs(2);

/// A program a script wants to run.
#[non_exhaustive]
pub struct Run {
    /// The program and its arguments.
    pub argv: Vec<String>,
    /// How long it may take. The engine stops it then.
    pub timeout: Option<Duration>,
    /// What it reads on its standard input, which ends there. It can be what
    /// someone wrote, so it belongs in no error and no log.
    pub stdin: Option<String>,
}

/// What a program a script ran printed.
pub struct Ran {
    pub code: i32,
    pub out: String,
    /// Its standard error, if the script may see that.
    pub err: Option<String>,
}

/// Runs the program a script asks for. It checks that the script may run that
/// one, and filters what it may not see. Dropping the future must stop it.
pub type Runner = Arc<dyn Fn(Run) -> BoxFuture<'static, anyhow::Result<Ran>> + Send + Sync>;

/// What a function gets for one of its parameters.
pub enum Argument {
    /// As JSON: `ask["number"]`.
    Data(Json),
    /// Its fields by name: `cmd.text`.
    Fields(Vec<(&'static str, Argument)>),
    /// Like [`Self::Fields`], whose names the file chose:
    /// `cmd.settings.show_note`.
    Named(Map<String, Json>),
}

impl Argument {
    fn alloc<'v>(self, heap: Heap<'v>) -> Value<'v> {
        match self {
            Self::Data(data) => heap.alloc(data),
            Self::Named(fields) => heap.alloc(AllocStruct(fields)),
            Self::Fields(fields) => {
                let fields = fields.into_iter();
                let fields: Vec<_> = fields.map(|(name, it)| (name, it.alloc(heap))).collect();
                heap.alloc(AllocStruct(fields))
            }
        }
    }
}

/// One question for a [`Script`].
#[non_exhaustive]
pub struct Question {
    /// The function that answers it.
    pub function: &'static str,
    pub arguments: Vec<Argument>,
    pub limits: EngineLimits,
    pub runner: Runner,
    /// What the functions of this kind of script use, which [`state`] gives.
    pub state: Option<Arc<dyn Any + Send + Sync>>,
}

impl Question {
    /// A question with the default [`EngineLimits`].
    pub fn new(
        function: &'static str,
        arguments: impl Into<Vec<Argument>>,
        runner: Runner,
    ) -> Self {
        Self {
            function,
            arguments: arguments.into(),
            limits: EngineLimits::default(),
            runner,
            state: None,
        }
    }
}

/// How a script ends a call it can't answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// `signed_out(message)`
    SignedOut,
    /// `not_found(message)`
    NotFound,
    /// `failed(message)`
    Failed,
}

/// Why a script gave no answer.
#[derive(Debug)]
pub enum Unanswered {
    /// It said so, with a message for people.
    Said(End, String),
    /// The call ran past its deadline.
    TimedOut,
    /// The [`Runner`]'s own error, or what is wrong with the script.
    Broken(anyhow::Error),
}

pub fn parse(name: &str, source: String) -> Result<AstModule> {
    AstModule::parse(name, source, &Dialect::Standard).map_err(|error| anyhow::anyhow!("{error}"))
}

/// A file whose own statements ran, all but its `extension(...)`, which is only
/// read ([`declaration`]): it can name functions that the file defines after
/// it. Calls share nothing they could change.
pub struct Script(FrozenModule);

impl Script {
    /// Runs the file's own statements, which can't run programs.
    pub fn load(ast: AstModule) -> Result<Self> {
        Self::load_with(ast, &GLOBALS)
    }

    /// [`Self::load`] for a kind of script with functions of its own.
    pub fn load_with(ast: AstModule, globals: &Globals) -> Result<Self> {
        things::Choice::check(&language::CHOICES, &ast)?;
        let ast = declaration::without(ast)?;
        let until = Instant::now() + LOAD_DEADLINE;
        Module::with_temp_heap(|module| {
            {
                let mut eval = Evaluator::new(&module);
                EngineLimits::default().apply(&mut eval)?;
                eval.set_check_cancelled(Box::new(move || Instant::now() >= until));
                eval.eval_module(ast, globals)
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
            }
            module
                .freeze()
                .map_err(|error| anyhow::anyhow!("{error:?}"))
        })
        .map(Self)
    }

    /// Whether the file has this function.
    pub fn has(&self, function: &str) -> bool {
        self.0
            .get_option(function)
            .is_ok_and(|found| found.is_some())
    }

    /// The JSON text of what the question's function returns. Dropping the
    /// future stops the script and the program it waits for.
    pub async fn ask(
        self: Arc<Self>,
        question: Question,
        deadline: Duration,
    ) -> Result<String, Unanswered> {
        let cancelled = CancellationToken::new();
        let _stop = CancelOnDrop(cancelled.clone());
        let answer = tokio::task::spawn_blocking(move || self.answer(question, cancelled));
        match tokio::time::timeout(deadline, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(panicked)) => Err(Unanswered::Broken(panicked.into())),
            Err(_) => Err(Unanswered::TimedOut),
        }
    }

    /// [`Self::ask`] on a thread that may wait, until `cancelled`. It needs a
    /// Tokio runtime to run programs.
    pub fn answer(
        &self,
        question: Question,
        cancelled: CancellationToken,
    ) -> Result<String, Unanswered> {
        let call =
            functions::Call::new(question.runner, question.state, &question.limits, cancelled);
        let answer = Module::with_temp_heap(|module| {
            let limits = &question.limits;
            let function = self.0.get(question.function)?;
            let mut eval = Evaluator::new(&module);
            limits.apply(&mut eval)?;
            eval.extra = Some(&call);
            eval.set_check_cancelled(Box::new(|| call.cancelled.is_cancelled()));
            let heap = module.heap();
            let arguments: Vec<_> = question
                .arguments
                .into_iter()
                .map(|argument| argument.alloc(heap))
                .collect();
            let value = eval
                .eval_function(heap.access_owned_frozen_value(&function), &arguments, &[])
                .map_err(|error| anyhow::anyhow!("{error}"))?;
            // The evaluator looks at the heap only now and then.
            let (limit, used) = (limits.max_heap_bytes, heap.peak_allocated_bytes());
            ensure!(
                used <= limit,
                "the script used {used} bytes of memory, over its {limit}"
            );
            json::to_json_text(value, limits.max_heap_bytes, /*filter*/ None)
                .with_context(|| format!("{} must return data", question.function))
        });
        // What ended the call, not where in the script it did.
        match call.into_ended() {
            Some(ended) => Err(ended),
            None => answer.map_err(Unanswered::Broken),
        }
    }
}

/// Dropping the future that waits for a blocking task doesn't stop the task.
pub struct CancelOnDrop(pub CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
