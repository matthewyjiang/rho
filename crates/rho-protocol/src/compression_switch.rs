//! The switch that turns protocol compression off, for a daemon and for a
//! client: [`COMPRESSION_ENV`].

/// The variable that turns protocol compression off when it is `off`, in
/// any case: a
/// daemon run with it compresses no connection, and
/// [`crate::HandshakeOptions::compressed`] offers nothing.
pub const COMPRESSION_ENV: &str = "RHO_PROTOCOL_COMPRESSION";

/// Whether this process compresses, by [`COMPRESSION_ENV`]. A browser
/// build, which links no zstd, never does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    On,
    Off,
}

impl Switch {
    pub(crate) fn from_env() -> Self {
        let off = cfg!(target_family = "wasm")
            || std::env::var_os(COMPRESSION_ENV)
                .is_some_and(|value| value.eq_ignore_ascii_case("off"));
        if off {
            Self::Off
        } else {
            Self::On
        }
    }
}
