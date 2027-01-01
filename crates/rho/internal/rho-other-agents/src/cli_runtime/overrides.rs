//! Launch seams an external runtime session may replace.

use super::CliExecutable;

/// Seams a session may replace, each unset by default.
#[derive(Default)]
pub struct CliSessionOverrides {
    /// Why this launch's host had to cancel it, if not a normal stop.
    pub host_failure: Option<tokio::sync::oneshot::Receiver<String>>,
    /// Binary to run instead of the resolved one.
    pub executable: Option<CliExecutable>,
    /// Title generated for this run. The artifact sink reads it; the watch
    /// channel stays one-way.
    pub live_title: Option<crate::run_artifacts::LiveRunTitle>,
    /// A frozen caller can verify process facts and configure the child at the spawn boundary.
    pub before_spawn: Option<BeforeSpawn>,
    /// Hears what the run records, as it records it: set when a host
    /// follows the run live.
    pub observer: Option<Box<dyn super::status_sink::RunObserver>>,
    /// The agent's own session the run resumes, as a later turn of a
    /// session the agent runs turn by turn does, instead of starting one.
    /// The run then sends its prompt alone: the session already has the
    /// agent's instructions.
    pub resume: Option<String>,
    /// Directories beside the run's own the agent works in, sent each time
    /// its session opens or reopens: a daemon session's added ones. An agent
    /// that does not take them fails the run. Taken by an ACP run only.
    pub added_dirs: Vec<std::path::PathBuf>,
    /// Where the run's attach journal starts, for a run whose launcher
    /// wrote its starting status: after an earlier turn's, for a later turn.
    pub journal: crate::run_artifacts::JournalStart,
    /// What that journal records for the run's prompt, for a run whose
    /// launcher wrote its starting status: the prompt, unless it is its
    /// host's own, as a turn a daemon starts on its own sends.
    pub prompt_record: crate::run_artifacts::PromptRecord,
    /// Who answers what an ACP agent asks a person: set for a run a person
    /// attends, which puts asks its policy
    /// leaves to a person to them ([`crate::acp_runtime::person`]).
    pub person: Option<crate::acp_runtime::person::Person>,
    /// Whether the run's first prompt is a command of the agent's, which
    /// then goes without anything these overrides put ahead of it:
    /// [`Self::preamble`], [`Self::prompt_results`] and what
    /// [`Self::after_compaction`] owes. Taken by an ACP run only.
    pub prompt_kind: super::PromptKind,
    /// Text the run's first prompt carries for the agent ahead of the
    /// run's prompt, which Rho records and shows nothing of: instructions
    /// Rho gives the agent, not what the person said.
    pub preamble: Option<String>,
    /// Background results the run's first prompt carries, as a content
    /// block of their own ahead of the preamble and the prompt, which the
    /// run shows, and tells their host it delivered, once that prompt is
    /// sent: a daemon session's agent gets what its work left since its
    /// last turn this way. Taken by an ACP run only.
    pub prompt_results: Option<super::parent_messages::ParentMessage>,
    /// Whether the run asks its agent, after the agent compacted its own
    /// conversation, to read the files its instructions name again: set by
    /// a daemon session whose instructions may name some, which puts it in
    /// [`Self::after_compaction`]. No other run reads it.
    pub reread_after_compaction: bool,
    /// What the run tells its agent after such a compaction, if anything.
    /// Taken by an ACP run only, and heard of on ACP v2 only.
    pub after_compaction: Option<super::after_compaction::AfterCompaction>,
    /// Rho's tools the run serves its ACP agent, when its host offers
    /// them ([`crate::acp_runtime::agent_tools`]).
    pub agent_tools: Option<std::sync::Arc<dyn crate::acp_runtime::agent_tools::AgentTools>>,
    /// What the run does with work its agent leaves running after the
    /// prompted turn, where the agent reports it (ACP v2).
    pub background_work: BackgroundWork,
    /// Who records the children the run's agent starts on its own, when
    /// its host shows them ([`crate::acp_runtime::runtime_children`]).
    pub runtime_children:
        Option<std::sync::Arc<dyn crate::acp_runtime::runtime_children::RuntimeChildren>>,
    /// The options an ACP run sets on its agent's session after its
    /// policy's own, as its agent or session names them
    /// ([`crate::runtime_options`]).
    pub runtime_options: crate::runtime_options::RuntimeOptions,
}

impl CliSessionOverrides {
    /// Record the cause before stopping the process so the terminal write
    /// reports a failed turn, not a cancellation by the person.
    pub fn on_host_failure(
        &mut self,
        cancellation: rho_tools::cancellation::RunCancellation,
    ) -> impl FnOnce(String) + use<> {
        let (send, receive) = tokio::sync::oneshot::channel();
        self.host_failure = Some(receive);
        move |message| {
            if !cancellation.is_cancelled() && send.send(message).is_ok() {
                cancellation.cancel();
            }
        }
    }

    /// Puts `text` in the preamble after what it carries.
    pub fn append_preamble(&mut self, text: String) {
        self.preamble = Some(match self.preamble.take() {
            Some(preamble) => format!("{preamble}\n\n{text}"),
            None => text,
        });
    }

    /// Puts `text` in the preamble ahead of what it carries.
    pub fn prepend_preamble(&mut self, text: String) {
        self.preamble = Some(match self.preamble.take() {
            Some(preamble) => format!("{text}\n\n{preamble}"),
            None => text,
        });
    }
}

/// What a run does with work its agent leaves running after the prompted
/// turn, such as a Bash command or a subagent in the background.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundWork {
    /// Keep the agent until the work reported, within a budget: the run's
    /// answer is the agent's report, not its placeholder.
    #[default]
    Await,
    /// End the run with the prompted turn, as a turn of a daemon session
    /// does, which the session would otherwise hold busy.
    Leave,
}

pub type BeforeSpawn =
    Box<dyn Fn(&mut tokio::process::Command) -> std::io::Result<()> + Send + Sync>;
