//! Asking a person at the terminal: Ctrl+C and the end of input are answers
//! here, so that the command can say how things stand before it ends.

use std::{
    future::Future,
    io::{self, IsTerminal as _, Write as _},
};

use rho_sessions::app::shutdown_signal::ShutdownSignals;

/// The person left: Ctrl+C, or no more input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("stopped")]
pub(super) struct PersonLeft;

/// One answer a question offers, as `[k]eep separate`.
pub(super) struct Choice<T> {
    key: String,
    rest: String,
    value: T,
}

impl<T> Choice<T> {
    /// The answer called `key` with `rest` after it, taken when the person
    /// types `key` or all of it.
    pub(super) fn new(key: impl ToString, rest: impl Into<String>, value: T) -> Self {
        Self {
            key: key.to_string(),
            rest: rest.into(),
            value,
        }
    }
}

/// The person at the terminal.
pub(super) struct Person {
    signals: ShutdownSignals,
}

impl Person {
    /// Whether there is a terminal to ask at.
    pub(super) fn can_answer() -> bool {
        rho_sessions::stdio::stdin_is_terminal() && io::stdout().is_terminal()
    }

    /// From here on, leaving ends the process only once the caller lets it.
    pub(super) fn attend() -> io::Result<Self> {
        Ok(Self {
            signals: ShutdownSignals::install()?,
        })
    }

    /// `work`, unless the person leaves first.
    pub(super) async fn unless_left<T>(
        &mut self,
        work: impl Future<Output = T>,
    ) -> Result<T, PersonLeft> {
        tokio::select! {
            done = work => Ok(done),
            _ = self.signals.recv() => Err(PersonLeft),
        }
    }

    /// Prints `question` and reads the answer, trimmed.
    pub(super) async fn ask(&mut self, question: &str) -> Result<String, PersonLeft> {
        // A closed terminal refuses writes, and `print!` panics on that: the
        // read below finds the person gone instead.
        let mut out = io::stdout();
        let _ = write!(out, "{question}").and_then(|()| out.flush());
        let (answered, answer) = tokio::sync::oneshot::channel();
        // A thread of its own rather than a blocking task: the runtime waits
        // for those as it shuts down, and this read may never end.
        std::thread::spawn(move || {
            let mut line = String::new();
            let read = io::stdin().read_line(&mut line).unwrap_or(0);
            let _ = answered.send((read > 0).then(|| line.trim().to_owned()));
        });
        let said = self.unless_left(answer).await.ok();
        let said = said.and_then(Result::ok).flatten();
        if said.is_none() {
            // The next line starts below the question.
            let _ = writeln!(out);
        }
        said.ok_or(PersonLeft)
    }

    /// Offers `choices`, one to a line, until the person takes one. Enter takes the last,
    /// which is the safe one.
    pub(super) async fn choose<T: Clone>(
        &mut self,
        choices: &[Choice<T>],
    ) -> Result<T, PersonLeft> {
        let last = choices.last().expect("a question offers something");
        let offered: Vec<_> = (choices.iter())
            .map(|choice| {
                let default = std::ptr::eq(choice, last);
                let key = match default {
                    true => choice.key.to_uppercase(),
                    false => choice.key.clone(),
                };
                format!("[{key}]{}", choice.rest)
            })
            .collect();
        let question = format!("  {}: ", offered.join("\n  "));
        loop {
            let said = self.ask(&question).await?.to_lowercase();
            let taken = choices.iter().find(|choice| {
                said == choice.key
                    || said == format!("{}{}", choice.key, choice.rest).to_lowercase()
            });
            match taken {
                Some(choice) => return Ok(choice.value.clone()),
                None if said.is_empty() => return Ok(last.value.clone()),
                None => println!("  type one of the letters in brackets, or press Enter"),
            }
        }
    }

    /// Whether the person says yes to `question`; Enter is no.
    pub(super) async fn agrees(&mut self, question: &str) -> Result<bool, PersonLeft> {
        let said = self.ask(&format!("{question} [y/N] ")).await?;
        Ok(said.eq_ignore_ascii_case("y") || said.eq_ignore_ascii_case("yes"))
    }
}
