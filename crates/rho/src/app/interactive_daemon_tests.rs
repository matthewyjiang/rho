use pretty_assertions::assert_eq;

use super::auth_flags_named;
use rho_sessions::config::{AuthOrigin, Config};

// Covers: `--auth` and a retired provider name count as naming the auth,
// which `/new` then keeps; an auth only config names, or none, does not.
// Owner: interactive launch
#[test]
fn only_flags_name_the_launchs_auth() {
    use AuthOrigin::{Configured, Inferred};
    let (key, oauth) = ("xai-api-key", "xai-oauth");
    let on = |auth: &str, origin| {
        let mut config = Config::default();
        config.set_conversation_model("xai".into(), "grok-4.7".into(), auth.into(), origin);
        config
    };
    // (case, the launch's config, config.toml, whether --auth was given,
    // expected)
    let cases = [
        (
            "--auth",
            on(key, Configured),
            on(key, Configured),
            true,
            Some(key),
        ),
        (
            "retired name",
            on(oauth, Configured),
            on(key, Configured),
            false,
            Some(oauth),
        ),
        (
            "config only",
            on(key, Configured),
            on(key, Configured),
            false,
            None,
        ),
        (
            "nothing",
            on(oauth, Inferred),
            on(key, Inferred),
            false,
            None,
        ),
    ];
    for (case, launch, file, auth_flag, expected) in cases {
        assert_eq!(
            auth_flags_named(&launch, &file, auth_flag).as_deref(),
            expected,
            "{case}"
        );
    }
}
