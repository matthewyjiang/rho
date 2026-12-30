//! The CLI and the daemon both require a successful, read-only discovery
//! before allowing a credential write. No quota is read during setup.

use rho_protocol::{ErrorCode, MonitorEnableResponse, MonitorFailure, RpcError};
use tokio::time::timeout;
use url::Url;

use super::{
    binding, inventory, management_client, reports, Connection, Problem, Snapshot, DEADLINE,
};

pub(crate) struct Setup {
    snapshot: Snapshot,
    root: Url,
}

pub(crate) struct Validated {
    snapshot: Snapshot,
    connection: Connection,
    pub(crate) eligible: usize,
    pub(crate) skipped: usize,
}

pub(crate) fn stale() -> RpcError {
    RpcError::new(
        ErrorCode::ConfigConflict,
        "monitor setup changed; preview and test again",
    )
}

impl Snapshot {
    pub(crate) async fn inspect() -> Result<Self, RpcError> {
        tokio::task::spawn_blocking(Self::current)
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| {
                RpcError::new(ErrorCode::InternalError, "could not read monitor settings")
            })
    }

    async fn check(&self) -> Result<(), RpcError> {
        if *self != Self::inspect().await? {
            return Err(stale());
        }
        Ok(())
    }
}

impl Setup {
    pub(crate) fn prepare(snapshot: Snapshot, address: &str) -> Result<Self, RpcError> {
        const INVALID_ADDRESS: &str = "use the HTTPS management.html or /v8/management URL \
            (HTTP only on literal loopback)";
        let root = binding::destination(address)
            .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, INVALID_ADDRESS))?;
        Ok(Self { snapshot, root })
    }

    pub(crate) fn destination(&self) -> &str {
        self.root.as_str()
    }

    pub(crate) async fn validate(
        self,
        key: String,
    ) -> Result<Result<Validated, MonitorFailure>, RpcError> {
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "invalid management key",
            ));
        }
        self.snapshot.check().await?;
        let connection = Connection {
            root: self.root,
            key,
        };
        let check = async {
            let body = inventory(&management_client()?, &connection).await?;
            tokio::task::spawn_blocking(move || reports::accounts(&body))
                .await
                .map_err(|_| Problem::Unavailable)?
        };
        let accounts = match timeout(DEADLINE, check)
            .await
            .unwrap_or(Err(Problem::TimedOut))
        {
            Ok(accounts) if !accounts.targets.is_empty() => accounts,
            Ok(_) => return Ok(Err(MonitorFailure::Unsupported)),
            Err(problem) => return Ok(Err(problem.validation_failure())),
        };
        self.snapshot.check().await?;
        let skipped = accounts.skipped;
        Ok(Ok(Validated {
            snapshot: self.snapshot,
            connection,
            eligible: accounts.targets.len(),
            skipped: skipped.invalid + skipped.unsupported + skipped.ambiguous,
        }))
    }
}

impl Validated {
    pub(crate) async fn enable(self) -> Result<MonitorEnableResponse, RpcError> {
        self.snapshot.check().await?;
        let installed = tokio::task::spawn_blocking(move || self.snapshot.install(self.connection))
            .await
            .map_err(|_| {
                RpcError::new(
                    ErrorCode::InternalError,
                    "could not confirm monitor setup; check settings before retrying",
                )
            })?;
        installed.map(MonitorEnableResponse::new).map_err(|error| {
            let busy = error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|err| err.kind() == std::io::ErrorKind::WouldBlock);
            if busy || error.is::<binding::Changed>() {
                stale()
            } else {
                const STORE_ERROR: &str = "could not confirm monitor setup; check \
                    cliproxyapi-monitor.pending and the credential store before retrying";
                RpcError::new(ErrorCode::CredentialStoreUnavailable, STORE_ERROR)
            }
        })
    }
}

impl Problem {
    fn validation_failure(self) -> MonitorFailure {
        match self {
            Self::Unsupported => MonitorFailure::Unsupported,
            Self::Denied => MonitorFailure::Denied,
            Self::Redirect => MonitorFailure::Redirect,
            Self::Connection => MonitorFailure::Connection,
            Self::TimedOut => MonitorFailure::TimedOut {
                seconds: DEADLINE.as_secs(),
            },
            Self::Certificate => MonitorFailure::Certificate,
            Self::Incomplete => MonitorFailure::Incomplete,
            Self::Size {
                budget,
                limit,
                observed,
            } => MonitorFailure::TooLarge {
                budget: budget.into(),
                limit,
                observed,
            },
            Self::Throttled(_) => MonitorFailure::RateLimited,
            Self::Unavailable | Self::Server | Self::Credential | Self::Plugin => {
                MonitorFailure::Service
            }
        }
    }
}

pub(super) fn connection_problem(error: reqwest::Error) -> Problem {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(err) = cause {
        if matches!(
            err.downcast_ref::<rustls::Error>(),
            // `rho_sessions::tls` refuses with `General` on a machine without CA certificates.
            Some(rustls::Error::InvalidCertificate(_) | rustls::Error::General(_))
        ) {
            return Problem::Certificate;
        }
        cause = match err
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref)
        {
            Some(inner) => Some(inner),
            None => err.source(),
        };
    }
    Problem::Connection
}
