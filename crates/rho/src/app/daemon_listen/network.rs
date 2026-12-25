//! What the changes of the record, one after the other, made of it: what is
//! open, what runs behind it, and what is still being taken away.

use std::{
    net::{SocketAddr, TcpListener},
    sync::Arc,
};

use anyhow::Context as _;
use futures_util::{
    future::{join_all, BoxFuture},
    FutureExt as _,
};
use rho_sdk::CancellationToken;
use tokio::task::JoinSet;

use super::{
    address::{Left, Open},
    record::{self, ListenAddress, ListenRecord},
    recorded::Claim,
    services::{Services, Waits},
    Shared, ANSWER_TIMEOUT, CLOSE_TIMEOUT, TRY_TIMEOUT, WAITS,
};
use crate::{
    app::daemon_http::hosted::AddressEnd,
    daemon::{Ending, Shutdown},
};

pub(super) struct Network {
    services: Services,
    open: Vec<Open>,
    /// Addresses being taken away, until they gave up their sockets.
    leaving: Vec<Open>,
    /// Sockets for the addresses to come: those the daemon this one
    /// restarted from listened on, and those of addresses being changed.
    handed: Vec<TcpListener>,
    /// Ending the connections of addresses taken away.
    closing: JoinSet<()>,
}

/// A change that was made, and what is left of it to wait for.
pub(super) struct Followed {
    /// Resolves once each address new to it was tried.
    tried: BoxFuture<'static, ()>,
    /// The places in the bridge's record of the addresses taken away.
    gone: Vec<Claim>,
    applied: Applied,
}

/// Cancels as it drops, so also where the change it is of is cut short.
struct Applied(CancellationToken);

impl Drop for Applied {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Followed {
    /// Waits until each new address was tried, then takes those that are gone out
    /// of the bridge's record: only then, so that one whose socket another
    /// address took over stays in it throughout. Waits at most
    /// [`TRY_TIMEOUT`] for each, which go on after that. The connections the
    /// change closes have [`ANSWER_TIMEOUT`] from its end on.
    pub(super) async fn settle(self, shared: &Shared) {
        let Self {
            tried,
            gone,
            applied: _applied,
        } = self;
        if tokio::time::timeout(TRY_TIMEOUT, tried).await.is_err() {
            tracing::warn!(
                "no longer waiting for an address to be listened on after TRY_TIMEOUT ({TRY_TIMEOUT:?}); another process may hold the lock of the bridge's record"
            );
        }
        if gone.is_empty() {
            return;
        }
        let removed = shared.recorded.remove(gone);
        if tokio::time::timeout(TRY_TIMEOUT, removed).await.is_err() {
            tracing::warn!(
                "no longer waiting to take back where the daemon listened after TRY_TIMEOUT ({TRY_TIMEOUT:?}); another process may hold the lock of the bridge's record"
            );
        }
    }
}

impl Network {
    /// Nothing open yet, with the sockets `handed` for the addresses to come.
    pub(super) fn new(services: Services, handed: Vec<TcpListener>) -> Self {
        Self {
            services,
            open: Vec::new(),
            leaving: Vec::new(),
            handed,
            closing: JoinSet::new(),
        }
    }

    /// Makes what is open what the record says; `None` where that does not
    /// read. Dropped at any point, it leaves every socket in `self`.
    pub(super) async fn follow_record(&mut self, shared: &Shared) -> Option<Followed> {
        let state_dir = shared.state_dir.clone();
        let read = tokio::task::spawn_blocking(move || record::read(&state_dir));
        let record = match read.await {
            Ok(Ok(record)) => record,
            Err(error) => {
                tracing::error!(%error, "reading where to listen broke off");
                return None;
            }
            Ok(Err(unread)) => {
                tracing::warn!("not changing where the daemon listens: {unread}");
                if self.open.is_empty() {
                    shared.state.unread(&unread);
                }
                for open in &self.open {
                    let note = format!("changes are not applied: {unread}");
                    open.state.note(Some(note));
                }
                self.handed.clear();
                return None;
            }
        };
        let record = record.unwrap_or_default();
        let set = !record.addresses.is_empty();
        let applied = Applied(CancellationToken::new());
        let gone = self.take_away(shared, &record, &applied).await;
        let kept: Vec<_> = (self.open.iter())
            .filter(|open| open.is_served())
            .map(|open| open.entry.serves)
            .collect();
        let waits = match self.services.fit(&record, &kept, CLOSE_TIMEOUT).await {
            Ok(waits) => waits,
            Err(error) => {
                tracing::error!(%error, "starting what the addresses serve broke off");
                Waits::default()
            }
        };
        let asked: Vec<_> = record.addresses.iter().map(|entry| entry.address).collect();
        let mut kept = std::mem::take(&mut self.open);
        let mut tried = Vec::new();
        for entry in record.addresses {
            let open = match kept.iter().position(|open| open.entry == entry) {
                Some(at) => kept.swap_remove(at),
                None => {
                    let open = self.open(entry, &asked, shared);
                    tried.push(open.tried());
                    open
                }
            };
            let waits = waits.store || waits.mcp && open.entry.serves.mcp();
            open.state.note(waits.then(|| WAITS.to_owned()));
            self.open.push(open);
        }
        // Those of no address: closed.
        self.handed.clear();
        if set {
            let open = self.open.iter().map(|open| Arc::clone(&open.state));
            let mcp_store = self.services.mcp_store();
            shared.state.list(open.collect(), mcp_store);
        } else {
            shared.state.clear();
        }
        Some(Followed {
            tried: join_all(tried).map(drop).boxed(),
            gone,
            applied,
        })
    }

    /// Stops listening for each entry `record` does not have as it is, but for
    /// what devices are told ([`ListenAddress::listens_like`]). The
    /// socket stays for one it has on the same address, and the connections
    /// close once they are answered, for which they have [`ANSWER_TIMEOUT`]
    /// from `applied` on. Returns their places in the bridge's record.
    async fn take_away(
        &mut self,
        shared: &Shared,
        record: &ListenRecord,
        applied: &Applied,
    ) -> Vec<Claim> {
        let mut wanted: Vec<_> = record.addresses.iter().collect();
        // Those that are the same in full first, or one of two that differ in
        // what devices are told alone could stay in place of the other.
        let same: [fn(&ListenAddress, &ListenAddress) -> bool; 2] =
            [ListenAddress::eq, ListenAddress::listens_like];
        let mut left = std::mem::take(&mut self.open);
        for same in same {
            for mut open in std::mem::take(&mut left) {
                match wanted.iter().position(|entry| same(entry, &open.entry)) {
                    Some(at) => {
                        open.entry = wanted.swap_remove(at).clone();
                        self.open.push(open);
                    }
                    None => left.push(open),
                }
            }
        }
        self.leaving.extend(left);
        // What is left of `wanted` is new or changed.
        let mut gone = Vec::new();
        while let Some(open) = self.leaving.last_mut() {
            let left = open.stop().await;
            let asked = open.entry.address;
            self.leaving.pop();
            let Some(Left { socket, end, claim }) = left else {
                continue;
            };
            self.closing
                .spawn(close(end, applied.0.clone(), shared.shutdown.clone()));
            gone.push(claim);
            if wanted.iter().any(|entry| entry.address == asked) {
                self.handed.extend(socket);
            }
        }
        while self.closing.try_join_next().is_some() {}
        gone
    }

    /// Begins to serve `entry`, one of those `asked` for.
    fn open(&mut self, entry: ListenAddress, asked: &[SocketAddr], shared: &Shared) -> Open {
        let served = self.services.hosted().on(&entry).and_then(|served| {
            let backend = self.services.backend();
            let backend = backend.context("the daemon has no credential store for it")?;
            Ok((served, backend))
        });
        let handed = take_over(&mut self.handed, entry.address, asked);
        let recorded = shared.recorded.clone();
        Open::serve(entry, served, recorded, &shared.shutdown, handed)
    }

    /// Ends serving, as [`super::NetworkHandle::close`] says.
    pub(super) async fn close(&mut self, shared: &Shared) -> Vec<TcpListener> {
        // A stop never turns into a restart, so what would connect meanwhile
        // is refused at once.
        let handed_on = || shared.shutdown.ending() == Ending::Restart;
        let mut sockets = std::mem::take(&mut self.handed);
        let mut ends = Vec::new();
        let addresses = self.open.iter_mut().chain(&mut self.leaving);
        for left in join_all(addresses.map(Open::stop)).await {
            let Some(Left { socket, end, .. }) = left else {
                continue;
            };
            sockets.extend(socket);
            ends.push(end);
        }
        if !handed_on() {
            sockets.clear();
        }
        let bridge = self.services.hosted().bridge.as_ref();
        let closing = &mut self.closing;
        let settled = async {
            let connections = join_all(ends.iter().map(|end| end.drain.settle(CLOSE_TIMEOUT)));
            let redeems = async {
                match bridge {
                    Some(bridge) => bridge.settle(CLOSE_TIMEOUT).await,
                    None => 0,
                }
            };
            // Each ends within ANSWER_TIMEOUT.
            let taken_away = async { while closing.join_next().await.is_some() {} };
            let (connections, redeems, ()) = tokio::join!(connections, redeems, taken_away);
            connections.into_iter().sum::<usize>() + redeems
        };
        let withdrawn = tokio::time::timeout(CLOSE_TIMEOUT, async {
            tokio::join!(shared.recorded.withdraw(), shared.writes_ended());
        });
        let (left, withdrawn) = tokio::join!(settled, withdrawn);
        if withdrawn.is_err() {
            tracing::warn!(
                "no longer waiting to take back where the daemon listened after CLOSE_TIMEOUT ({CLOSE_TIMEOUT:?}); another process may hold the lock of the bridge's record"
            );
        }
        self.services.end(CLOSE_TIMEOUT).await;
        if left > 0 {
            tracing::warn!(
                left,
                "ending connections from other machines still under way after CLOSE_TIMEOUT ({CLOSE_TIMEOUT:?})"
            );
        }
        if !handed_on() {
            sockets.clear();
        }
        sockets
    }
}

/// Ends the connections of an address taken away ([`ANSWER_TIMEOUT`]).
async fn close(end: AddressEnd, applied: CancellationToken, shutdown: Shutdown) {
    let limit = async {
        tokio::select! {
            () = applied.cancelled() => {}
            () = shutdown.requested() => {}
        }
        tokio::time::sleep(ANSWER_TIMEOUT).await;
    };
    let left = end.take_away(limit).await;
    if left > 0 {
        tracing::warn!(
            left,
            "ending connections to an address no longer listened on, still under way after ANSWER_TIMEOUT ({ANSWER_TIMEOUT:?})"
        );
    }
}

/// The socket of `handed` for `address`, one of those `asked` for: the one
/// on it, or for port 0, which is any, one that no other of them names.
pub(super) fn take_over(
    handed: &mut Vec<TcpListener>,
    address: SocketAddr,
    asked: &[SocketAddr],
) -> Option<TcpListener> {
    let same = |a: SocketAddr, b: SocketAddr| (a.ip(), a.port()) == (b.ip(), b.port());
    let at = handed.iter().position(|socket| {
        socket.local_addr().is_ok_and(|local| {
            same(local, address)
                || address.port() == 0
                    && local.ip() == address.ip()
                    && !asked.iter().any(|other| same(local, *other))
        })
    })?;
    Some(handed.swap_remove(at))
}
