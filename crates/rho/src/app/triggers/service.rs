//! The daemon's triggers: the one service behind the `trigger` tool,
//! `rho triggers`, `/triggers` and `rho/triggers/*`.

use std::{
    future::Future,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use rho_protocol::{
    JobState, SessionId, Trigger, TriggerList, TriggerRunAnswer, TriggerTarget, TriggerTime, TurnId,
};
use rho_sdk::{ProcessEnvironment, ProcessExecution};
use tokio::sync::{broadcast, watch, Notify};

use rho_daemon_records::in_place;
use rho_other_agents::grant_limits::ModeCap;
use rho_other_agents::{permission::PermissionMode, subagent::unix_now_secs};

use super::{
    book::{Book, Checked, Placed, Step, Undelivered},
    check,
    delivery::TriggerInbox,
    reading::Reading,
    record::{By, Check, HeldTrigger, Refused, Saved},
    rights::{Act, Rights},
    run::{Opened, Opening, Run, RunTurn},
    store::Store,
};

/// The longest the clock goes unread while a trigger is timed. A sleeping
/// machine and a clock someone sets move the wall clock and no timer of
/// ours, so a trigger runs at most this late after either.
pub(crate) const CLOCK_LOOK: Duration = Duration::from_secs(30);

/// How long someone who runs a trigger by hand waits to hear whether its
/// closed session opens, before being told that the run waits for it: longer
/// than an open takes, and less than one held up by another program or by
/// Rho's start does.
const HEAR_OF_OPENING: Duration = Duration::from_secs(10);

/// How many arrivals a session's watcher may be behind on before it looks
/// without having heard of its own: more than triggers there may be.
const ARRIVALS: usize = 64;

/// What the triggers ask of the daemon that runs them. An implementor
/// answers from what it holds, without waiting on a session's turn.
pub(crate) trait TriggerHost: Send + Sync {
    /// How `session`'s last turn stands; `None` for one it does not know.
    fn state(&self, session: &SessionId) -> Option<JobState>;

    /// Whether `session` is loaded, so hears of a run by itself.
    fn is_loaded(&self, session: &SessionId) -> bool;

    /// The folder `session` works in, for a trigger to run in it.
    ///
    /// # Errors
    ///
    /// Why no trigger can: it is not there, or takes no turns Rho starts.
    fn folder(&self, session: &SessionId) -> Result<PathBuf, String>;

    /// The mode `session` waits in for a person to approve something its turn
    /// does; `None` while it doesn't, as when it only asks a question.
    fn asks_in(&self, session: &SessionId) -> Option<ModeCap>;

    /// `output.max_output_bytes`, as the settings have it now.
    fn max_output_bytes(&self) -> usize;

    /// `session`'s last turn, if Rho stopped during it.
    fn cut_off_turn(&self, session: &SessionId) -> Option<TurnId>;

    /// Finds `agent` as a new session of a trigger in `folder` would.
    ///
    /// # Errors
    ///
    /// Why it can't: `folder` has no such agent, or its agents can't be read.
    fn find_agent<'a>(
        &'a self,
        folder: &'a Path,
        agent: &'a str,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

    /// What `session`'s agent may do; `None` for one it does not know.
    fn rights(&self, session: &SessionId) -> Option<Rights>;

    /// The environment a check runs with: that of the user's login shell,
    /// as the commands of the session whose agent added its trigger, with the
    /// rights `adder`, would get it, or for a person's trigger those of no
    /// session.
    fn check_environment<'a>(
        &'a self,
        adder: Option<&'a Rights>,
    ) -> std::pin::Pin<Box<dyn Future<Output = ProcessEnvironment> + Send + 'a>>;
}

/// The machine's triggers. Cheap to clone; clones share them.
#[derive(Clone)]
pub(crate) struct Triggers(Arc<Shared>);

struct Shared {
    book: Mutex<Book>,
    /// Held while the state file is written. Taken before `book`, never with
    /// it held, so that a slow disk holds up only who waits for it.
    saving: Mutex<()>,
    /// The book as the state file has it. Held only to read or replace it.
    saved: Mutex<Book>,
    /// The runs turns read that are to leave the book.
    reading: Reading,
    /// Why the state file could not be read, which then takes no change.
    store: Result<Store, String>,
    host: Arc<dyn TriggerHost>,
    /// Told after each change of the book.
    changed: Arc<Notify>,
    /// Each session a run starts to wait for, once it is there.
    arrivals: broadcast::Sender<SessionId>,
    list: watch::Sender<Arc<TriggerList>>,
    /// A test's hold on the next write: told once it began, which then waits.
    #[cfg(test)]
    held_save: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl Triggers {
    /// The triggers saved in the daemon's `state_dir`.
    pub(crate) fn open(state_dir: &Path, host: Arc<dyn TriggerHost>) -> Self {
        let store = Store::new(state_dir);
        let (book, store) = match store.load() {
            Ok(book) => (book, Ok(store)),
            Err(error) => {
                let why = format!("could not read {}: {error}", store.path().display());
                tracing::error!("{why}; no trigger runs until it is repaired or deleted");
                (Book::default(), Err(why))
            }
        };
        Self(Arc::new(Shared {
            saved: Mutex::new(book.clone()),
            book: Mutex::new(book),
            saving: Mutex::default(),
            reading: Reading::default(),
            store,
            host,
            changed: Arc::default(),
            arrivals: broadcast::Sender::new(ARRIVALS),
            list: watch::Sender::default(),
            #[cfg(test)]
            held_save: Mutex::default(),
        }))
    }

    /// `session`'s side of the triggers.
    pub(crate) fn inbox(&self, session: SessionId) -> TriggerInbox {
        TriggerInbox::new(self.clone(), session)
    }

    pub(super) fn book(&self) -> MutexGuard<'_, Book> {
        // A change that panicked halfway left the last whole one saved, and
        // each is a few field writes.
        self.0.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn saved(&self) -> MutexGuard<'_, Book> {
        self.0.saved.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn saving(&self) -> MutexGuard<'_, ()> {
        self.0.saving.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Resolves after the next change from now on, subscribed when called.
    pub(crate) fn changed(&self) -> impl Future<Output = ()> + Send + 'static {
        Arc::clone(&self.0.changed).notified_owned()
    }

    /// Resolves once a run starts to wait for `session` from now on,
    /// subscribed when called. Only for that one: a session that fails to
    /// take its result would else try again whenever another's trigger runs.
    pub(super) fn arrived(&self, session: SessionId) -> impl Future<Output = ()> + Send + 'static {
        let mut arrivals = self.0.arrivals.subscribe();
        async move {
            loop {
                match arrivals.recv().await {
                    Ok(to) if to != session => {}
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => return,
                    Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
                }
            }
        }
    }

    fn tell_changed(&self) {
        self.0.changed.notify_waiters();
    }

    /// The run of `name` waits: tells its session, if it has one yet.
    fn tell_arrived(&self, name: &str) {
        let to = self.book().destination(name).cloned();
        if let Some(to) = to {
            // Nobody hears it when no session is loaded.
            let _ = self.0.arrivals.send(to);
        }
    }

    /// Writes the state file. Call with `saving` held.
    fn save_file(&self, book: &Book) -> io::Result<()> {
        #[cfg(test)]
        if let Some((begun, held)) = self.0.held_save.lock().unwrap().take() {
            begun.send(()).unwrap();
            let _ = held.recv();
        }
        match &self.0.store {
            Ok(store) => store.save(book)?,
            Err(why) => return Err(io::Error::other(why.clone())),
        }
        *self.saved() = book.clone();
        Ok(())
    }

    /// Returns once what happened is saved, by this call or by one that wrote
    /// the file meanwhile. A restart forgets it when it can't be.
    fn save_newest(&self) {
        in_place(|| {
            let _saving = self.saving();
            let newest = self.book().clone();
            if newest == *self.saved() {
                return;
            }
            if let Err(error) = self.save_file(&newest) {
                tracing::warn!(%error, "could not save the triggers");
            }
        });
    }

    /// Makes a change someone asked for: it holds only once it is saved. Runs
    /// `change` again on what [`Self::record`] changed during the save.
    fn change<T>(&self, change: impl Fn(&mut Book) -> Result<T, Refused>) -> Result<T, Refused> {
        self.readable()?;
        in_place(|| -> Result<T, Refused> {
            let _saving = self.saving();
            let mut before = self.book().clone();
            loop {
                let mut changed = before.clone();
                let answer = change(&mut changed)?;
                if changed == before {
                    return Ok(answer);
                }
                self.save_file(&changed)
                    .map_err(|error| Refused::NotSaved(error.to_string()))?;
                let mut book = self.book();
                if *book == before {
                    *book = changed;
                    drop(book);
                    self.tell_changed();
                    return Ok(answer);
                }
                before = book.clone();
            }
        })
    }

    /// Makes a change that happened: it holds though it can't be saved.
    fn record<T>(&self, change: impl FnOnce(&mut Book) -> T) -> T {
        let mut book = self.book();
        let before = book.clone();
        let answer = change(&mut book);
        if *book == before {
            return answer;
        }
        drop(book);
        self.save_newest();
        self.tell_changed();
        answer
    }

    /// Waits until it is saved that `session` goes back to a trigger's run,
    /// if it does. Another message may have found that and still be saving it.
    fn save_mark(&self, session: &SessionId) {
        if self.is_triggered(session) && !self.saved().is_triggered(session) {
            self.save_newest();
        }
    }

    /// Adds `trigger`, or changes the one of its name. A new check runs
    /// first, and is refused when it fails; what it printed is returned, and
    /// counts as seen.
    pub(crate) async fn save(
        &self,
        mut trigger: Trigger,
        by: By<'_>,
    ) -> Result<Option<String>, Refused> {
        if let (By::Agent(_), TriggerTarget::Workspace { path }) = (by, &mut trigger.target) {
            // Resolved, so that the folder its rights reach is the one it
            // runs in. One that isn't there, or is relative, is refused below.
            if path.is_absolute() {
                *path =
                    rho_other_agents::paths::canonicalize(&*path).unwrap_or_else(|_| path.clone());
            }
        }
        // Once, before the check, so that all of it goes by the same.
        let (adder, check_is_new) = self.admit(&trigger, by).await?;
        let adder = adder.as_ref();
        let check_is_new = match trigger.when {
            Some(TriggerTime::Once { at, .. }) => at.is_none() && !trigger.paused,
            _ => check_is_new,
        };
        let folder = self.folder(&trigger.target)?;
        let printed = match &trigger.check {
            Some(command) if check_is_new => Some(
                self.output_of(command, &folder, adder)
                    .await
                    .map_err(Refused::Check)?,
            ),
            _ => None,
        };
        let printed = if matches!(trigger.when, Some(TriggerTime::Once { .. })) {
            printed.map(|text| super::seen::fitted(&text, self.0.host.max_output_bytes()))
        } else {
            printed
        };
        self.change(|book| {
            let (trigger, folder) = (trigger.clone(), folder.clone());
            book.save(trigger, folder, adder, printed.as_deref(), unix_now_secs())
        })?;
        Ok(printed)
    }

    /// Refuses a `trigger` that `by` can't save, before its check runs or a
    /// person is asked to allow it. Else the rights of the agent that adds
    /// it, and whether its check, if it has one, is new and runs first.
    pub(crate) async fn admit(
        &self,
        trigger: &Trigger,
        by: By<'_>,
    ) -> Result<(Option<Rights>, bool), Refused> {
        let adder = self.rights(by.agent())?;
        if let Some(adder) = &adder {
            adder.permit(Act::Run, &trigger.target)?;
        }
        let check_is_new = self.book().admit(trigger, by)?;
        self.permit_opening(trigger, adder.as_ref()).await?;
        Ok((adder, check_is_new))
    }

    /// Whether the agent with the rights `adder`, or a person, may have
    /// `trigger` open sessions in the mode and as the agent it names.
    async fn permit_opening(
        &self,
        trigger: &Trigger,
        adder: Option<&Rights>,
    ) -> Result<(), Refused> {
        if let (Some(adder), Some(mode)) = (adder, trigger.permission_mode) {
            adder.permit_mode(mode)?;
        }
        let Some(agent) = &trigger.agent else {
            return Ok(());
        };
        self.find_agent(&self.folder(&trigger.target)?, agent).await
    }

    /// Refuses an `agent` that a new session in `folder` would not find.
    pub(crate) async fn find_agent(&self, folder: &Path, agent: &str) -> Result<(), Refused> {
        let found = self.0.host.find_agent(folder, agent).await;
        found.map_err(Refused::Agent)
    }

    /// Whether `by` may `act` on a trigger that sends to `target`.
    pub(crate) fn permit(
        &self,
        by: By<'_>,
        act: Act,
        target: &TriggerTarget,
    ) -> Result<(), Refused> {
        match self.rights(by.agent())? {
            Some(rights) => rights.permit(act, target),
            None => Ok(()),
        }
    }

    /// The rights of the agent of `session`; `None` without one, for a
    /// person. A session the daemon doesn't know is refused, never taken for
    /// a person.
    fn rights(&self, session: Option<&SessionId>) -> Result<Option<Rights>, Refused> {
        let Some(session) = session else {
            return Ok(None);
        };
        match self.0.host.rights(session) {
            Some(rights) => Ok(Some(rights)),
            None => Err(Refused::UnknownSession(session.clone())),
        }
    }

    /// The most permissive mode of the new sessions of a trigger that
    /// `added_by`'s agent added, with `max_mode` kept: without one, from
    /// before Rho kept it, the mode that session was last in, or the
    /// strictest when no one knows. `None` for no limit, as for a person's
    /// or in Bypass.
    pub(crate) fn mode_limit(
        &self,
        added_by: Option<&SessionId>,
        max_mode: Option<ModeCap>,
    ) -> Option<ModeCap> {
        let session = added_by?;
        let last_mode = || {
            let rights = self.0.host.rights(session);
            rights.map_or(ModeCap::STRICTEST, |rights| rights.mode)
        };
        let limit = max_mode.unwrap_or_else(last_mode);
        (!limit.allows(PermissionMode::Bypass)).then_some(limit)
    }

    /// The trigger `name`, as it was set.
    pub(crate) fn get(&self, name: &str) -> Result<Saved, Refused> {
        self.readable()?;
        self.book().saved(name)
    }

    /// The folder a trigger that sends to `target` runs its check in.
    pub(crate) fn folder(&self, target: &TriggerTarget) -> Result<PathBuf, Refused> {
        match target {
            TriggerTarget::Session { session } => {
                self.0.host.folder(session).map_err(Refused::Session)
            }
            TriggerTarget::Workspace { path } if path.is_absolute() && path.is_dir() => {
                Ok(path.clone())
            }
            TriggerTarget::Workspace { path } => Err(Refused::Session(format!(
                "{} is not a folder",
                path.display()
            ))),
            _ => Err(Refused::UnknownKind),
        }
    }

    /// `trigger`'s check, if it has one, as it runs in `folder` for a trigger
    /// `added_by` a session's agent or a person.
    pub(crate) async fn check_of(
        &self,
        trigger: &Trigger,
        folder: &Path,
        added_by: Option<&SessionId>,
    ) -> Result<Option<ProcessExecution>, Refused> {
        let Some(command) = &trigger.check else {
            return Ok(None);
        };
        let adder = self.rights(added_by)?;
        Ok(Some(self.execution(command, folder, adder.as_ref()).await))
    }

    async fn execution(
        &self,
        command: &str,
        folder: &Path,
        adder: Option<&Rights>,
    ) -> ProcessExecution {
        let environment = self.0.host.check_environment(adder).await;
        check::execution(command, folder, environment)
    }

    pub(crate) fn remove(&self, name: &str) -> Result<(), Refused> {
        self.change(|book| book.remove(name))
    }

    pub(crate) fn pause(&self, name: &str, paused: bool, by: By<'_>) -> Result<(), Refused> {
        match by {
            By::Agent(session) if paused && self.book().belongs_to(name, session) => {
                self.rights(Some(session))?;
            }
            By::Person | By::Agent(_) => {
                let act = if paused { Act::End } else { Act::Run };
                self.permit(by, act, &self.get(name)?.trigger.target)?;
            }
        }
        self.change(|book| book.pause(name, paused, by, unix_now_secs()))
    }

    /// Resumes the trigger a person `allowed` the agent of `session` to,
    /// unless it changed since.
    pub(crate) fn resume_allowed(
        &self,
        allowed: &Saved,
        session: &SessionId,
    ) -> Result<(), Refused> {
        let by = By::Agent(session);
        self.permit(by, Act::Run, &allowed.trigger.target)?;
        self.change(|book| {
            book.is_still(allowed)?;
            let name = &allowed.trigger.name;
            book.pause(name, /*paused*/ false, by, unix_now_secs())
        })
    }

    /// Runs the trigger `name` now for a person, with `text` in place of its
    /// check, and says which session has the run once there is one. They are
    /// not held up by a session that could not be opened before.
    pub(crate) async fn run(
        &self,
        name: &str,
        text: Option<&str>,
    ) -> Result<TriggerRunAnswer, Refused> {
        let target = self.get(name)?.trigger.target;
        self.run_with(name, &target, |book, max_bytes, now| {
            book.end_wait(name);
            book.run(name, text, max_bytes, now)
        })
        .await
    }

    /// Runs the trigger a person `allowed` a run of, unless it changed since.
    pub(crate) async fn run_allowed(&self, allowed: &Saved) -> Result<TriggerRunAnswer, Refused> {
        let Trigger { name, target, .. } = &allowed.trigger;
        self.run_with(name, target, |book, max_bytes, now| {
            book.is_still(allowed)?;
            book.run(name, /*text*/ None, max_bytes, now)
        })
        .await
    }

    /// Has `start` start a run of the trigger `name`, which sends to
    /// `target`, given the most bytes it may bring and the time.
    async fn run_with(
        &self,
        name: &str,
        target: &TriggerTarget,
        start: impl Fn(&mut Book, usize, u64) -> Result<Step, Refused>,
    ) -> Result<TriggerRunAnswer, Refused> {
        let started = unix_now_secs();
        let max_bytes = self.0.host.max_output_bytes();
        // Asked before a session may hear of the run, whose own turn would
        // make it busy.
        let busy = match target {
            TriggerTarget::Session { session } => self.is_busy(session),
            _ => false,
        };
        match self.change(|book| start(book, max_bytes, started))? {
            Step::Waits(name) => self.tell_arrived(&name),
            Step::Check(check) => match self.check(check).await? {
                Checked::Waits => {}
                Checked::Nothing => return Ok(TriggerRunAnswer::NothingNew),
            },
        }
        self.session_of_run(name, started, busy).await
    }

    fn is_busy(&self, session: &SessionId) -> bool {
        let state = self.0.host.state(session);
        state.is_some_and(JobState::in_progress)
    }

    /// The session that has the run of `name` started at `since`, waiting
    /// for one to be opened for it. `busy` says whether the one it always
    /// goes to was in a turn then.
    async fn session_of_run(
        &self,
        name: &str,
        since: u64,
        busy: bool,
    ) -> Result<TriggerRunAnswer, Refused> {
        let given_up = tokio::time::sleep(HEAR_OF_OPENING);
        tokio::pin!(given_up);
        loop {
            let changed = self.changed();
            let placed = self.book().placed(name, since)?;
            let placed = match placed {
                Placed::Unheard(session) if self.0.host.is_loaded(&session) => Placed::In(session),
                placed => placed,
            };
            let session = match placed {
                Placed::NotOpened(message) => return Err(Refused::Session(message)),
                Placed::In(session) if busy && self.book().waits(name) => {
                    let session = Some(session);
                    return Ok(TriggerRunAnswer::Waiting { session });
                }
                Placed::In(session) => return Ok(TriggerRunAnswer::Started { session }),
                Placed::Nowhere { last: Some(last) } if self.is_busy(&last) => {
                    return Ok(TriggerRunAnswer::Waiting { session: None })
                }
                Placed::Unheard(session) => Some(session),
                Placed::Nowhere { .. } => None,
            };
            tokio::select! {
                () = changed => {}
                () = &mut given_up => return Ok(TriggerRunAnswer::Waiting { session }),
            }
        }
    }

    /// What `command` prints in `folder`, for a trigger of the agent with the
    /// rights `adder`, or of a person.
    async fn output_of(
        &self,
        command: &str,
        folder: &Path,
        adder: Option<&Rights>,
    ) -> Result<String, String> {
        check::run(&self.execution(command, folder, adder).await).await
    }

    /// Runs `check`; what it finds new waits for a session.
    pub(crate) async fn check(&self, check: Check) -> Result<Checked, Refused> {
        let printed = match self.rights(check.added_by.as_ref()) {
            Ok(adder) => {
                self.output_of(&check.command, &check.folder, adder.as_ref())
                    .await
            }
            // Never without the limits of a session that had some.
            Err(unknown) => Err(unknown.to_string()),
        };
        let max_bytes = self.0.host.max_output_bytes();
        self.book().check_ended(&check);
        self.tell_changed();
        let checked = self.record(|book| book.checked(&check, printed, max_bytes, unix_now_secs()));
        if checked == Ok(Checked::Waits) {
            self.tell_arrived(&check.name);
        }
        checked
    }

    /// Starts what is due: the check to run, and how long until the clock
    /// is to be looked at again, forever when nothing is timed.
    pub(crate) fn look(&self) -> (Option<Check>, Option<Duration>) {
        let now = unix_now_secs();
        let mut book = self.book();
        let (step, next) = book.look(now, &chrono::Local);
        drop(book);
        if matches!(step, Some(Step::Waits(_))) {
            self.save_newest();
        }
        let check = match step {
            Some(Step::Check(check)) => Some(check),
            Some(Step::Waits(name)) => {
                self.tell_arrived(&name);
                self.tell_changed();
                None
            }
            None => None,
        };
        let wait = next.map(|next| Duration::from_secs(next.saturating_sub(now)).min(CLOCK_LOOK));
        (check, wait)
    }

    /// What keeps triggers from running and is to be told now, each once: it
    /// is saved that it was told.
    pub(crate) fn take_held(&self) -> Vec<HeldTrigger> {
        let held = self.book().take_held();
        if !held.is_empty() {
            self.save_newest();
        }
        held
    }

    /// Saves where each trigger's clock stands as the daemon stops, which a
    /// check that found nothing leaves unsaved.
    pub(crate) fn save_clocks(&self) {
        let is_empty = self.book().is_empty();
        if !is_empty {
            self.save_newest();
        }
    }

    /// The runs that wait for a session.
    pub(crate) fn undelivered(&self) -> Vec<Undelivered> {
        self.book().undelivered()
    }

    /// The session of `run` is about to be opened; `None` if it isn't to be
    /// any more.
    pub(crate) fn opening(&self, run: &Undelivered) -> Option<Opening> {
        self.record(|book| book.opening(run, unix_now_secs()))
    }

    /// What came of `opening`, for the run of `name`.
    pub(crate) fn opened(&self, name: &str, opening: Opening, opened: Opened) {
        let is_there = matches!(opened, Opened::Session(_));
        let heard = self.record(|book| book.opened(name, opening, opened, unix_now_secs()));
        if is_there && heard {
            self.tell_arrived(name);
        }
    }

    /// The session of the run of `name`, busy before, is to be opened again.
    pub(crate) fn retry(&self, name: &str, opening: Opening) {
        self.record(|book| book.retry(name, opening));
    }

    /// The runs that wait for `session`, for its turn to read. Waits for the
    /// disk: call without the delivery lock.
    pub(super) fn take(&self, session: &SessionId) -> Vec<Run> {
        // Asked at each step of each turn.
        if !self.book().waits_for(session) {
            return Vec::new();
        }
        // No turn may read a run before it is saved that its session did.
        self.change(|book| Ok(book.take(session, unix_now_secs())))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "could not take trigger runs");
                Vec::new()
            })
    }

    /// No turn read `runs`.
    pub(super) fn give_back(&self, runs: &[Run]) {
        self.record(|book| book.give_back(runs));
    }

    /// The turn of `session` is about to be offered runs.
    pub(super) fn offered(&self, session: &SessionId) {
        self.0.reading.offered(session);
    }

    /// The turn of `session` read `runs`.
    pub(super) fn read(&self, session: &SessionId, runs: Vec<Run>) {
        self.taken(session, &self.0.reading.read(session, runs));
    }

    /// `session` was saved with all its turn read so far.
    pub(super) fn session_saved(&self, session: &SessionId) {
        self.taken(session, &self.0.reading.saved(session));
    }

    fn taken(&self, session: &SessionId, runs: &[Run]) {
        // Asked at each save of each session.
        if !runs.is_empty() {
            self.record(|book| book.taken(session, runs));
        }
    }

    /// The turn of `session` under way ended so.
    pub(super) fn turn_ended(&self, session: &SessionId, turn: &RunTurn) {
        self.taken(session, &self.0.reading.ended(session));
        // Asked at the end of each turn.
        if self.book().is_read_in(session) {
            self.record(|book| book.turn_ended(session, turn));
        }
    }

    /// Finds the runs whose turn was cut off as Rho last stopped, which their
    /// sessions' jobs say. Call once, as Rho starts, before any is continued.
    pub(crate) fn find_cut_off(&self) {
        for session in self.sessions() {
            if let Some(turn) = self.0.host.cut_off_turn(&session) {
                self.turn_ended(&session, &RunTurn::CutOff(turn));
            }
        }
    }

    /// Rho continues `turn`, which its stop cut off: how that ends is how the
    /// turn ended for the runs it read.
    pub(crate) fn continued(&self, turn: &TurnId) {
        self.record(|book| book.continued(turn));
    }

    /// `by` sent `session` a message: after a person's, its agent may add
    /// triggers again, and after one of an agent that may not, it may not
    /// either.
    pub(crate) fn spoke(&self, by: By<'_>, session: &SessionId) {
        self.record(|book| book.spoke(by, session));
        self.save_mark(session);
    }

    /// Whether what `session` does goes back to a trigger's run, which no
    /// person's message ended since.
    pub(crate) fn is_triggered(&self, session: &SessionId) -> bool {
        self.book().is_triggered(session)
    }

    /// `session` reads a message that [went back](Self::is_triggered) to a
    /// trigger's run as it was sent, whatever its sender did since.
    pub(crate) fn reads_triggered(&self, session: &SessionId) {
        self.record(|book| book.reads_triggered(session));
        self.save_mark(session);
    }

    /// The triggers the agent of `session` added end; those a person added
    /// stay.
    pub(crate) fn end_added_by(&self, session: &SessionId) {
        self.record(|book| book.end_added_by(session));
    }

    /// `session` was deleted, and its triggers go with it.
    pub(crate) fn forget(&self, session: &SessionId) {
        self.record(|book| book.forget(session, unix_now_secs()));
    }

    /// Every session a trigger names.
    pub(crate) fn sessions(&self) -> Vec<SessionId> {
        self.book().sessions().into_iter().collect()
    }

    /// The triggers as they stand.
    pub(crate) fn list(&self) -> TriggerList {
        // Off the lock: some that hold what the host reads look here.
        let book = self.book().clone();
        let state = |session: &SessionId| self.0.host.state(session);
        let mut list = book.listed(unix_now_secs(), &chrono::Local, state);
        for listed in &mut list.triggers {
            let TriggerTarget::Workspace { .. } = listed.trigger.target else {
                continue;
            };
            let Some(run) = &mut listed.last_run else {
                continue;
            };
            let max_mode = book.max_mode(&listed.trigger.name);
            let limit = self.mode_limit(listed.added_by.as_ref(), max_mode);
            run.mode_limit = limit
                // A mode the trigger names is within its limit, and is why.
                .filter(|_| listed.trigger.permission_mode.is_none())
                .filter(|limit| self.0.host.asks_in(&run.session) == Some(*limit))
                .map(|limit| limit.0.into());
        }
        list
    }

    /// The triggers as they stand, and each later change while someone
    /// publishes them ([`Self::publish`]).
    pub(crate) fn follow(&self) -> Result<watch::Receiver<Arc<TriggerList>>, Refused> {
        self.readable()?;
        let followed = self.0.list.subscribe();
        self.publish();
        // Whoever publishes may have waited for a first follower.
        self.tell_changed();
        Ok(followed)
    }

    /// Refuses when the state file could not be read, whose triggers must
    /// not look like none.
    pub(crate) fn readable(&self) -> Result<(), Refused> {
        match &self.0.store {
            Ok(_) => Ok(()),
            Err(why) => Err(Refused::Unreadable(why.clone())),
        }
    }

    pub(crate) fn followed(&self) -> bool {
        self.0.list.receiver_count() > 0
    }

    /// Tells the followers how the triggers stand, if that changed.
    pub(crate) fn publish(&self) {
        self.0.list.send_if_modified(|current| {
            let next = self.list();
            let differs = **current != next;
            if differs {
                *current = Arc::new(next);
            }
            differs
        });
    }

    /// Holds the next write of the state file until the sender is dropped.
    /// The receiver hears that it began.
    #[cfg(test)]
    pub(crate) fn hold_next_save(
        &self,
    ) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
        let (began, begins) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        *self.0.held_save.lock().unwrap() = Some((began, held));
        (begins, release)
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
