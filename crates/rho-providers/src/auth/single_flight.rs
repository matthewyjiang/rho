//! One run at a time of something every caller waits on, such as a program
//! that prints a credential: callers that ask while it runs join that run
//! and get its result, success or failure, instead of starting their own.

use std::sync::{Arc, Mutex, PoisonError};

use futures_util::{
    future::{BoxFuture, Shared, WeakShared},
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
/// every caller waiting on it stops waiting, unless it was made with
/// [`Self::stopping_when_unwaited`]. A failure is kept only by the callers
/// that waited for it: the next caller after it starts a new run.
pub struct SingleFlight<T> {
    state: Arc<Mutex<State<T>>>,
    unwaited: Unwaited,
}

/// What becomes of a run once no caller waits for it.
#[derive(Clone, Copy)]
enum Unwaited {
    Finishes,
    Stops,
}

struct State<T> {
    kept: Option<Arc<T>>,
    running: Option<Running<T>>,
}

/// The run in flight, as the state holds it.
enum Running<T> {
    Task(Flight<T>),
    /// Held by its callers alone, so it is dropped with the last of them.
    Callers(WeakShared<BoxFuture<'static, Flown<T>>>),
}

impl<T> Running<T> {
    fn flight(&self) -> Option<Flight<T>> {
        match self {
            Self::Task(flight) => Some(flight.clone()),
            Self::Callers(flight) => flight.upgrade(),
        }
    }
}

impl<T> Default for SingleFlight<T> {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                kept: None,
                running: None,
            })),
            unwaited: Unwaited::Finishes,
        }
    }
}

impl<T: Send + Sync + 'static> SingleFlight<T> {
    /// One whose run is dropped, and so stopped, once every caller waiting
    /// on it stopped waiting: for a run that a cancel should end.
    pub fn stopping_when_unwaited() -> Self {
        Self {
            unwaited: Unwaited::Stops,
            ..Self::default()
        }
    }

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
            match state.running.as_ref().and_then(Running::flight) {
                Some(flight) => flight,
                None => {
                    let flight = self.start(run());
                    state.running = match self.unwaited {
                        Unwaited::Finishes => Some(Running::Task(flight.clone())),
                        Unwaited::Stops => flight.downgrade().map(Running::Callers),
                    };
                    flight
                }
            }
        };
        flight.await
    }

    /// Forgets the kept value, so the next caller starts a run.
    pub fn forget(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kept = None;
    }

    /// Starts `run`, which records its own end: the lock is held by the
    /// caller until the flight is in place, so a task can't clear it first.
    fn start(&self, run: BoxFuture<'static, Result<T, String>>) -> Flight<T> {
        let state = Arc::clone(&self.state);
        let run = async move {
            let flown: Flown<T> = run.await.map(Arc::new).map_err(Arc::from);
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            state.running = None;
            if let Ok(value) = &flown {
                state.kept = Some(Arc::clone(value));
            }
            flown
        };
        match self.unwaited {
            Unwaited::Finishes => {
                let task = tokio::spawn(run);
                async move {
                    task.await
                        .unwrap_or_else(|_| Err(Arc::from("it was stopped before it finished")))
                }
                .boxed()
                .shared()
            }
            Unwaited::Stops => run.boxed().shared(),
        }
    }
}

#[cfg(test)]
#[path = "single_flight_tests.rs"]
mod tests;
