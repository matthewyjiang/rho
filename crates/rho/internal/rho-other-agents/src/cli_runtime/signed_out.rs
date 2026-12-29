//! What a vendor CLI last said about being signed out, without waiting for
//! it: `rho/runtime/list` shows the hint, and each list starts the next
//! probe in the background.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use futures_util::{future::BoxFuture, FutureExt};
use tokio::task::JoinHandle;

use super::CliExecutable;
use crate::ambient::Ambient;

/// How long a hint outlives the start of the probe that gave it: the
/// probes' own budget, so one hung probe cannot keep a hint alive.
const HINT_LIFETIME: Duration = Duration::from_secs(10);

/// Asks the CLI once whether it is signed out. Anything but a clear yes is
/// `false`.
type Probe = fn(CliExecutable, Ambient) -> BoxFuture<'static, bool>;

/// One CLI's sign-out hints, for each home its sign-in lives in.
pub(crate) struct SignedOutHints {
    /// The CLI, for the log.
    program: &'static str,
    probe: Probe,
    sign_ins: Mutex<VecDeque<SignIn>>,
}

impl SignedOutHints {
    pub(crate) const fn new(program: &'static str, probe: Probe) -> Self {
        Self {
            program,
            probe,
            sign_ins: Mutex::new(VecDeque::new()),
        }
    }

    /// Whether `executable` last said, from `environment`, that nobody is
    /// signed in. Only the list consumes completed probes.
    pub(crate) fn signed_out(&self, executable: &CliExecutable, environment: &Ambient) -> bool {
        let key = SignInKey {
            program: executable.path().to_path_buf(),
            home: environment.read("HOME"),
            xdg_data_home: environment.read("XDG_DATA_HOME"),
        };
        let mut cache = self.sign_ins.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = cache.iter().position(|entry| entry.key == key) {
            let Some(mut entry) = cache.remove(index) else {
                return false;
            };
            let signed_out = entry.refresh(self.probe, executable, environment);
            cache.push_back(entry);
            return signed_out;
        }
        // One sign-in normally serves every client of a daemon. Keep room for
        // separate homes, but never queue work or evict a running probe.
        const MAX_SIGN_INS: usize = 4;
        if cache.len() == MAX_SIGN_INS {
            let Some(oldest) = cache.iter().position(|entry| !entry.running()) else {
                tracing::warn!(target: "rho_coding_agent::cli_runtime::signed_out",
                    program = self.program,
                    limit = MAX_SIGN_INS,
                    requested = cache.len() + 1,
                    "sign-in probe limit reached"
                );
                return false;
            };
            cache.remove(oldest);
        }
        cache.push_back(SignIn {
            key,
            started: Instant::now(),
            probe: Some(tokio::spawn((self.probe)(
                executable.clone(),
                environment.clone(),
            ))),
            signed_out_at: None,
        });
        false
    }
}

/// Where a CLI finds its sign-in: under `$XDG_DATA_HOME`, falling back to
/// `$HOME/.local/share`. Never retain the client's full environment.
#[derive(PartialEq, Eq)]
struct SignInKey {
    program: PathBuf,
    home: Option<String>,
    xdg_data_home: Option<String>,
}

struct SignIn {
    key: SignInKey,
    started: Instant,
    probe: Option<JoinHandle<bool>>,
    signed_out_at: Option<Instant>,
}

impl SignIn {
    fn running(&self) -> bool {
        self.probe
            .as_ref()
            .is_some_and(|probe| !probe.is_finished())
    }

    fn refresh(&mut self, probe: Probe, executable: &CliExecutable, environment: &Ambient) -> bool {
        if let Some(result) = self.probe.as_mut().and_then(FutureExt::now_or_never) {
            self.signed_out_at = matches!(result, Ok(true)).then_some(self.started);
            self.probe = None;
        }
        // Space starts by at least one warm CLI round trip (Devin's took up
        // to 0.89 s). Refreshing must not extend an old hint's lifetime.
        if self.probe.is_none() && self.started.elapsed() >= Duration::from_secs(1) {
            self.started = Instant::now();
            self.probe = Some(tokio::spawn(probe(executable.clone(), environment.clone())));
        }
        self.signed_out_at
            .is_some_and(|at| at.elapsed() < HINT_LIFETIME)
    }
}
