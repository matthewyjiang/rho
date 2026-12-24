//! The models and options Kiro offers, as its sessions last showed them,
//! kept so a client can pick one before a session on Kiro runs.
//!
//! Kiro lists its models only in a session's `model` select option. Every
//! new Kiro session Rho opens records the options it offered, each as it was
//! before Rho set it ([`super::policy`]), in [`CACHE`]. Rho opens none just
//! to read them: it would stay in the person's list of Kiro sessions.

use agent_client_protocol::v1::schema::SessionConfigOption;

use crate::acp_runtime::seen_options::SeenOptionsCache;

/// Kiro's model select option id.
pub(crate) const MODEL_CONFIG_ID: &str = "model";

/// The select option that names the session's agent, which carries rho's
/// fence.
pub(crate) const MODE_CONFIG_ID: &str = "mode";

/// The select option that says whether Kiro puts a finished file change to
/// the person for review.
pub(crate) const AUTOPILOT_CONFIG_ID: &str = "autopilot";

/// The options a run sets from the permission mode, so no session may.
pub(crate) const MODE_OPTIONS: &[&str] = &[MODE_CONFIG_ID, AUTOPILOT_CONFIG_ID];

/// Whether Kiro may use the person's content for service improvement: their
/// choice, which rho never sets.
pub(crate) const CONTENT_COLLECTION: &str = "contentCollection";

/// How hard the session's model thinks. Kiro offers it only on a model that
/// takes one, not on its own default (`auto`).
const EFFORT_CONFIG_ID: &str = "effortLevel";

/// The options of a Kiro session a person chooses, which
/// `rho/runtime/list` lists. An allowlist, so an option Kiro adds later
/// stays unlisted until rho decides about it.
pub(crate) const PERSON_OPTIONS: &[&str] = &[EFFORT_CONFIG_ID];

/// The options Kiro offers only on some models, so a session that did not
/// show one says nothing about the next.
pub(crate) const OPTIONS_BY_MODEL: &[&str] = &[EFFORT_CONFIG_ID];

/// Where the options Kiro offered, its models among them, are kept.
pub(crate) const CACHE: SeenOptionsCache = SeenOptionsCache {
    file: "kiro-options.json",
    runtime: super::KIRO_LABEL_NAME,
};

/// The options of one new session as Kiro offered each before Rho set it,
/// put together as they come: Kiro can offer its models only after it
/// answered `session/new`, and the effort only once a model is set.
#[derive(Default)]
pub(super) struct Offered(Vec<SessionConfigOption>);

impl Offered {
    /// Kiro now offers `options`; whether that told of one not offered
    /// before. One offered before keeps what it was then, as Rho may have
    /// set it since.
    pub(super) fn now(&mut self, options: &[SessionConfigOption]) -> bool {
        let added: Vec<_> = options
            .iter()
            .filter(|option| !self.0.iter().any(|known| known.id == option.id))
            .cloned()
            .collect();
        let told = !added.is_empty();
        self.0.extend(added);
        told
    }

    /// Keeps them in [`CACHE`], once Kiro offered its models. A session on
    /// Kiro's default model shows no effort, so the last one seen stays.
    pub(super) fn record(&self) {
        let offers = |options: &[SessionConfigOption], id: &str| {
            options.iter().any(|option| option.id.to_string() == id)
        };
        if !offers(&self.0, MODEL_CONFIG_ID) {
            return;
        }
        let mut options = self.0.clone();
        if !offers(&options, EFFORT_CONFIG_ID) {
            let seen = CACHE.last_seen().into_iter().flat_map(|seen| seen.options);
            options.extend(seen.filter(|option| option.id.to_string() == EFFORT_CONFIG_ID));
        }
        CACHE.record(&options);
    }
}
