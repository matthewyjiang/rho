//! Home-wide history. Only a fixed grid and public groups cross the wire.

use std::collections::BTreeSet;

use rho_protocol::{
    UsageBucket, UsageCost, UsageHistoryReadResponse, UsagePeriod, UsageProvider, UsageSeries,
    UsageSessions, UsageTokens,
};
use rho_providers::{
    model::models_dev::CachedPrices,
    provider::{builtin_providers, ProviderId},
};

use super::*;

pub(crate) fn load_usage_history(
    path: &Path,
    period: UsagePeriod,
    now_ms: i64,
) -> anyhow::Result<UsageHistoryReadResponse> {
    let edges_ms = period
        .edges_ms(now_ms)
        .ok_or_else(|| anyhow::anyhow!("invalid clock"))?;
    let mut report = UsageHistoryReadResponse {
        edges_ms,
        sessions: UsageSessions::default(),
        providers: Vec::new(),
    };
    if !path.try_exists()? {
        return Ok(report);
    }
    let mut connection =
        open_ledger(path)?.ok_or_else(|| anyhow::anyhow!("ledger not initialized"))?;
    let snapshot = connection.transaction()?;
    let pricing = {
        let prices = CachedPrices::open();
        resolve_route_pricing(&snapshot, LedgerRows::All, &mut |provider, model| {
            if group(provider) == UsageProvider::Ollama {
                return RoutePricing::Local;
            }
            prices
                .as_ref()
                .and_then(|prices| prices.lookup(provider, model))
                .map_or(RoutePricing::Unknown, |price| {
                    RoutePricing::Catalog(Arc::new(price))
                })
        })?
    };
    let mut statement = snapshot.prepare(&format!(
        "SELECT {PRICED_COLUMNS}, occurred_at_ms, workspace_path, session_id FROM usage_events
         WHERE occurred_at_ms >= ?1 AND occurred_at_ms < ?2 ORDER BY workspace_path, session_id"
    ))?;
    let edges = &report.edges_ms;
    let mut rows = statement.query([edges[0], edges[edges.len() - 1]])?;
    let mut groups = BTreeMap::new();
    let mut sessions = SessionCounter::default();
    while let Some(row) = rows.next()? {
        let priced = priced_row(row, &pricing)?;
        let provider = group(priced.provider);
        let series = groups.entry(provider).or_insert_with(|| UsageSeries {
            provider,
            sessions: UsageSessions::default(),
            buckets: vec![UsageBucket::default(); edges.len() - 1],
        });
        let time: i64 = row.get("occurred_at_ms")?;
        let index = edges.partition_point(|edge| *edge <= time) - 1;
        add_request(&mut series.buckets[index], priced)?;
        sessions.count(row, &mut report.sessions, series)?;
    }
    report.providers = groups.into_values().collect();
    Ok(report)
}

/// Rows for each identity are contiguous, so we never retain a set of the
/// home's session IDs. One pair can occur under several providers and dates.
#[derive(Default)]
struct SessionCounter {
    current: Option<(String, String)>,
    seen: BTreeSet<UsageProvider>,
}

impl SessionCounter {
    fn count(
        &mut self,
        row: &Row<'_>,
        all: &mut UsageSessions,
        series: &mut UsageSeries,
    ) -> rusqlite::Result<()> {
        let identity = row
            .get::<_, Option<String>>("workspace_path")?
            .zip(row.get::<_, Option<String>>("session_id")?)
            .filter(|(path, id)| !path.is_empty() && !id.is_empty());
        if identity.is_none() {
            all.missing_requests += 1;
            series.sessions.missing_requests += 1;
            return Ok(());
        }
        if self.current != identity {
            self.current = identity;
            self.seen.clear();
            all.distinct += 1;
        }
        if self.seen.insert(series.provider) {
            series.sessions.distinct += 1;
        }
        Ok(())
    }
}

fn add_request(bucket: &mut UsageBucket, row: PricedRow<'_>) -> anyhow::Result<()> {
    bucket.requests += 1;
    let usage = &row.usage;
    let parts = [
        usage.input_tokens,
        usage.cache_read_tokens,
        usage.cache_write_tokens,
        usage.output_tokens,
    ];
    let known: u128 = parts.into_iter().flatten().map(u128::from).sum();
    let known = u64::try_from(known)?;
    let total = usage
        .total_tokens
        .or_else(|| parts.iter().any(Option::is_some).then_some(known));
    for (
        UsageTokens {
            tokens,
            missing_requests,
        },
        count,
    ) in [
        (&mut bucket.total, total),
        (&mut bucket.input, usage.input_tokens),
        (&mut bucket.output, usage.output_tokens),
        (&mut bucket.cache_read, usage.cache_read_tokens),
        (&mut bucket.cache_write, usage.cache_write_tokens),
    ] {
        match count {
            Some(count) => add(tokens, count)?,
            None => *missing_requests += 1,
        }
    }
    add_cost(&mut bucket.cost, row.cost)
}

fn add_cost(cost: &mut UsageCost, price: RowCost) -> anyhow::Result<()> {
    match price {
        RowCost::Actual(micros) => {
            add(&mut cost.reported_usd_micros, micros)?;
            cost.reported_requests += 1;
        }
        RowCost::Computed { estimate, borrowed } => {
            if estimate.incomplete && !estimate.has_priced_tokens {
                cost.unpriced_requests += 1;
            } else {
                add(
                    &mut cost.estimated_usd_micros,
                    u64::try_from(estimate.micros)?,
                )?;
                cost.estimated_requests += 1;
                cost.incomplete_estimates += u64::from(estimate.incomplete);
                cost.borrowed_estimates += u64::from(borrowed);
            }
        }
        RowCost::Local => cost.local_requests += 1,
        RowCost::Unpriced => cost.unpriced_requests += 1,
    }
    Ok(())
}

fn add(total: &mut u64, value: u64) -> anyhow::Result<()> {
    *total = total
        .checked_add(value)
        .ok_or_else(|| anyhow::anyhow!("usage overflow"))?;
    Ok(())
}

fn group(provider: &str) -> UsageProvider {
    let Some(route) = builtin_providers().iter().find(|p| p.name == provider) else {
        return UsageProvider::Other;
    };
    match route.id {
        ProviderId::Ollama => UsageProvider::Ollama,
        ProviderId::OllamaCloud => UsageProvider::OllamaCloud,
        ProviderId::OpenAi => UsageProvider::OpenAi,
        ProviderId::OpenAiCodex => UsageProvider::OpenAiCodex,
        ProviderId::Anthropic => UsageProvider::Anthropic,
        ProviderId::Google => UsageProvider::Google,
        ProviderId::GithubCopilot => UsageProvider::GithubCopilot,
        ProviderId::Xai => UsageProvider::Xai,
        ProviderId::Moonshot => UsageProvider::Moonshot,
        ProviderId::Poolside => UsageProvider::Poolside,
        ProviderId::OpenRouter => UsageProvider::OpenRouter,
        ProviderId::KimiCode => UsageProvider::KimiCode,
        ProviderId::QwenTokenPlan => UsageProvider::QwenTokenPlan,
        ProviderId::Meta => UsageProvider::Meta,
        ProviderId::OpenCodeGo => UsageProvider::OpenCodeGo,
        ProviderId::OpenCode => UsageProvider::OpenCode,
        ProviderId::MiniMax => UsageProvider::MiniMax,
        ProviderId::TypeSafe => UsageProvider::TypeSafe,
        ProviderId::Mistral => UsageProvider::Mistral,
        _ => UsageProvider::Other,
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
