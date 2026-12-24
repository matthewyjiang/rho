use pretty_assertions::assert_eq;
use rho_providers::provider::interned_custom_provider;

use super::*;

// Covers: looking at a file that may be half saved registers none of its
// custom providers, which would replace the whole ones sessions are using.
// Owner: permission mode of a settings file
#[test]
fn a_look_at_a_file_registers_no_provider() {
    let half_saved = "[providers.custom.half-saved]\nbase_url = \"http://127.0.0.1:1/v1\"\n";

    assert_eq!(permission_mode_in(half_saved.as_bytes()), FileMode::Unset);
    assert!(interned_custom_provider("half-saved").is_none());
}
