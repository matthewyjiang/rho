//! Asks a `.star` file's functions something and reads what they return.
//!
//! - [`declaration`]: what a file says about itself, read without running it.
//! - [`json`]: JSON in and out of a script, within its limits.
//! - [`Script`]: a loaded file, whose functions take and return JSON.
//!
//! A caller decides what a call may use ([`Question`]): its time, its limits
//! and how it runs programs. A script reaches nothing else.

pub mod declaration;
mod functions;
pub mod json;
mod limits;

use std::{
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use futures_util::future::BoxFuture;
use rho_sdk::CancellationToken;
use starlark::{
    environment::{FrozenModule, Globals, GlobalsBuilder, Module},
    eval::Evaluator,
    syntax::Dialect,
};

use functions::Call;
pub use limits::EngineLimits;
pub use starlark::syntax::AstModule;

static GLOBALS: LazyLock<Globals> = LazyLock::new(|| {
    GlobalsBuilder::standard()
        .with(functions::asked)
        .with(functions::json_api)
        .build()
});

/// How long a file's own statements may run.
const LOAD_DEADLINE: Duration = Duration::from_secs(2);

/// What a program a script ran printed.
pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// Runs the program and arguments a script asks for. It checks that the
/// script may run that program, and filters what it may not see.
pub type Runner = Arc<dyn Fn(Vec<String>) -> BoxFuture<'static, anyhow::Result<Ran>> + Send + Sync>;

/// One question for a [`Script`].
#[non_exhaustive]
pub struct Question {
    /// The function that answers it.
    pub function: &'static str,
    /// Its argument.
    pub input: serde_json::Value,
    pub limits: EngineLimits,
    pub deadline: Duration,
    pub runner: Runner,
}

impl Question {
    /// A question with the default [`EngineLimits`].
    pub fn new(
        function: &'static str,
        input: serde_json::Value,
        deadline: Duration,
        runner: Runner,
    ) -> Self {
        Self {
            function,
            input,
            limits: EngineLimits::default(),
            deadline,
            runner,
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
    /// The call ran past its [`Question::deadline`].
    TimedOut,
    /// The [`Runner`]'s own error, or what is wrong with the script.
    Broken(anyhow::Error),
}

pub fn parse(name: &str, source: String) -> Result<AstModule> {
    AstModule::parse(name, source, &Dialect::Standard).map_err(|error| anyhow::anyhow!("{error}"))
}

/// A file whose own statements ran. Calls share nothing they could change.
pub struct Script(FrozenModule);

impl Script {
    /// Runs the file's own statements, which can't run programs.
    pub fn load(ast: AstModule) -> Result<Self> {
        Self::load_with(ast, &GLOBALS)
    }

    /// [`Self::load`] for a kind of script with functions of its own.
    pub fn load_with(ast: AstModule, globals: &Globals) -> Result<Self> {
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

    pub fn module(&self) -> &FrozenModule {
        &self.0
    }

    /// The JSON text of what the question's function returns. Dropping the
    /// future stops the script and the program it waits for.
    pub async fn ask(self: Arc<Self>, question: Question) -> Result<String, Unanswered> {
        let deadline = question.deadline;
        let cancelled = CancellationToken::new();
        let _stop = CancelOnDrop(cancelled.clone());
        let answer = tokio::task::spawn_blocking(move || self.answer(question, cancelled));
        match tokio::time::timeout(deadline, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(panicked)) => Err(Unanswered::Broken(panicked.into())),
            Err(_) => Err(Unanswered::TimedOut),
        }
    }

    fn answer(
        &self,
        question: Question,
        cancelled: CancellationToken,
    ) -> Result<String, Unanswered> {
        let call = Call::new(question.runner, cancelled);
        let answer = Module::with_temp_heap(|module| {
            let limits = &question.limits;
            let function = self.0.get(question.function)?;
            let mut eval = Evaluator::new(&module);
            limits.apply(&mut eval)?;
            eval.extra = Some(&call);
            eval.set_check_cancelled(Box::new(|| call.cancelled.is_cancelled()));
            let heap = module.heap();
            let input = heap.alloc(question.input);
            let value = eval
                .eval_function(heap.access_owned_frozen_value(&function), &[input], &[])
                .map_err(|error| anyhow::anyhow!("{error}"))?;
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
