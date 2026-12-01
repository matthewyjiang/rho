//! The browser rho's daemon runs for browser tools: the `[browser]` config,
//! and, with the `browser` feature, how rho starts it and
//! `rho browser install`.

pub(crate) mod config;
#[cfg(feature = "browser")]
pub(crate) mod start;
