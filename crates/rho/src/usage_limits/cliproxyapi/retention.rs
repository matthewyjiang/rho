use std::sync::{Arc, Mutex};

use rho_protocol::{LimitsFailure, LimitsOrigin, LimitsSection};

use super::{reading, Activation, Audience, Problem, Reading};

#[derive(Default)]
pub(super) struct Retained(Mutex<Option<(Activation, Arc<Reading>)>>);

#[derive(Clone)]
pub(super) enum Refresh {
    Live(Arc<Reading>),
    Diagnostics(Arc<Reading>, LimitsFailure),
    Failed(Problem),
    Busy,
}

impl Retained {
    pub fn invalidate_unless(&self, current: Option<Activation>) {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref().is_some_and(|(key, _)| Some(*key) != current) {
            *last = None;
        }
    }

    pub fn complete(&self, active: Activation, result: Result<Reading, Problem>) -> Refresh {
        match result {
            Ok(reading) => {
                let reading = Arc::new(reading);
                if let Some(failure) = reading.failure() {
                    reading.warn_budgets();
                    return Refresh::Diagnostics(reading, failure);
                }
                *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some((active, reading.clone()));
                Refresh::Live(reading)
            }
            Err(problem) => {
                if matches!(problem, Problem::Denied | Problem::Credential) {
                    self.invalidate_unless(None);
                }
                Refresh::Failed(problem)
            }
        }
    }

    pub fn publish(&self, active: Activation, audience: Audience, row: &mut LimitsSection) {
        let cached = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((_, reading)) = cached.filter(|(key, _)| *key == active) {
            reading.publish(row, audience, LimitsOrigin::Cached);
        }
    }
}

impl Refresh {
    pub fn publish(
        self,
        last: &Retained,
        active: Activation,
        audience: Audience,
        row: &mut LimitsSection,
    ) {
        if !matches!(self, Self::Live(_)) {
            last.publish(active, audience, row);
        }
        match self {
            Self::Live(reading) => reading.publish(row, audience, LimitsOrigin::Live),
            Self::Diagnostics(reading, failure) => {
                if row.sample.is_none() {
                    reading.publish(row, audience, LimitsOrigin::Live);
                } else {
                    row.failure = Some(failure);
                }
            }
            Self::Failed(problem) => reading::failure(row, audience, problem),
            Self::Busy => row.failure = Some(LimitsFailure::Unavailable),
        }
    }
}
