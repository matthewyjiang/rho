//! Taking the place of an old server's service, and giving it back.
//!
//! In between, the service stays enabled while the daemon's listen record
//! has its address too ([`Stage::Both`]). Whichever starts then serves it, so
//! a machine that goes down at any point here comes back reachable. The next
//! start finishes the move; if that one ends early as well, the start after
//! it gives the address back to the service before the daemon listens.

use std::{
    io,
    net::{SocketAddr, TcpListener},
    sync::Arc,
    time::Duration,
};

use anyhow::Context as _;
use rho_providers::credentials::CredentialStoreBackend;
use tokio::time::Instant;

use super::{blocked, check::Reason, checked_now, OwnStore};
use crate::{
    app::{
        daemon_http::end_set_up_bridge,
        daemon_listen::{
            changes::{self, Undo},
            record::{self, ListenAddress, ListenRecord, Serves},
            NetworkHandle,
        },
        mcp_server::Settings,
    },
    daemon::{
        own_service::{Daemon, OwnService},
        replaced_services::{self, Held, Move, Stage},
        DaemonPaths, ServiceFiles,
    },
    daemon_service,
};

/// How long the daemon tries to listen on the address of a service it told to
/// stop, before the service gets it back.
//
// Tripwire: an old MCP server gave its address up 0.03 s after it was told to
// stop, and the daemon tries one it could not listen on again every second.
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(10);

/// Interval between looks whether the address is free, each one bind.
const HANDOVER_POLL_INTERVAL: Duration = Duration::from_millis(20);

/// An old server whose place the daemon can take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Ready {
    /// [`ServiceFiles::unit`].
    pub(super) service: String,
    pub(super) listen: ListenAddress,
    pub(super) store: CredentialStoreBackend,
    pub(super) mcp: Settings,
}

/// The points at which the proof of this ends rho (`end_after`).
#[derive(Clone, Copy, Debug)]
enum Step {
    Noted,
    Recorded,
    Stopped,
    Listening,
    Removed,
}

/// What a move works on.
#[derive(Clone)]
pub(super) struct Mover {
    paths: DaemonPaths,
    service: OwnService,
    network: NetworkHandle,
    /// Shared with the blocking work, which goes on after a restart drops the
    /// rest, so that whoever holds the moves next finds it done.
    _held: Option<Arc<Held>>,
}

impl Mover {
    pub(super) fn new(paths: &DaemonPaths, network: &NetworkHandle) -> anyhow::Result<Self> {
        Ok(Self {
            paths: paths.clone(),
            service: OwnService::of(paths)?,
            network: network.clone(),
            _held: None,
        })
    }

    fn holding(&self, held: Held) -> Self {
        Self {
            _held: Some(Arc::new(held)),
            ..self.clone()
        }
    }

    /// Serves the address of `ready` in its place, or leaves it as it was.
    /// An error leaves the move unfinished.
    pub(super) async fn take(&self, ready: Ready, own_store: OwnStore) -> anyhow::Result<()> {
        let address = ready.listen.address;
        let service = ready.service.clone();
        let begun = self.blocking(move |mover| mover.begin(&ready, &own_store));
        let Some(held) = begun.await? else {
            return Ok(());
        };
        self.holding(held).hand_over(&service, address).await
    }

    /// Finishes the moves an earlier daemon left unfinished, but for those
    /// whose address this machine does not have now, as before a VPN is up.
    pub(super) async fn resume(&self) -> anyhow::Result<()> {
        // Most times there is none, and only this daemon begins one.
        let any = |mover: &Self| {
            let replaced = replaced_services::read(&mover.paths)?;
            let any = replaced.unsettled().next().is_some();
            Ok(any)
        };
        if !self.blocking(any).await? {
            return Ok(());
        }
        let (held, unfinished) = self
            .blocking(|mover| {
                let held = replaced_services::hold(&mover.paths)?;
                Ok((held, mover.unfinished()?))
            })
            .await?;
        let mover = self.holding(held);
        let mut failed = Vec::new();
        for Move {
            service, address, ..
        } in unfinished
        {
            if crate::app::daemon_http::reached::has_address(address.ip()) {
                // Another may be the only way to this machine.
                let done = mover.hand_over(&service, address).await;
                failed.extend(done.err().map(|error| format!("{error:#}")));
            }
        }
        anyhow::ensure!(failed.is_empty(), failed.join("; "));
        Ok(())
    }

    /// The moves to finish. One that ended before the record named its address
    /// is none: its service serves on. Its caller holds the moves.
    fn unfinished(&self) -> anyhow::Result<Vec<Move>> {
        if let Err(error) = remove_closed(&self.paths, &self.service) {
            let error = format!("{error:#}");
            tracing::warn!(%error, "could not remove an older rho service yet");
        }
        let replaced = replaced_services::read(&self.paths)?;
        let record = record::read(&self.paths.state_dir)?.unwrap_or_default();
        let (named, unnamed): (Vec<_>, Vec<_>) = replaced
            .unfinished()
            .cloned()
            .partition(|there| record.names(there.address));
        let given_back = each(unnamed, |there| {
            self.start(&self.service.old_service(&there.service))?;
            self.service
                .note_replaced(|replaced| replaced.forget(&there.service))
        });
        if let Err(error) = given_back {
            let error = format!("{error:#}");
            tracing::warn!(%error, "could not have an older rho service serve again yet");
        }
        Ok(named)
    }

    /// Notes the move, and has the listen record name the address. `None`
    /// where `ready` no longer holds, as a person changed something meanwhile.
    fn begin(&self, ready: &Ready, own_store: &OwnStore) -> anyhow::Result<Option<Held>> {
        let held = replaced_services::hold(&self.paths)?;
        let (checked, _) = checked_now(&self.paths, own_store)?;
        if !checked.iter().any(|(_, now)| now.as_ref() == Ok(ready)) {
            return Ok(None);
        }
        let files = self.service.old_service(&ready.service);
        replaced_services::keep_copy(&self.paths, &files)?;
        let address = ready.listen.address;
        let stage = Stage::Both {
            starts: 0,
            had_moved: false,
        };
        self.note(&ready.service, address, stage)?;
        end_after(&self.paths, Step::Noted);
        let added = record::change(&self.paths.state_dir, |record| {
            add(record, ready, own_store())
        });
        if let Err(error) = added {
            // Nothing was tried, so a later look may.
            self.service
                .note_replaced(|replaced| replaced.forget(&ready.service))?;
            return Err(error);
        }
        end_after(&self.paths, Step::Recorded);
        Ok(Some(held))
    }

    /// Has the daemon listen on `address`, which the record names, in place
    /// of `service`, and removes that; or has the service serve it again.
    async fn hand_over(&self, service: &str, address: SocketAddr) -> anyhow::Result<()> {
        let files = self.service.old_service(service);
        let reason = match self.listen_instead(&files, address).await {
            Ok(()) => {
                end_after(&self.paths, Step::Listening);
                // Again, as Windows can add a rule once a program listens.
                match blocked(address).await? {
                    None => return self.finish(files, address).await,
                    Some(reason) => reason,
                }
            }
            Err(error) => Reason::NotListening(address, format!("{error:#}")),
        };
        tracing::warn!(service, %reason, "an older rho service stays as it was");
        self.give_back(files, address, reason.to_string()).await
    }

    async fn listen_instead(
        &self,
        files: &ServiceFiles,
        address: SocketAddr,
    ) -> anyhow::Result<()> {
        let paused = self.blocking({
            let files = files.clone();
            move |mover| {
                // Gone where an earlier daemon got that far.
                if files.definition.exists() {
                    files.pause()?;
                    end_set_up_bridge(&files)?;
                }
                end_after(&mover.paths, Step::Stopped);
                Ok(())
            }
        });
        let (paused, listening) = tokio::join!(paused, self.listen(address));
        listening?;
        // The address is rho's now; removing the service stops it again.
        if let Err(error) = paused {
            let error = format!("{error:#}");
            tracing::warn!(service = %files.unit, %error, "could not stop an older rho service that gave up its address");
        }
        Ok(())
    }

    /// Resolves once the daemon listens on `address`, which someone else may
    /// be about to give up.
    async fn listen(&self, address: SocketAddr) -> anyhow::Result<()> {
        let deadline = Instant::now() + HANDOVER_TIMEOUT;
        let mut applied = false;
        loop {
            if self.listens_on(address) {
                return Ok(());
            }
            if !applied {
                match TcpListener::bind(address) {
                    Ok(free) => {
                        drop(free);
                        self.network.apply().await?;
                        applied = true;
                        continue;
                    }
                    Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
                    Err(error) => return Err(error.into()),
                }
            }
            if Instant::now() >= deadline {
                anyhow::bail!(self.problem(address).unwrap_or_else(|| {
                    format!("still in use after HANDOVER_TIMEOUT ({HANDOVER_TIMEOUT:?})")
                }));
            }
            tokio::time::sleep(HANDOVER_POLL_INTERVAL).await;
        }
    }

    fn listens_on(&self, address: SocketAddr) -> bool {
        self.network.report().is_some_and(|network| {
            network
                .addresses
                .iter()
                .any(|there| there.listening && there.address.parse() == Ok(address))
        })
    }

    fn problem(&self, address: SocketAddr) -> Option<String> {
        let there = self.network.report()?.addresses.into_iter();
        there
            .filter(|there| there.address.parse() == Ok(address))
            .find_map(|there| there.problem)
    }

    /// Removes the service, now that the daemon serves its address.
    async fn finish(&self, files: ServiceFiles, address: SocketAddr) -> anyhow::Result<()> {
        self.blocking(move |mover| {
            files
                .retire()
                .with_context(|| format!("could not remove {}", files.unit))?;
            end_after(&mover.paths, Step::Removed);
            mover.note(&files.unit, address, Stage::Moved)?;
            tracing::info!(service = %files.unit, %address, "rho took the place of an older service");
            Ok(())
        })
        .await
    }

    /// Has the service serve `address` again. Where it does not start, the
    /// record names the address again, so that both keep trying.
    async fn give_back(
        &self,
        files: ServiceFiles,
        address: SocketAddr,
        reason: String,
    ) -> anyhow::Result<()> {
        let changed = self.network.change(move |record| {
            let before = record.clone();
            remove(record, address);
            Ok((before, record.clone()))
        });
        let ((before, after), _) = match changed.await {
            Ok(changed) => changed,
            Err(error) => {
                // Rho does not listen there, whatever the record says.
                self.blocking(move |mover| mover.start(&files)).await?;
                return Err(error);
            }
        };
        let started = self.blocking(move |mover| {
            mover.start(&files)?;
            mover.note(&files.unit, address, Stage::failed(reason))
        });
        if let Err(error) = started.await {
            let put_back = self.network.change(move |record| {
                if *record == after {
                    *record = before;
                }
                Ok(())
            });
            put_back.await?;
            return Err(error);
        }
        Ok(())
    }

    /// Has the old service run as it did.
    fn start(&self, files: &ServiceFiles) -> anyhow::Result<()> {
        replaced_services::restore(&self.paths, files)?;
        files
            .start()
            .with_context(|| format!("could not start {} again", files.unit))
    }

    fn note(&self, service: &str, address: SocketAddr, stage: Stage) -> anyhow::Result<()> {
        self.service
            .note_replaced(|replaced| replaced.set(service, address, stage))
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let mover = self.clone();
        tokio::task::spawn_blocking(move || work(&mover)).await?
    }
}

/// Has `record` serve the address of `ready` as its server does.
fn add(
    record: &mut Option<ListenRecord>,
    ready: &Ready,
    own_store: CredentialStoreBackend,
) -> anyhow::Result<()> {
    // The daemon's own by name would not follow the daemon to another.
    let chosen = (ready.store != own_store).then_some(ready.store);
    let record = changes::begun(record, chosen);
    let address = ready.listen.address;
    anyhow::ensure!(
        record.credential_store.unwrap_or(own_store) == ready.store,
        Reason::OtherStore
    );
    anyhow::ensure!(!record.names(address), "rho was to listen there already");
    if ready.listen.serves.mcp() {
        if !record.serves(Serves::mcp) {
            record.mcp = ready.mcp.clone();
        }
        anyhow::ensure!(record.mcp == ready.mcp, Reason::OtherTerms);
    }
    record.addresses.push(ready.listen.clone());
    Ok(())
}

/// Has `record` no longer serve `address`.
fn remove(record: &mut Option<ListenRecord>, address: SocketAddr) {
    let Some(there) = record else { return };
    there.addresses.retain(|entry| entry.address != address);
    if !there.serves(Serves::mcp) {
        there.mcp = Settings::default();
    }
    // One that names a store stays, as it may have before: the tokens there
    // are what devices come back with.
    if *there == ListenRecord::default() {
        *record = None;
    }
}

/// Before a starting daemon listens: gives back what it must no longer try
/// ([`replaced_services::ReplacedServices::count_start`]). Blocking.
pub(in crate::app) fn count_start(paths: &DaemonPaths) -> anyhow::Result<()> {
    if replaced_services::read(paths)?.unsettled().next().is_none() {
        return Ok(());
    }
    let service = OwnService::of(paths)?;
    // A command that changes an old service may be what started this daemon,
    // and wait for it.
    let Some(_held) = replaced_services::try_hold(paths)? else {
        return Ok(());
    };
    let closed = remove_closed(paths, &service);
    let mut given_up = Vec::new();
    service.note_replaced(|replaced| given_up = replaced.count_start())?;
    each(given_up, |there| {
        let reason = Reason::NotListening(
            there.address,
            "it ended twice before it was done".to_owned(),
        );
        tracing::warn!(service = %there.service, %reason, "an older rho service gets its address back");
        return_address(paths, &service, there)?;
        let stage = Stage::failed(reason.to_string());
        service.note_replaced(|replaced| replaced.set(&there.service, there.address, stage))
    })?;
    closed
}

/// Does `act` for each of `moves`, also after one failed, as another may be
/// the only way to this machine. Fails with what failed.
fn each(moves: Vec<Move>, mut act: impl FnMut(&Move) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let failed = moves.iter().filter_map(|there| act(there).err());
    let failed: Vec<String> = failed.map(|error| format!("{error:#}")).collect();
    anyhow::ensure!(failed.is_empty(), failed.join("; "));
    Ok(())
}

/// Has the old service of `there` serve its address from the next start of
/// either on, and the record no longer name it.
fn return_address(paths: &DaemonPaths, service: &OwnService, there: &Move) -> anyhow::Result<()> {
    let files = service.old_service(&there.service);
    replaced_services::restore(paths, &files)?;
    // Before the record changes, which keeps the address served if this fails.
    files
        .start()
        .with_context(|| format!("could not start {} again", files.unit))?;
    record::change(&paths.state_dir, |record| {
        remove(record, there.address);
        Ok(())
    })
}

/// Has the services rho took the place of start again with the next login or
/// boot, as an older rho is about to run, which may not serve their
/// addresses. The daemon serves them until it ends. Blocking.
pub(super) fn prepare_older(paths: &DaemonPaths) -> anyhow::Result<()> {
    // First, as a move may be about to finish.
    let _held = replaced_services::hold(paths)?;
    for_older(paths, |service, there| {
        if there.stage == Stage::Moved {
            // Before the rest, so that a rho that stays after all finishes it.
            let stage = Stage::Both {
                starts: 0,
                had_moved: true,
            };
            service.note_replaced(|replaced| replaced.set(&there.service, there.address, stage))?;
        }
        let files = service.old_service(&there.service);
        replaced_services::restore(paths, &files)?;
        files
            .enable()
            .with_context(|| format!("could not enable {}", files.unit))?;
        tracing::info!(service = %there.service, "an older rho is to run, so its service is back");
        Ok(())
    })
}

/// Has the services rho took the place of serve their addresses again, which
/// the daemon just gave up for an older rho to run. Blocking.
pub(super) fn leave_to_older(paths: &DaemonPaths) -> anyhow::Result<()> {
    let _held = replaced_services::hold(paths)?;
    for_older(paths, |service, there| {
        return_address(paths, service, there)?;
        service.note_replaced(|replaced| replaced.forget(&there.service))?;
        tracing::info!(service = %there.service, "an older rho runs next, so its service serves again");
        Ok(())
    })
}

/// Has `bring_back` bring back each service whose address rho may serve, also
/// one that an earlier try got no further with. Those closed since go.
fn for_older(
    paths: &DaemonPaths,
    bring_back: impl Fn(&OwnService, &Move) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut moves = replaced_services::read(paths)?.moves;
    if moves.is_empty() {
        return Ok(());
    }
    let service = OwnService::of(paths)?;
    let closed = remove_closed(paths, &service);
    moves.retain(|there| matches!(there.stage, Stage::Moved | Stage::Both { .. }));
    each(moves, |there| bring_back(&service, there))?;
    closed
}

/// Before a caller that holds [`replaced_services::hold`]'s lock looks for a
/// saved service to start: removes those that a person closed. Blocking.
pub(in crate::app) fn settle_closed(paths: &DaemonPaths) -> anyhow::Result<()> {
    let moves = replaced_services::read(paths)?.moves;
    if moves.iter().all(|there| there.stage != Stage::Closed) {
        return Ok(());
    }
    remove_closed(paths, &OwnService::of(paths)?)
}

/// Removes the services that are [`Stage::Closed`], and forgets them.
fn remove_closed(paths: &DaemonPaths, service: &OwnService) -> anyhow::Result<()> {
    let mut closed = replaced_services::read(paths)?.moves;
    closed.retain(|there| there.stage == Stage::Closed);
    each(closed, |there| {
        let files = service.old_service(&there.service);
        // Gone where an earlier try got that far.
        if files.definition.exists() {
            // Task Scheduler may have started it meanwhile.
            files.pause()?;
            end_set_up_bridge(&files)?;
        }
        files
            .retire()
            .with_context(|| format!("could not remove {}", files.unit))?;
        service.note_replaced(|replaced| replaced.forget(&there.service))
    })
}

/// Turns rho's service off as a person asked ([`daemon_service::decline`]). An
/// old service whose move is unfinished runs on its own again, and one that
/// moved stays gone, also where it was back for an older rho. One for which
/// that fails is tried again as the person asks again. Its caller holds
/// [`replaced_services::hold`]'s lock, and had the listen record name no
/// address meanwhile. Blocking.
pub(in crate::app) fn decline(paths: &DaemonPaths, daemon: Daemon) -> anyhow::Result<()> {
    let settle = || {
        if replaced_services::read(paths)?.unsettled().next().is_none() {
            return Ok(());
        }
        let service = OwnService::of(paths)?;
        let mut unfinished = Vec::new();
        service.note_replaced(|replaced| {
            replaced.close_moved();
            unfinished = replaced.unfinished().cloned().collect();
        })?;
        let closed = remove_closed(paths, &service);
        each(unfinished, |there| {
            return_address(paths, &service, there)?;
            service.note_replaced(|replaced| replaced.forget(&there.service))
        })?;
        closed
    };
    let settled = settle();
    // Also where that failed: it is what the person asked for.
    daemon_service::decline(paths, daemon)?;
    settled
}

/// A move that ended for a command to change or remove the old service.
pub(super) struct BrokenOff {
    files: ServiceFiles,
    /// What rho served its address by, where the service did not start again.
    only_rho: Option<(Move, Undo)>,
}

/// Breaks off an unfinished move of the old service `unit`, which its caller
/// is about to change or remove: the service serves its address again, and the
/// record no longer names it. Nobody moves it until the lock this returns
/// drops. Blocking.
pub(super) fn break_off(
    paths: &DaemonPaths,
    unit: &str,
) -> anyhow::Result<(Held, Option<BrokenOff>)> {
    let held = replaced_services::hold(paths)?;
    settle_closed(paths)?;
    let replaced = replaced_services::read(paths)?;
    let Some(there) = replaced.unfinished().find(|there| there.service == unit) else {
        return Ok((held, None));
    };
    let service = OwnService::of(paths)?;
    let files = service.old_service(unit);
    if let Err(error) = replaced_services::restore(paths, &files) {
        // Rho serves the address until its caller changed the record.
        let error = format!("{error:#}");
        tracing::warn!(service = unit, %error, "could not bring an older rho service back");
        return Ok((held, None));
    }
    // One that does not start is what its caller may be about to repair.
    let started = files.start();
    let undo = record::change(&paths.state_dir, |record| {
        Undo::of(record, |record| {
            remove(record, there.address);
            Ok(())
        })
    })?;
    service.note_replaced(|replaced| replaced.forget(unit))?;
    let only_rho = started.err().map(|error| {
        tracing::warn!(service = unit, %error, "could not start an older rho service again");
        (there.clone(), undo)
    });
    Ok((held, Some(BrokenOff { files, only_rho })))
}

impl BrokenOff {
    /// Starts the service again, now that a daemon that listened there gave
    /// the address up. Blocking.
    pub(super) fn start(&mut self) -> std::io::Result<()> {
        self.files.start()?;
        self.only_rho = None;
        Ok(())
    }

    /// Has rho serve the address again where the service does not, as its
    /// caller could not change that. Whether the record changed. Blocking.
    pub(super) fn put_back(self, paths: &DaemonPaths) -> anyhow::Result<bool> {
        let Some((there, undo)) = self.only_rho else {
            return Ok(false);
        };
        OwnService::of(paths)?.note_replaced(|replaced| {
            replaced.set(&there.service, there.address, there.stage.clone());
        })?;
        record::change(&paths.state_dir, |record| {
            undo.apply(record);
            Ok(())
        })?;
        Ok(true)
    }
}

/// Ends this process as if it was killed, where the first line of the file
/// `end-after` beside the moves names `step`, and removes that line. Only a
/// debug build does, for the proof that a move broken off anywhere leaves the
/// address served.
fn end_after(paths: &DaemonPaths, step: Step) {
    #[cfg(debug_assertions)]
    {
        let file = replaced_services::path(paths).with_file_name("end-after");
        let Ok(steps) = std::fs::read_to_string(&file) else {
            return;
        };
        let (first, rest) = steps.split_once('\n').unwrap_or((&steps, ""));
        if first == format!("{step:?}") && std::fs::write(&file, rest).is_ok() {
            std::process::exit(1);
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = (paths, step);
}

#[cfg(test)]
#[path = "takeover_tests.rs"]
mod tests;
