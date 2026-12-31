//! Process-local tracing subscriber for startup and runtime spans.
//!
//! `rho daemon run` always logs, to journald or its log file; see
//! `app::daemon_foreground`. Other runs log only when asked to, as the
//! command line sets up.

use std::fs::File;

/// Where a subscriber writes.
pub(crate) enum LogSink {
    /// stderr with ANSI colors, for a terminal.
    Terminal,
    /// Plain stderr without timestamps: journald adds its own and does not
    /// render colors.
    Journal,
    /// Plain lines appended to a file.
    File(File),
}

/// Install a subscriber with an env-filter directive, falling back to `warn`
/// when the directive does not parse. Later installs are ignored.
pub(crate) fn install(filter: &str, sink: LogSink) {
    let env_filter = tracing_subscriber::EnvFilter::try_new(filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn"));
    let builder = tracing_subscriber::fmt();
    let _ = match sink {
        LogSink::Terminal => builder
            .with_env_filter(env_filter)
            .with_writer(std::io::stderr)
            .try_init(),
        LogSink::Journal => rho_sessions::journal::journal_format(builder)
            .with_env_filter(env_filter)
            .with_writer(std::io::stderr)
            .try_init(),
        LogSink::File(file) => builder
            .with_env_filter(env_filter)
            .with_ansi(false)
            .with_writer(file)
            .try_init(),
    };
}
