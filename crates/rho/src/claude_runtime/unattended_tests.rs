use pretty_assertions::assert_eq;

use super::*;

/// Whether settings may apply with `file` made in a new folder, where
/// `folders`, `preferences` and the user's home are, and `variable` set to
/// that folder.
fn may_apply(file: Option<&str>, variable: Option<&str>) -> bool {
    let root = tempfile::tempdir().unwrap();
    let path = |name: &str| root.path().join(name);
    std::fs::create_dir_all(path("home/.claude")).unwrap();
    std::fs::create_dir_all(path("preferences/someone")).unwrap();
    if let Some(file) = file.map(path) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "{}").unwrap();
    }
    let places = ManagedPlaces {
        folders: vec![path("managed"), path("also-managed")],
        preferences: Some(path("preferences")),
        registry_key: None,
    };
    let home = path("home");
    let home = home.to_str().unwrap();
    let mut variables = vec![("HOME", home), ("USERPROFILE", home)];
    variables.extend(variable.map(|name| (name, root.path().to_str().unwrap())));
    places.may_apply(&Ambient::client(&variables))
}

// Covers: every place settings that undo the blocked network may come from
// counts, and nothing else that lies there does.
// Owner: Claude Code's unattended sign-in check.
#[test]
fn settings_that_may_undo_the_blocked_network_are_found() {
    let cases = [
        (None, None, false),
        (Some("home/.claude/settings.json"), None, false),
        (Some("managed/CLAUDE.md"), None, false),
        (Some("preferences/com.example.other.plist"), None, false),
        (Some("managed/managed-settings.json"), None, true),
        (Some("managed/managed-settings.d/10-proxy.json"), None, true),
        (Some("also-managed/managed-settings.json"), None, true),
        (
            Some("preferences/com.anthropic.claudecode.plist"),
            None,
            true,
        ),
        (
            Some("preferences/someone/com.anthropic.claudecode.plist"),
            None,
            true,
        ),
        (Some("home/.claude/remote-settings.json"), None, true),
        (
            Some("remote-settings.json"),
            Some("CLAUDE_CONFIG_DIR"),
            true,
        ),
        (None, Some("CLAUDE_CODE_MANAGED_SETTINGS_PATH"), true),
        (None, Some("CLAUDE_CODE_REMOTE_SETTINGS_PATH"), true),
    ];
    for (file, variable, expected) in cases {
        assert_eq!(may_apply(file, variable), expected, "{file:?} {variable:?}");
    }
}

// Covers: an environment that names no home folder counts, as nobody can tell
// what Claude Code finds in the one it uses.
// Owner: Claude Code's unattended sign-in check.
#[test]
fn an_unknown_home_folder_counts() {
    for variables in [&[][..], &[("HOME", ""), ("USERPROFILE", "")]] {
        let environment = Ambient::client(variables);
        assert!(ManagedPlaces::default().may_apply(&environment));
    }
}

// Covers: a policy in the user's registry counts once it has `Settings`.
// The key is this test's own, outside the policies Claude Code reads.
// Owner: Claude Code's unattended sign-in check.
#[cfg(windows)]
#[test]
fn a_policy_in_the_registry_is_found() {
    use windows_sys::Win32::System::Registry::{
        RegDeleteTreeW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
    };

    let key = format!(r"Software\rho-test-policy-{}", std::process::id());
    let set = |name: &str| {
        let (key, name, data) = (wide(&key), wide(name), wide("{}"));
        // SAFETY: the names end in a NUL, and `data` is as long as told.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                u32::try_from(std::mem::size_of_val(data.as_slice())).unwrap(),
            )
        };
        assert_eq!(status, 0);
    };

    let absent = has_policy(&key);
    set("Other");
    let without_settings = has_policy(&key);
    set("Settings");
    let with_settings = has_policy(&key);
    let key = wide(&key);
    // SAFETY: the name ends in a NUL and outlives the call.
    let deleted = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };

    assert_eq!(
        (absent, without_settings, with_settings, deleted),
        (false, false, true, 0)
    );
}
