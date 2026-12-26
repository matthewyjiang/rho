//! One session's spend and tokens, kept up to date from the ledger's new rows.
//!
//! The first read of a session counts all its rows. Each later read looks
//! only at the rows recorded since, so a step costs what was added, not what
//! the session has spent so far. The ledger stays the only source: what the
//! new rows alone cannot settle has the session counted from its rows again.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use rho_protocol::TokenUsage;
use rusqlite::{Connection, OptionalExtension};

use super::{
    super::session_tokens::{join_tokens, request_tokens},
    open_ledger, priced_row, resolve_route_pricing, text_column, LedgerRows, PricedRow,
    ResolvedPrice, RoutePrices, RoutePricing, SpendTotals, UsageLedgerError, PRICED_COLUMNS,
};

/// What a session's requests cost and the tokens they used: both over the
/// same requests, so the two belong together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionUsage {
    pub(crate) spend: SpendTotals,
    pub(crate) tokens: TokenUsage,
}

impl SessionUsage {
    fn add(&mut self, row: &PricedRow<'_>) {
        self.spend += row.totals();
        self.tokens = join_tokens(self.tokens, request_tokens(&row.usage), u64::saturating_add);
    }
}

/// The sessions read so far, by id.
#[derive(Default)]
pub(crate) struct SessionSpends(Mutex<HashMap<String, SessionSpend>>);

impl SessionSpends {
    /// Usage of session `session_id` across every purpose (agent turns,
    /// compaction, titles, advisor, classifier) plus the requests of sessions
    /// it started directly, such as subagents. Each request is priced as
    /// [`load_spend_reports`](super::load_spend_reports) prices it, except
    /// that a route without its own price borrows only from the session's
    /// routes. A missing ledger has no usage.
    pub(crate) fn read(
        &self,
        path: &Path,
        session_id: &str,
        mut price_route: impl FnMut(&str, &str) -> RoutePricing,
    ) -> Result<SessionUsage, UsageLedgerError> {
        let Some(connection) = open_ledger(path)? else {
            return Ok(SessionUsage::default());
        };
        let snapshot = connection.unchecked_transaction()?;
        // Taken out while it is read, so a failed read forgets it.
        let mut known = self.sessions().remove(session_id);
        if let Some(session) = &mut known {
            if !session.still_priced(&mut price_route)
                || !session.catch_up(&snapshot, session_id)?
            {
                known = None;
            }
        }
        let session = match known {
            Some(session) => session,
            None => match SessionSpend::count(&snapshot, session_id, &mut price_route)? {
                Some(session) => session,
                None => return Ok(SessionUsage::default()),
            },
        };
        let totals = session.totals;
        self.sessions().insert(session_id.to_owned(), session);
        Ok(totals)
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<String, SessionSpend>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One session's total, over its own rows and its children's.
struct SessionSpend {
    totals: SessionUsage,
    prices: RoutePrices,
    /// The sessions it started.
    children: HashSet<String>,
    /// The ledger's last row when this was counted. Rows are only appended,
    /// so every later one has a higher rowid, whichever process writes it.
    last_row: i64,
    /// The event at `last_row`: another one there means a replaced ledger.
    last_event: String,
}

impl SessionSpend {
    /// Counts session `id` from its rows; `None` in an empty ledger.
    fn count(
        snapshot: &Connection,
        id: &str,
        price_route: &mut impl FnMut(&str, &str) -> RoutePricing,
    ) -> Result<Option<Self>, UsageLedgerError> {
        let last = snapshot
            .query_row(
                "SELECT rowid, event_id FROM usage_events ORDER BY rowid DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((last_row, last_event)) = last else {
            return Ok(None);
        };
        let scope = LedgerRows::Session(id);
        let prices = resolve_route_pricing(snapshot, scope, price_route)?;
        let mut totals = SessionUsage::default();
        let mut statement = snapshot.prepare(&format!(
            "SELECT {PRICED_COLUMNS} FROM usage_events{}",
            scope.filter()
        ))?;
        let mut rows = statement.query(scope.params())?;
        while let Some(row) = rows.next()? {
            totals.add(&priced_row(row, &prices)?);
        }
        let children = snapshot
            .prepare(
                "SELECT DISTINCT session_id FROM usage_events
                 WHERE parent_session_id = ?1 AND session_id IS NOT NULL",
            )?
            .query_map([id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(Some(Self {
            totals,
            prices,
            children,
            last_row,
            last_event,
        }))
    }

    /// Adds the rows recorded since. `false` when they cannot settle the
    /// total: the ledger was replaced, a route is new, which can change what
    /// others borrow, or a new child already has earlier rows.
    fn catch_up(&mut self, snapshot: &Connection, id: &str) -> Result<bool, UsageLedgerError> {
        let mut statement = snapshot.prepare(&format!(
            "SELECT {PRICED_COLUMNS}, rowid, event_id, session_id, parent_session_id
             FROM usage_events WHERE rowid >= ?1 ORDER BY rowid"
        ))?;
        let mut has_earlier = snapshot.prepare(
            "SELECT EXISTS (SELECT 1 FROM usage_events WHERE session_id = ?1 AND rowid < ?2)",
        )?;
        let mut rows = statement.query([self.last_row])?;
        match rows.next()? {
            Some(row) if text_column(row, "event_id")? == self.last_event => {}
            _ => return Ok(false),
        }
        while let Some(row) = rows.next()? {
            self.last_row = row.get("rowid")?;
            self.last_event = row.get("event_id")?;
            let Some(session) = row.get::<_, Option<String>>("session_id")? else {
                continue;
            };
            if session != id && !self.children.contains(&session) {
                let parent = row.get::<_, Option<String>>("parent_session_id")?;
                if parent.as_deref() != Some(id) {
                    continue;
                }
                if has_earlier.query_row((&session, self.last_row), |row| row.get(0))? {
                    return Ok(false);
                }
                self.children.insert(session);
            }
            let models = self.prices.get(text_column(row, "provider")?);
            let model = text_column(row, "model")?;
            if !models.is_some_and(|models| models.contains_key(model)) {
                return Ok(false);
            }
            self.totals.add(&priced_row(row, &self.prices)?);
        }
        Ok(true)
    }

    /// Whether every route still has the price it was resolved with.
    fn still_priced(&self, price_route: &mut impl FnMut(&str, &str) -> RoutePricing) -> bool {
        self.prices.iter().all(|(provider, models)| {
            models.iter().all(|(model, resolved)| {
                let own = price_route(provider, model);
                match resolved {
                    ResolvedPrice { borrowed: true, .. } => own == RoutePricing::Unknown,
                    ResolvedPrice { rate, .. } => own == *rate,
                }
            })
        })
    }
}

#[cfg(test)]
#[path = "session_spend_tests.rs"]
mod tests;
