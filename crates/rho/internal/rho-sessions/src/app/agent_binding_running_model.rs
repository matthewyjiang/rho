//! The model a session on another runtime runs on, for the runs it starts.

use std::sync::{Arc, RwLock};

use rho_other_agents::claude_runtime::models::DEFAULT_MODEL;

use super::{BoundRuntime, ReasoningLevel};

/// The model and effort a session on Claude Code or Antigravity runs on,
/// each the runtime's own default when `None`; agy's models carry their
/// effort. The agents it starts run on them too, unless they
/// name their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExternalModel {
    pub model: Option<String>,
    pub effort: Option<ReasoningLevel>,
}

impl ExternalModel {
    /// Runs `child`, on the session's runtime, on this model, unless it names
    /// one, and at this effort, unless it names one of those.
    pub(super) fn lend_to(&self, child: &mut BoundRuntime) {
        match child {
            BoundRuntime::ClaudeCli {
                model: model @ None,
                reasoning,
                ..
            } => {
                model.clone_from(&self.model);
                *reasoning = reasoning.or(self.effort);
            }
            BoundRuntime::Antigravity {
                model: model @ None,
                ..
            } => model.clone_from(&self.model),
            BoundRuntime::ClaudeCli { .. }
            | BoundRuntime::Antigravity { .. }
            | BoundRuntime::Rho { .. }
            | BoundRuntime::Devin { .. }
            | BoundRuntime::Kiro { .. } => {}
        }
    }
}

/// What such a session runs on now, shared with the runs it starts:
/// the model its agent says, where it says one, else the one it was set to.
///
/// A Claude Code session set to no model runs on the one the settings files it loads
/// name, and a run it starts may load others. The effort is only ever the one
/// set: claude-agent-acp 0.114.0 reports the settings files' effort for a
/// session that loads none of them.
#[derive(Clone, Debug, Default)]
pub struct RunningModel(Arc<RwLock<Running>>);

#[derive(Debug, Default)]
struct Running {
    set: ExternalModel,
    reported: Option<String>,
}

impl RunningModel {
    /// A turn starts with the session set to `model`.
    pub fn starts_on(&self, model: ExternalModel) {
        *self.0.write().expect("running model lock") = Running {
            set: model,
            reported: None,
        };
    }

    /// The turn's agent says the session runs on `model`.
    pub fn reported(&self, model: &str) {
        self.0.write().expect("running model lock").reported = Some(model.to_owned());
    }

    pub(in crate::app) fn now(&self) -> ExternalModel {
        let running = self.0.read().expect("running model lock");
        let Running { set, reported } = &*running;
        let model = match (&set.model, reported.as_deref()) {
            // The Claude adapter's word for a model it doesn't list, too.
            (Some(set), None | Some(DEFAULT_MODEL)) => Some(set.clone()),
            (_, reported) => reported.map(str::to_owned),
        };
        ExternalModel {
            model,
            effort: set.effort,
        }
    }
}
