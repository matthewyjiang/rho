//! The words for a shared value: the settings' own labels and values, as
//! `/config` shows them.

use rho_protocol::{
    methods::{SharedClassifier, SharedEffect, SharedValue},
    ConfigSchemaAnswer, ModelSelection, SettingChange, SettingKey, SettingSpec, SettingValue,
};

use rho_other_agents::control_chars::{escape_controls, LineBreaks};
use rho_other_agents::permission::PermissionMode;
use rho_sessions::config::agent_keys::DECISION_SCREEN_ID;
use rho_sessions::config::{setting_value_text, unset_value};

/// The setting that says what agents may do without asking.
pub(super) const MODE: &str = "behavior.permission_mode";

/// What `value` lets agents do, when `key` is the permission mode: said
/// wherever a person picks one that goes to several machines.
pub(crate) fn mode_allows(key: &SettingKey, value: &SettingValue) -> Option<&'static str> {
    match value {
        SettingValue::Text(mode) if key.as_str() == MODE => {
            Some(mode.parse::<PermissionMode>().ok()?.description())
        }
        _ => None,
    }
}

/// `text` from another machine or the config file, on one line.
pub(super) fn plain(text: &str) -> String {
    escape_controls(text, LineBreaks::Escape)
}

/// This machine's settings, in the order `/config` lists them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Labels {
    settings: Vec<SettingSpec>,
    /// [`ConfigSchemaAnswer::automatic`].
    automatic: Vec<SettingKey>,
}

impl Labels {
    pub(super) fn new(answer: ConfigSchemaAnswer) -> Self {
        Self {
            settings: answer.schema.settings,
            automatic: answer.automatic,
        }
    }

    fn spec(&self, key: &SettingKey) -> Option<&SettingSpec> {
        self.settings.iter().find(|spec| spec.key == *key)
    }

    /// Where `/config` lists `key`; one this rho doesn't know comes last.
    pub(super) fn place(&self, key: &SettingKey) -> usize {
        (self.settings.iter())
            .position(|spec| spec.key == *key)
            .unwrap_or(self.settings.len())
    }

    /// The setting's label, or its key when this rho doesn't know it.
    pub(super) fn label(&self, key: &SettingKey) -> String {
        match self.spec(key) {
            Some(spec) => spec.label.clone(),
            // A shared value can change it, but `/config` lists it apart
            // from the settings.
            None if key.as_str().strip_prefix("internal_agents.") == Some(DECISION_SCREEN_ID) => {
                "Permission screen model".to_owned()
            }
            None => plain(key.as_str()),
        }
    }

    /// What `change`, a member of `value`, leaves its setting at here: a
    /// reset leaves the default, or what goes with the rest of `value`.
    pub(super) fn effect(
        &self,
        value: &[SettingChange],
        change: &SettingChange,
    ) -> Option<SettingValue> {
        match change {
            SettingChange::Set { value, .. } => Some(value.clone()),
            SettingChange::Reset { key } if self.automatic.contains(key) => unset_value(key, value),
            SettingChange::Reset { key } => self.spec(key)?.default.clone(),
        }
    }

    /// The permission mode `value` sets, if it holds one this rho knows.
    pub(super) fn mode(&self, value: &SharedValue) -> Option<PermissionMode> {
        let mode = value.iter().find(|change| change.key().as_str() == MODE)?;
        match self.effect(value, mode)? {
            SettingValue::Text(mode) => mode.parse().ok(),
            _ => None,
        }
    }

    /// What the mode in `value` lets agents do, when it is looser than the
    /// strictest of `others`. One a newer rho names, or none at all, may be
    /// as strict as any.
    pub(super) fn loosens<'a>(
        &self,
        value: &SharedValue,
        others: impl IntoIterator<Item = &'a SharedValue>,
    ) -> Option<String> {
        let mode = self.mode(value)?;
        let rank = PermissionMode::restrictiveness_rank;
        let others = others.into_iter();
        let strictest = others
            .map(|other| self.mode(other).unwrap_or(PermissionMode::Plan))
            .min_by_key(|mode| rank(*mode))
            .unwrap_or(PermissionMode::Plan);
        (rank(strictest) < rank(mode)).then(|| mode.description().to_owned())
    }

    /// Whether `a` and `b`, two values of one item, leave its settings the
    /// same here, as one that names a default and one that resets to it do.
    pub(super) fn same(&self, a: &SharedValue, b: &SharedValue) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(ours, theirs)| {
                ours.key() == theirs.key() && self.effect(a, ours) == self.effect(b, theirs)
            })
    }

    /// What `effect` means here, to follow the value that brings it: what a
    /// permission mode lets agents do, or the other setting that changes
    /// with it. `None` for one a newer rho names.
    pub(super) fn effect_text(&self, effect: &SharedEffect) -> Option<String> {
        let also = |key: &SettingKey, from: String, to: String| {
            Some(format!("also changes {}: {from} → {to}", self.label(key)))
        };
        match effect {
            SharedEffect::Mode { to, .. } => {
                let mode: PermissionMode = to.parse().ok()?;
                Some(mode.description().to_owned())
            }
            SharedEffect::Classifier { key, from, to } => also(
                key,
                classifier_text(from.as_deref()),
                classifier_text(to.as_deref()),
            ),
            SharedEffect::Endpoint { key, from, to } => {
                let text =
                    |address: &Option<String>| plain(address.as_deref().unwrap_or("not set"));
                also(key, text(from), text(to))
            }
            _ => None,
        }
    }

    /// What a restore that brings `effect` puts back, as a sentence. `None`
    /// for one a newer rho names.
    pub(super) fn restores(&self, effect: &SharedEffect) -> Option<String> {
        if let SharedEffect::Mode { to, .. } = effect {
            let mode: PermissionMode = to.parse().ok()?;
            let (mode, allows) = (mode.label(), mode.description());
            return Some(format!("This puts back {mode}. {mode}: {allows}"));
        }
        Some(format!("This {}.", self.effect_text(effect)?))
    }

    /// `value` of `item` as it reads beside `others`: the setting the item
    /// is named after, then each other setting of its group on which they
    /// differ, as in `80%, target 50%`.
    pub(super) fn value(
        &self,
        item: &SettingKey,
        value: &SharedValue,
        others: &[&SharedValue],
    ) -> String {
        let leads = |change: &&SettingChange| change.key() == item;
        let differs = |change: &&SettingChange| {
            others.iter().any(|other| {
                (other.iter())
                    .find(|theirs| theirs.key() == change.key())
                    .is_none_or(|theirs| self.effect(other, theirs) != self.effect(value, change))
            })
        };
        let leading = value
            .iter()
            .find(leads)
            .map(|change| self.text(value, change));
        let group = self.label(item);
        let rest = (value.iter())
            .filter(|change| !leads(change) && differs(change))
            .map(|change| {
                let label = self.label(change.key());
                format!(
                    "{} {}",
                    member_label(&group, &label),
                    self.text(value, change)
                )
            });
        leading
            .into_iter()
            .chain(rest)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// `change`, a member of `value`, as a person reads it.
    pub(super) fn text(&self, value: &[SettingChange], change: &SettingChange) -> String {
        match (self.spec(change.key()), change) {
            (Some(spec), _) => plain(&setting_value_text(
                spec,
                self.effect(value, change).as_ref(),
                &self.automatic,
                /*models*/ &[],
            )),
            (None, SettingChange::Reset { .. }) => "not set".to_owned(),
            // Its kind is unknown too, so as `config.toml` would hold it.
            (None, SettingChange::Set { value, .. }) => match value {
                SettingValue::Text(text) => plain(text),
                value => plain(&serde_json::to_string(value).unwrap_or_default()),
            },
        }
    }
}

/// `label` after the group's own: `target` for `Compact target` beside
/// `Compact threshold`.
fn member_label(group: &str, label: &str) -> String {
    let mut words = label.split(' ').peekable();
    for shared in group.split(' ') {
        if words.peek() != Some(&shared) {
            break;
        }
        words.next();
    }
    let rest = words.collect::<Vec<_>>().join(" ");
    let own = if rest.is_empty() { label } else { &rest };
    own.to_lowercase()
}

/// Everything two classifiers can differ on, so that the two never read
/// the same: `openai/gpt-5.5 (high, api-key, 80%)`.
fn classifier_text(classifier: Option<&SharedClassifier>) -> String {
    let Some(classifier) = classifier else {
        return "not set".to_owned();
    };
    let model = match &classifier.model {
        ModelSelection::Rho { provider, model } => format!("{provider}/{model}"),
        ModelSelection::ClaudeCli { model } => {
            format!("claude-code/{}", model.as_deref().unwrap_or("default"))
        }
    };
    let threshold = (classifier.allow_threshold_percent).map(|percent| format!("{percent}%"));
    let details: Vec<_> = [
        classifier.kind.clone(),
        classifier.reasoning.clone(),
        classifier.auth.clone(),
        threshold,
    ]
    .into_iter()
    .flatten()
    .collect();
    plain(&match details.as_slice() {
        [] => model,
        details => format!("{model} ({})", details.join(", ")),
    })
}
