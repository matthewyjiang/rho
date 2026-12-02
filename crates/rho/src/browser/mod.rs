//! The browser rho's daemon runs for browser tools: the `[browser]` config,
//! the service that shares one browser among the daemon's sessions, and,
//! with the `browser` feature, how rho starts it and `rho browser install`.
//! Without the feature, [`Browsers::for_daemon`] makes no service, so no
//! session gets browser tools.

#[cfg(not(feature = "browser"))]
mod absent;
pub(crate) mod config;
#[cfg(feature = "browser")]
pub(crate) mod connect;
#[cfg(feature = "browser")]
pub(crate) mod navigation;
#[cfg(feature = "browser")]
mod service;
#[cfg(feature = "browser")]
pub(crate) mod start;
pub(crate) mod view;

#[cfg(not(feature = "browser"))]
pub(crate) use absent::{Browsers, SessionBrowser};

/// Reads `[browser]` as the daemon's config is now.
pub(crate) type ReadConfig =
    Box<dyn Fn() -> futures_util::future::BoxFuture<'static, config::BrowserConfig> + Send + Sync>;
#[cfg(feature = "browser")]
pub(crate) use service::{Browsers, SessionBrowser};
