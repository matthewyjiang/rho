use std::num::NonZeroUsize;

use rho_protocol::{
    LimitsFailure, LimitsOrigin, LimitsProxyProvider, LimitsProxyWindow, LimitsSample,
    LimitsSection, LimitsWindow,
};

use super::{
    now_unix,
    reports::{notice, Report, Skipped},
    Audience, Problem, WINDOW_BYTES,
};

// Shared work contains only anonymous meters and closed diagnostic categories.
// Each caller projects its own result after the second activation check.
pub(super) struct Reading {
    pub skipped: Skipped,
    pub accounts: Vec<Account>,
    pub problem: Option<Problem>,
    // A completed batch can trigger backoff beyond the retained windows.
    pub throttled: bool,
    at: i64,
}

pub(super) struct Account {
    pub number: usize,
    pub provider: Option<LimitsProxyProvider>,
    pub report: Result<Report, Problem>,
}

impl Account {
    fn label(&self, audience: Audience) -> String {
        let provider = match (audience, self.provider) {
            (Audience::Local, Some(LimitsProxyProvider::Claude)) => "Claude",
            (Audience::Local, Some(LimitsProxyProvider::Codex)) => "Codex",
            (Audience::Local, Some(LimitsProxyProvider::Mistral)) => "Mistral",
            _ => "Account",
        };
        format!("{provider} {}", self.number)
    }

    fn account_notice(&self, audience: Audience) -> Option<LimitsWindow> {
        let note = match &self.report {
            Ok(report) if report.windows.is_empty() => "no windows reported".into(),
            Ok(_) => return None,
            Err(problem) => problem.note(audience),
        };
        Some(notice(self.label(audience), note))
    }

    pub fn bytes(&self) -> Result<usize, Problem> {
        let windows = if let Some(notice) = self.account_notice(Audience::Device) {
            serde_json::to_vec(&[notice])
        } else {
            let meters = self.report.iter().flat_map(|report| &report.windows);
            serde_json::to_vec(&meters.map(|meter| &meter.window).collect::<Vec<_>>())
        };
        windows.map(|v| v.len()).map_err(|_| Problem::Unavailable)
    }

    fn append(
        &self,
        sample: &mut LimitsSample,
        audience: Audience,
        proxy: Option<LimitsProxyWindow>,
    ) {
        if let Some(mut notice) = self.account_notice(audience) {
            notice.proxy = proxy;
            sample.partial |= self.report.is_err();
            sample.windows.push(notice);
            return;
        }
        let account = self.label(audience);
        let Ok(report) = &self.report else { return };
        sample.partial |= report.partial;
        let mut seen = std::collections::HashSet::new();
        for (index, meter) in report.windows.iter().enumerate() {
            let mut window = meter.window.clone();
            if audience == Audience::Local {
                window.proxy = proxy.map(|mut info| {
                    info.kind = meter.kind.scope();
                    info.estimated_weight = meter.estimated_weight;
                    info
                });
                window.label = match meter.kind.label() {
                    Some(kind) if seen.insert(kind) => format!("{account} / {kind}"),
                    Some(kind) => format!("{account} / {kind} ({})", index + 1),
                    None => format!("{account} / Window {}", index + 1),
                };
            }
            sample.windows.push(window);
        }
    }

    fn proxy(&self) -> Option<LimitsProxyWindow> {
        Some(LimitsProxyWindow::new(
            self.provider?,
            NonZeroUsize::new(self.number)?,
        ))
    }
}

impl Reading {
    pub fn new() -> Self {
        Self {
            at: now_unix(),
            skipped: Skipped::default(),
            accounts: Vec::new(),
            problem: None,
            throttled: false,
        }
    }

    // A complete empty inventory (or successful reports with no windows)
    // supersedes the previous accounts. Diagnostics alone do not.
    pub fn failure(&self) -> Option<LimitsFailure> {
        let mut failed = self.problem.is_some() || self.skipped != Skipped::default();
        for account in &self.accounts {
            match &account.report {
                Ok(report) => {
                    if report
                        .windows
                        .iter()
                        .any(|m| m.window.remaining_percent.is_some())
                    {
                        return None;
                    }
                    failed |= report.partial;
                }
                Err(_) => failed = true,
            }
        }
        if self.throttled || matches!(self.problem, Some(Problem::Throttled(_))) {
            Some(LimitsFailure::RateLimited)
        } else {
            failed.then_some(LimitsFailure::Unavailable)
        }
    }

    // The wire has no place for a new diagnostic beside an unchanged sample.
    pub fn warn_budgets(&self) {
        let errors = self.accounts.iter().filter_map(|a| a.report.as_ref().err());
        let mut seen = std::collections::HashSet::new();
        for problem in self.problem.iter().chain(errors) {
            let budget = match problem {
                Problem::Size { budget, .. } => *budget,
                Problem::TimedOut => "refresh",
                _ => continue,
            };
            if seen.insert(budget) {
                tracing::warn!(target: "rho_coding_agent::usage_limits::cliproxyapi::reading", "CLIProxyAPI monitor: {}", problem.note(Audience::Local));
            }
        }
    }

    fn compact(&self, sample: &mut LimitsSample, notices: usize) {
        // Shorten meter names first. Only shorten diagnostics too if they
        // still exceed the budget; collection already bounded that form.
        for diagnostics in [Audience::Local, Audience::Device] {
            sample.windows.truncate(notices);
            for account in &self.accounts {
                let audience = if account.report.is_err() {
                    diagnostics
                } else {
                    Audience::Device
                };
                account.append(sample, audience, None);
            }
            if diagnostics == Audience::Device
                || serde_json::to_vec(&sample.windows[notices..])
                    .expect("serializable windows")
                    .len()
                    <= WINDOW_BYTES
            {
                break;
            }
        }
    }

    pub fn publish(&self, row: &mut LimitsSection, audience: Audience, origin: LimitsOrigin) {
        let mut sample = LimitsSample::new(origin, self.at, Vec::new());
        if self.skipped != Skipped::default() {
            sample.partial = true;
            if audience == Audience::Device {
                sample.windows.push(notice(
                    "Monitor".into(),
                    "unsupported or ambiguous accounts".into(),
                ));
            } else {
                for (count, reason) in [
                    (self.skipped.unsupported, "no supported quota route"),
                    (self.skipped.ambiguous, "ambiguous index"),
                    (self.skipped.invalid, "invalid index or eligibility"),
                ] {
                    if count != 0 {
                        sample.windows.push(notice(
                            "Monitor".into(),
                            format!("{count} skipped: {reason}"),
                        ));
                    }
                }
            }
        }
        let mut problem = self.problem.as_ref();
        let notices = sample.windows.len();
        let mut bytes = 0;
        let mut hints = audience == Audience::Local;
        for account in &self.accounts {
            let start = sample.windows.len();
            let proxy = if hints { account.proxy() } else { None };
            account.append(&mut sample, audience, proxy);
            if audience == Audience::Local {
                bytes += serde_json::to_vec(&sample.windows[start..])
                    .expect("serializable windows")
                    .len();
                if hints && bytes > WINDOW_BYTES {
                    // Drop optional metadata before sacrificing any local labels.
                    hints = false;
                    for window in &mut sample.windows[notices..] {
                        window.proxy = None;
                    }
                    bytes = serde_json::to_vec(&sample.windows[notices..])
                        .expect("serializable windows")
                        .len();
                }
                if bytes > WINDOW_BYTES {
                    self.compact(&mut sample, notices);
                    if matches!(
                        problem,
                        Some(Problem::Size {
                            budget: "windows",
                            ..
                        })
                    ) {
                        problem = None;
                    }
                    sample.windows.push(notice(
                        "Monitor".into(),
                        format!("windows: {bytes} B > {WINDOW_BYTES} B"),
                    ));
                    sample.partial = true;
                    break;
                }
            }
        }
        if let Some(problem) = problem {
            sample.partial = true;
            sample
                .windows
                .push(notice("Monitor".into(), problem.note(audience)));
        }
        row.sample = Some(sample);
    }
}

pub(super) fn failure(row: &mut LimitsSection, audience: Audience, problem: Problem) {
    if matches!(problem, Problem::Throttled(_)) {
        row.failure = Some(LimitsFailure::RateLimited);
    } else if audience == Audience::Device || row.sample.is_some() {
        row.failure = Some(LimitsFailure::Unavailable);
    } else {
        let mut reading = Reading::new();
        reading.problem = Some(problem);
        reading.publish(row, audience, LimitsOrigin::Live);
    }
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
