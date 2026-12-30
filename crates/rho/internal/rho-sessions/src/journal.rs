/// The journal sink's line format: plain, without timestamps, since journald
/// adds its own and does not render colors. Tests render events through it
/// to check the lines the daemon logs.
pub fn journal_format(
    builder: tracing_subscriber::fmt::SubscriberBuilder,
) -> tracing_subscriber::fmt::SubscriberBuilder<
    tracing_subscriber::fmt::format::DefaultFields,
    tracing_subscriber::fmt::format::Format<tracing_subscriber::fmt::format::Full, ()>,
> {
    builder.with_ansi(false).without_time()
}

#[cfg(any(test, feature = "test-support"))]
mod capture;
#[cfg(any(test, feature = "test-support"))]
pub use capture::journal_lines;
