use rho_protocol::{LimitsFailure, LimitsOrigin, LimitsSample, LimitsSection, LimitsWindow};

use super::{
    now_unix,
    reports::{notice, Report, Skipped},
    Audience, Problem, WINDOW_BYTES,
};

// Shared work contains only anonymous meters and closed diagnostic categories.
// Each caller projects its own result after the second activation check.
#[derive(Clone)]
pub(super) struct Reading {
    pub skipped: Skipped,
    pub accounts: Vec<Account>,
    pub problem: Option<Problem>,
    at: i64,
}

#[derive(Clone)]
pub(super) struct Account {
    pub number: usize,
    pub provider: Option<&'static str>,
    pub report: Result<Report, Problem>,
}

impl Account {
    fn label(&self, audience: Audience) -> String {
        let provider = match audience {
            Audience::Device => "Account",
            Audience::Local => self.provider.unwrap_or("Account"),
        };
        format!("{provider} {}", self.number)
    }

    fn failure(&self, problem: &Problem, audience: Audience) -> LimitsWindow {
        notice(self.label(audience), problem.note(audience))
    }

    pub fn bytes(&self) -> Result<usize, Problem> {
        let windows = match &self.report {
            Ok(report) => serde_json::to_vec(
                &report
                    .windows
                    .iter()
                    .map(|meter| &meter.window)
                    .collect::<Vec<_>>(),
            ),
            Err(problem) => serde_json::to_vec(&[self.failure(problem, Audience::Device)]),
        };
        windows.map(|v| v.len()).map_err(|_| Problem::Unavailable)
    }

    fn append(self, sample: &mut LimitsSample, audience: Audience) {
        let account = self.label(audience);
        let report = match self.report {
            Ok(report) => report,
            Err(ref problem) => {
                sample.partial = true;
                sample.windows.push(self.failure(problem, audience));
                return;
            }
        };
        sample.partial |= report.partial;
        for (index, meter) in report.windows.into_iter().enumerate() {
            let mut window = meter.window;
            if audience == Audience::Local {
                window.label = match meter.kind {
                    Some(kind) => format!("{account} / {kind}"),
                    None => format!("{account} / Window {}", index + 1),
                };
            }
            sample.windows.push(window);
        }
    }
}

impl Reading {
    pub fn new() -> Self {
        Self {
            at: now_unix(),
            skipped: Skipped::default(),
            accounts: Vec::new(),
            problem: None,
        }
    }

    pub fn publish(self, row: &mut LimitsSection, audience: Audience) {
        let mut sample = LimitsSample::new(LimitsOrigin::Live, self.at, Vec::new());
        if self.skipped != Skipped::default() {
            sample.partial = true;
            if audience == Audience::Device {
                sample.windows.push(notice(
                    "Monitor".into(),
                    "unsupported or ambiguous accounts".into(),
                ));
            } else {
                for (count, reason) in [
                    (self.skipped.unsupported, "no usable quota plugin"),
                    (self.skipped.ambiguous, "ambiguous index"),
                    (self.skipped.invalid, "invalid index"),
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
        let mut bytes = 0;
        for account in self.accounts {
            let start = sample.windows.len();
            account.append(&mut sample, audience);
            if audience == Audience::Local {
                bytes += serde_json::to_vec(&sample.windows[start..])
                    .expect("serializable windows")
                    .len();
                if bytes > WINDOW_BYTES {
                    sample.windows.truncate(start);
                    sample.windows.push(notice(
                        "Monitor".into(),
                        format!("windows: {bytes} B > {WINDOW_BYTES} B"),
                    ));
                    sample.partial = true;
                    break;
                }
            }
        }
        if let Some(problem) = self.problem {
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
    } else if audience == Audience::Device {
        row.failure = Some(LimitsFailure::Unavailable);
    } else {
        let mut reading = Reading::new();
        reading.problem = Some(problem);
        reading.publish(row, audience);
    }
}
