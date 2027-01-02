//! Calls the functions that a provider's file names, such as the one that reads
//! its limits. They only turn one answer into another: they run no programs and
//! never see a request.
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use anyhow::bail;
use rho_script::language::Function;
use serde::de::DeserializeOwned;
use serde_json::Value as Json;

static GLOBALS: LazyLock<rho_script::Globals> =
    LazyLock::new(|| rho_script::globals(rho_script::provider));

/// A tripwire, as for the functions of command extensions.
const DEADLINE: Duration = Duration::from_secs(2);

/// A function of a provider's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProviderFunction {
    pub(crate) name: &'static str,
    /// The file's name and text.
    pub(crate) file: (&'static str, &'static str),
}

impl ProviderFunction {
    pub(crate) fn new(function: &'static Function, file: (&'static str, &'static str)) -> Self {
        Self {
            name: &function.function,
            file,
        }
    }

    /// What it makes of a provider's `answer`. An error can quote the answer.
    pub(crate) async fn read<T: DeserializeOwned>(&self, answer: Json) -> anyhow::Result<T> {
        let (name, source) = self.file;
        let ast = rho_script::parse(name, source.to_owned())?;
        let script = Arc::new(rho_script::Script::load_with(ast, &GLOBALS)?);
        let question = rho_script::Question::new(
            self.name,
            [rho_script::Argument::Data(answer)],
            Arc::new(|_| Box::pin(async { bail!("a provider's file can't run programs") })),
        );
        match script.ask(question, DEADLINE).await {
            Ok(read) => Ok(serde_json::from_str(&read)?),
            Err(rho_script::Unanswered::Broken(error)) => Err(error),
            Err(other) => bail!("{}: {other:?}", self.name),
        }
    }
}
