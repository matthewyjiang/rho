//! One run at a time of something every caller waits on, such as a program
//! that prints a credential: callers that ask while it runs join that run
//! and get its result, success or failure, instead of starting their own.

use std::sync::{Arc, Mutex, PoisonError};

use futures_util::{
    future::{BoxFuture, Shared},
    FutureExt as _,
};

/// What a run ends with: the value, or why there is none, which every
/// caller that joined the run gets a copy of.
pub type Flown<T> = Result<Arc<T>, Arc<str>>;

/// The run in flight, which every caller that joins it polls.
type Flight<T> = Shared<BoxFuture<'static, Flown<T>>>;

/// Keeps the value a run last gave and the run in flight, if any.
///
/// A run is a task of its own, so it finishes and keeps its value even when
/// every caller waiting on it stops waiting. A failure is kept only by the
/// callers that waited for it: the next caller after it starts a new run.
pub struct SingleFlight<T> {
    state: Arc<Mutex<State<T>>>,
}

struct State<T> {
    kept: Option<Arc<T>>,
    running: Option<Flight<T>>,
}

impl<T> Default for SingleFlight<T> {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                kept: None,
                running: None,
            })),
        }
    }
}

impl<T: Send + Sync + 'static> SingleFlight<T> {
    /// The kept value while `keep` takes it; else the result of the run in
    /// flight, or of `run`, started now on the tokio runtime, when none is.
    pub async fn get(
        &self,
        keep: impl FnOnce(&Arc<T>) -> bool,
        run: impl FnOnce() -> BoxFuture<'static, Result<T, String>>,
    ) -> Flown<T> {
        let flight = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(kept) = state.kept.as_ref().filter(|kept| keep(kept)) {
                return Ok(Arc::clone(kept));
            }
            match &state.running {
                Some(flight) => flight.clone(),
                None => {
                    let flight = self.start(run());
                    state.running = Some(flight.clone());
                    flight
                }
            }
        };
        flight.await
    }

    /// Spawns `run`, which records its own end: the lock is held by the
    /// caller until the flight is in place, so the task can't clear it first.
    fn start(&self, run: BoxFuture<'static, Result<T, String>>) -> Flight<T> {
        let state = Arc::clone(&self.state);
        let task = tokio::spawn(async move {
            let flown: Flown<T> = run.await.map(Arc::new).map_err(Arc::from);
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.running = None;
            if let Ok(value) = &flown {
                state.kept = Some(Arc::clone(value));
            }
            flown
        });
        async move {
            task.await
                .unwrap_or_else(|_| Err(Arc::from("it was stopped before it finished")))
        }
        .boxed()
        .shared()
    }
}

#[cfg(test)]
#[path = "single_flight_tests.rs"]
mod tests;
