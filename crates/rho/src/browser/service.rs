//! The daemon's browser, shared by its sessions: one [`Manager`] keyed by
//! session, so each session has a browser context of its own, its cookies
//! and tabs out of the others' reach.
//!
//! The manager follows `[browser]` as the config is at each browser call.
//! When the table changed, the browser closes and the call starts the one
//! it now names, so the fix a failed start suggests, such as
//! `sandbox = false`, works without restarting the daemon.

use super::config::BrowserConfig;
use super::{start, ReadConfig};
use crate::daemon::DaemonPaths;
use rho_browser::manager::{Context, Manager, ManagerOptions};
use rho_sdk::SessionId;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The daemon's browser service.
pub(crate) struct Browsers {
    rho_home: PathBuf,
    read_config: ReadConfig,
    current: tokio::sync::Mutex<Service>,
}

/// What a browser call answers once the daemon is stopping.
const STOPPING: &str = "the daemon is stopping";

/// Where the service stands.
enum Service {
    /// No browser call has come yet.
    NotStarted,
    Running(Current),
    /// The daemon is stopping: no browser starts again.
    Closed,
}

/// The manager, and the config it was built from.
struct Current {
    config: BrowserConfig,
    manager: Manager<SessionId>,
}

impl Browsers {
    /// The service of the daemon of `rho_home`, its canonical path, which
    /// reads `[browser]` with `read_config`. Nothing starts until a session
    /// asks for its context.
    pub(crate) fn for_daemon(rho_home: &Path, read_config: ReadConfig) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            rho_home: rho_home.to_path_buf(),
            read_config,
            current: tokio::sync::Mutex::new(Service::NotStarted),
        }))
    }

    /// The handle `session`'s browser tools use, when the daemon has a
    /// browser service.
    pub(crate) fn session(this: Option<&Arc<Self>>, session: &SessionId) -> Option<SessionBrowser> {
        this.map(|browsers| SessionBrowser {
            browsers: Arc::clone(browsers),
            session: session.clone(),
        })
    }

    /// Closes the browser, if it is running, as the daemon stops. No
    /// browser starts after this: a call still running gets an error.
    pub(crate) async fn close(&self) {
        let service = std::mem::replace(&mut *self.current.lock().await, Service::Closed);
        if let Service::Running(current) = service {
            current.manager.close().await;
        }
    }

    /// The manager for `[browser]` as it is now, closing the browser of a
    /// manager built from an older config.
    async fn manager(&self) -> Result<Manager<SessionId>, String> {
        let (manager, replaced) = {
            let mut service = self.current.lock().await;
            // Read under the lock, so calls racing a config edit agree on
            // which config is current instead of swapping it back and forth.
            let config = (self.read_config)().await;
            match &*service {
                Service::Closed => return Err(STOPPING.to_owned()),
                Service::Running(current) if current.config == config => {
                    return Ok(current.manager.clone());
                }
                Service::Running(_) | Service::NotStarted => {}
            }
            let manager = Manager::new(self.options(&config)?);
            let running = Service::Running(Current {
                config,
                manager: manager.clone(),
            });
            (manager, std::mem::replace(&mut *service, running))
        };
        if let Service::Running(replaced) = replaced {
            replaced.manager.close().await;
        }
        Ok(manager)
    }

    fn options(&self, config: &BrowserConfig) -> Result<ManagerOptions, String> {
        // The daemon placed its runtime directory from the same environment.
        let paths = DaemonPaths::resolve(&self.rho_home, |name| std::env::var_os(name))
            .map_err(|error| format!("could not place the browser's profiles: {error}"))?;
        let client = start::download_client()
            .map_err(|error| format!("could not set up the browser download: {error}"))?;
        let executable = start::executable(config, &self.rho_home, client);
        start::manager_options(config, &paths.runtime_dir, executable)
    }
}

/// One session's way to the daemon's browser.
#[derive(Clone)]
pub(crate) struct SessionBrowser {
    browsers: Arc<Browsers>,
    session: SessionId,
}

impl SessionBrowser {
    /// The session's browser context, starting the browser first if it is
    /// not running. The browser stays open while the context is held. The
    /// error says what to tell the agent, with the fix when rho knows one.
    pub(crate) async fn context(&self) -> Result<Context, String> {
        let manager = self.browsers.manager().await?;
        let context = manager
            .context(&self.session)
            .await
            .map_err(|error| start::failure_text(&error))?;
        // The service closed while this call started a browser, after its
        // close had run: close that one too.
        if let Service::Closed = &*self.browsers.current.lock().await {
            drop(context);
            manager.close().await;
            return Err(STOPPING.to_owned());
        }
        Ok(context)
    }

    /// Closes the session's context and its tabs, such as when the session
    /// ends.
    pub(crate) async fn release(&self) {
        let manager = match &*self.browsers.current.lock().await {
            Service::Running(current) => Some(current.manager.clone()),
            Service::NotStarted | Service::Closed => None,
        };
        if let Some(manager) = manager {
            manager.release(&self.session).await;
        }
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
