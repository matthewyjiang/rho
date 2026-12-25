//! What a person's client asks of this machine's daemon, step by step.
//! Dropping any of these at any point leaves a state the daemon tells, and
//! the same call or an answer finishes.

use std::time::{Duration, Instant};

use rho_protocol::{
    methods::{
        ConfigSchemaAnswered, MeshList, SharedFollow, SharedGet, SharedGetParams, SharedMoved,
        SharedOnlyHere, SharedSet, SharedSettings, SharedStart, SharedStartParams, SharedStatus,
        SharedStop, SharedStopParams,
    },
    Client, ClientError, ConfigSchemaParams, ErrorCode, LinkState, MeshListParams, SettingKey,
};

use crate::permission::PermissionMode;

use super::{
    decision::{Decision, Request},
    labels::{plain, MODE},
    view::{Setting, Standing, Unreadable, View, Waiting},
};

/// How often [`read_until`] and [`keep_all`] read again: a person watches it wait, and each
/// read is one of this machine's config and state files.
const READ_AGAIN: Duration = Duration::from_millis(250);

/// How long [`set_up`] waits for the settings of an online machine, and
/// [`keep_all`] for settings to stop changing.
//
// Tripwire: two daemons took 0.56 s at most for a whole first exchange with
// 26 writes (#2744), and one that failed tries again after 2 s, then 4 s.
const SETTINGS_WAIT: Duration = Duration::from_secs(10);

/// How long it waits for one that is still connecting, as one that sleeps
/// may be for good.
const CONNECT_WAIT: Duration = Duration::from_secs(2);

/// Why a step didn't happen, as a person reads it.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SyncError {
    #[error("this machine isn't syncing")]
    NotSyncing,
    #[error("the setting changed meanwhile")]
    Changed,
    #[error("can't read which machines are linked: {0}")]
    LinksUnknown(String),
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
    #[error("{}", daemon_text(.0))]
    Daemon(#[from] ClientError),
}

/// What the daemon says; about a value it refuses, the reason it sends
/// beside the message.
fn daemon_text(error: &ClientError) -> String {
    match error {
        ClientError::Rpc { error, .. } => {
            let status = error.data.clone().map(serde_json::from_value);
            match status {
                Some(Ok(SharedStatus::Invalid { message })) => plain(&message),
                _ => plain(&error.message),
            }
        }
        error => error.to_string(),
    }
}

impl SyncError {
    /// Whether it may work once the setup is read again: the setting
    /// changed since it was read, or `config.toml` is being saved.
    pub(crate) fn may_retry(&self) -> bool {
        match self {
            Self::NotSyncing | Self::LinksUnknown(_) | Self::Unreadable(Unreadable::Broken(_)) => {
                false
            }
            Self::Changed | Self::Unreadable(Unreadable::StillSaving) => true,
            Self::Daemon(error) => error.error_code() == Some(ErrorCode::ConfigConflict),
        }
    }

    /// What changed since the person saw it, when the daemon refused for
    /// that.
    fn moved(&self) -> Option<SharedMoved> {
        match self {
            Self::Daemon(ClientError::Rpc { error, .. })
                if error.error_code() == Some(ErrorCode::ConfigConflict) =>
            {
                serde_json::from_value(error.data.clone()?).ok()
            }
            _ => None,
        }
    }
}

impl View {
    /// Reads the shared setup, whether this machine syncs or not, and also
    /// while its settings can't be read ([`View::settings`]).
    pub(crate) async fn read(client: &Client) -> Result<Self, SyncError> {
        let (get, schema, mesh) = (
            SharedGetParams::default(),
            ConfigSchemaParams {},
            MeshListParams::default(),
        );
        let (setup, schema, mesh) = tokio::join!(
            client.request::<SharedGet>(&get),
            client.request::<ConfigSchemaAnswered>(&schema),
            client.request::<MeshList>(&mesh),
        );
        let setup = setup?;
        let settings = schema?;
        let (this_machine, machines) = match mesh {
            Ok(mesh) => (mesh.this_machine, Ok(mesh.machines)),
            // Who syncs is known all the same, by id, and can stop.
            Err(error @ ClientError::Rpc { .. }) => {
                let why = daemon_text(&error);
                (client.daemon_identity().cloned().ok_or(error)?, Err(why))
            }
            Err(error) => return Err(error.into()),
        };
        Ok(Self::new(setup, settings, this_machine, machines))
    }
}

/// Reads the setup until `enough`, for at most `within`: the last reading,
/// `enough` or not.
pub(crate) async fn read_until(
    client: &Client,
    within: Duration,
    enough: impl Fn(&View) -> bool,
) -> Result<View, SyncError> {
    let started = Instant::now();
    loop {
        let view = View::read(client).await?;
        if enough(&view) || started.elapsed() >= within {
            return Ok(view);
        }
        tokio::time::sleep(READ_AGAIN).await;
    }
}

/// How this machine stands once syncing is on here.
#[derive(Debug)]
pub(crate) enum Started {
    /// Others sync: what differs waits for the person ([`Setting::waits`]).
    /// [`View::missing`] and [`View::refused`] name those whose settings
    /// aren't here.
    Joined(View),
    /// No other machine is known to sync, so nothing is shared until this
    /// one's settings are ([`share`]).
    Alone(View),
}

/// Whether a machine this one is linked with may still tell whether it syncs,
/// or send its settings; one that isn't connected may while `connecting`.
pub(super) fn may_yet_tell(view: &View, connecting: bool) -> bool {
    view.linked().iter().any(|machine| {
        let may_answer = match machine.state {
            LinkState::Online { .. } => true,
            LinkState::Connecting => connecting,
            _ => false,
        };
        may_answer && !view.told(&machine.identity.id)
    })
}

/// Turns syncing on after the person's yes and waits for the settings of
/// the others. A setting that differs stays as it is until the person
/// chooses.
pub(crate) async fn set_up(client: &Client) -> Result<Started, SyncError> {
    client
        .request::<SharedStart>(&SharedStartParams::default())
        .await?;
    let started = Instant::now();
    let view = read_until(client, SETTINGS_WAIT, |view| {
        !may_yet_tell(view, started.elapsed() < CONNECT_WAIT)
    })
    .await?;
    if !view.is_syncing() {
        return Err(SyncError::NotSyncing);
    }
    // One of them may sync, which must be known before any setting is shared.
    if let Err(why) = view.machines {
        return Err(SyncError::LinksUnknown(why));
    }
    if view.others().is_empty() {
        return Ok(Started::Alone(view));
    }
    Ok(Started::Joined(follow_the_same(client, view).await?))
}

/// Follows each shared value that does here what this machine's own does,
/// such as a default and one that names it: to the daemon they differ, and
/// a later change would wait for an answer to a question nobody can see.
/// Not while the machines differ among themselves: that is theirs to settle.
/// Never one that allows something, which only a person agrees to.
pub(crate) async fn follow_the_same(client: &Client, view: View) -> Result<View, SyncError> {
    let same: Vec<_> = (view.settings()?.into_iter())
        .filter(Setting::needs_no_answer)
        .collect();
    if same.is_empty() {
        return Ok(view);
    }
    for setting in &same {
        match decide(client, &view, setting, &Decision::UseShared).await {
            // It is asked about once it differs.
            Err(SyncError::Changed | SyncError::Daemon(ClientError::Rpc { .. })) | Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    View::read(client).await
}

/// Shares this machine's value of each of `shown`, settings no machine
/// shared yet, as the person was shown it ([`View::sharing_allows`]): one
/// that changed since isn't shared. It may be without the machines in
/// [`View::missing`], where one that differs becomes a conflict once it
/// arrives. Goes on past one that isn't shared, and then fails with its
/// reason; [`View::unshared`] has what is left.
pub(crate) async fn share(
    client: &Client,
    view: &View,
    shown: &[Setting],
) -> Result<View, SyncError> {
    let mut failed = None;
    for setting in shown {
        let error = match decide(client, view, setting, &Decision::ShareMine).await {
            Ok(Outcome::Moved(_)) => SyncError::Changed,
            Ok(_) => continue,
            Err(error) if error.may_retry() => SyncError::Changed,
            Err(error @ SyncError::Daemon(ClientError::Rpc { .. })) => error,
            Err(error) => return Err(error),
        };
        failed.get_or_insert(error);
    }
    let now = View::read(client).await?;
    match failed {
        // Another machine may have shared it meanwhile.
        Some(error) if !now.unshared()?.is_empty() => Err(error),
        _ => Ok(now),
    }
}

/// Keeps this machine's value of every setting that waits for a choice, and
/// of every one in conflict, as an override. One that changes meanwhile is
/// kept as it is then.
pub(crate) async fn keep_all(client: &Client) -> Result<(), SyncError> {
    let started = Instant::now();
    loop {
        match keep_each(client).await {
            Err(error) if error.may_retry() && started.elapsed() < SETTINGS_WAIT => {
                tokio::time::sleep(READ_AGAIN).await;
            }
            done => return done,
        }
    }
}

/// [`keep_all`], once: fails after the last setting if one changed.
async fn keep_each(client: &Client) -> Result<(), SyncError> {
    let view = View::read(client).await?;
    if !view.is_syncing() {
        return Err(SyncError::NotSyncing);
    }
    let mut kept = Ok(());
    for setting in view.settings()? {
        let differs = matches!(
            setting.standing,
            Standing::Undecided { .. } | Standing::Conflict { here: Some(_), .. }
        );
        if !differs {
            continue;
        }
        match decide(client, &view, &setting, &Decision::KeepMine).await {
            Ok(Outcome::Moved(_)) => kept = Err(SyncError::Changed),
            Ok(_) => {}
            Err(error) if error.may_retry() => kept = Err(error),
            Err(error) => return Err(error),
        }
    }
    kept
}

/// What came of a [`Decision`].
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Outcome {
    /// It stands as decided.
    Done,
    /// The other machines have the value chosen; this one keeps `here`, its
    /// own, as an override.
    KeptHere { here: String },
    /// The value is this machine's to use, but it can't yet.
    Waits(Waiting),
    /// The other machines have the value chosen; here it needs an answer,
    /// as it does something the person wasn't shown.
    NeedsAnswer,
    /// Nothing was done: this changed since the person saw it.
    Moved(SharedMoved),
}

impl Outcome {
    pub(super) fn of(decision: &Decision, after: &Standing) -> Self {
        match (after, decision) {
            (Standing::Waiting { why, .. }, _) => Self::Waits(why.clone()),
            (
                Standing::Override { here, .. },
                Decision::Pick(_) | Decision::ForAll(_) | Decision::ForAllWithKept(_),
            ) => Self::KeptHere { here: here.clone() },
            (Standing::Override { .. }, Decision::UseShared | Decision::ShareMine) => {
                Self::Moved(SharedMoved::Local)
            }
            // A conflict stays open for the machines, whatever one keeps.
            (
                Standing::Conflict { .. } | Standing::Override { .. },
                Decision::KeepMine | Decision::OnlyHere(_),
            ) => Self::Done,
            (Standing::Conflict { .. }, _) => Self::Moved(SharedMoved::Shared),
            (Standing::Undecided { .. } | Standing::Approval { .. }, _) => Self::NeedsAnswer,
            (Standing::Same | Standing::NotShared, _) => Self::Done,
        }
    }
}

/// Carries out `decision` about `setting`, as `view` shows it.
pub(crate) async fn decide(
    client: &Client,
    view: &View,
    setting: &Setting,
    decision: &Decision,
) -> Result<Outcome, SyncError> {
    let writer = view.setup.writer.as_ref().ok_or(SyncError::NotSyncing)?;
    let request = decision
        .request(setting, writer)
        .ok_or(SyncError::Changed)?;
    // A value kept here since then adds no count, so the daemon can't tell.
    let shares_the_group = matches!(decision, Decision::ForAll(_) | Decision::ForAllWithKept(_));
    if shares_the_group && setting.standing == Standing::NotShared {
        let now = client
            .request::<SharedGet>(&SharedGetParams::default())
            .await?;
        if !matches!(&now.settings, SharedSettings::Available { items } if items.contains(&setting.item))
        {
            return Err(SyncError::Changed);
        }
    }
    let answered = match &request {
        Request::Publish(params) => client.request::<SharedSet>(params).await,
        Request::Follow(params) => client.request::<SharedFollow>(params).await,
        Request::OnlyHere(params) => client.request::<SharedOnlyHere>(params).await,
    };
    let mut now = match answered.map_err(SyncError::from) {
        Ok(item) => view.setting(item),
        Err(error) => return error.moved().map(Outcome::Moved).ok_or(error),
    };
    if matches!(request, Request::Publish(_)) {
        if let Some(follow) = decision.follow_up(setting, &now, writer) {
            match client.request::<SharedFollow>(&follow).await {
                Ok(item) => now = view.setting(item),
                // The value is out, so only the use of it here is left.
                Err(ClientError::Rpc { .. }) => return Ok(Outcome::NeedsAnswer),
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(Outcome::of(decision, &now.standing))
}

/// How a person stops syncing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stop {
    /// Ask every other machine that syncs to stop too, each once it is
    /// connected. They keep their settings.
    pub(crate) everywhere: bool,
    /// Put back the values that syncing replaced here. Values given to other
    /// machines stay there.
    pub(crate) restore: bool,
}

impl View {
    /// Whether [`Stop::restore`] is possible: for seven days after syncing
    /// started here.
    pub(crate) fn can_restore(&self) -> bool {
        self.setup.can_undo
    }

    /// What a person reads before [`Stop::restore`], when it may loosen this
    /// machine to Bypass: the daemon says that it can restore, not what.
    /// `None` when it can't, as the machine is in Bypass or syncing never
    /// settled its mode. It may also be said where nothing was replaced.
    pub(crate) fn restore_allows(&self) -> Option<String> {
        // While the settings can't be read, it may.
        if let Some(mode) = self.holding(&SettingKey::new(MODE)) {
            let here = mode.item.local.as_ref()?;
            let settled_here = here.revision.is_some();
            if !settled_here || self.labels.mode(&here.value) == Some(PermissionMode::Bypass) {
                return None;
            }
        }
        let (bypass, allows) = (
            PermissionMode::Bypass.label(),
            PermissionMode::Bypass.description(),
        );
        Some(format!(
            "If syncing replaced {bypass} here, it may come back. {bypass}: {allows}"
        ))
    }
}

/// Stops syncing, leaving every link as it is: the labels of the settings
/// [`Stop::restore`] did not restore.
pub(crate) async fn stop(
    client: &Client,
    view: &View,
    how: Stop,
) -> Result<Vec<String>, SyncError> {
    let writer = view.setup.writer.clone().ok_or(SyncError::NotSyncing)?;
    // A stricter mode from another machine takes effect unasked, so Bypass
    // may be what a restore brings back only since the person was asked.
    if how.restore && view.restore_allows().is_none() {
        let now = View::read(client).await?;
        // Settings that can't be read don't tell whether it may: say why.
        now.settings()?;
        if now.restore_allows().is_some() {
            return Err(SyncError::Changed);
        }
    }
    let mut params = SharedStopParams::new(writer);
    params.undo = how.restore;
    if how.everywhere {
        params.stop_others = (view.setup.machines.iter())
            .map(|other| other.writer.clone())
            .filter(|other| other.machine != view.this_machine.id)
            .collect();
    }
    let stopped = client.request::<SharedStop>(&params).await?;
    let skipped = stopped.skipped.iter();
    Ok(skipped.map(|item| view.labels.label(item)).collect())
}
