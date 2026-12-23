use std::fs;

use pretty_assertions::assert_eq;
use rho_providers::credentials::{save_openrouter_oauth_key, MemoryCredentialStore};

use super::*;

fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    crate::paths::process_env_lock()
}

// Covers: an environment backend overrides the configured one and says so,
// config comes next, the OS store is the default, and an unknown
// environment value is an error instead of a silent fallback.
// Owner: credential store backend resolution
#[test]
fn environment_backend_overrides_config_and_rejects_unknown_values() {
    use CredentialStoreBackend::{File, Os};
    let resolve = |environment: Option<&str>, config| {
        selection::parse_environment(environment)
            .map(|environment| StoreSelection::resolve(environment, config))
    };
    let selected = |backend, selected_by| StoreSelection {
        backend,
        selected_by,
    };
    assert_eq!(
        [
            resolve(Some("os"), Some(File)).unwrap(),
            resolve(Some(" "), Some(File)).unwrap(),
            resolve(None, None).unwrap(),
        ],
        [
            selected(Os, SelectedBy::Environment),
            selected(File, SelectedBy::Config),
            selected(Os, SelectedBy::Default),
        ]
    );
    assert!(resolve(Some("plaintext-maybe"), Some(File)).is_err());
}

#[test]
fn set_backend_persists_in_config() {
    let _guard = env_lock();
    let rho_dir = tempfile::tempdir().unwrap();
    let path = rho_dir.path().join("config.toml");
    fs::write(
        &path,
        r#"
[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
"#,
    )
    .unwrap();

    let previous = std::env::var_os("RHO_HOME");
    std::env::set_var("RHO_HOME", rho_dir.path());

    // Use the file backend so CI hosts without an OS keyring still exercise
    // persistence + activation.
    let result = std::panic::catch_unwind(|| {
        let saved = set_backend(CredentialStoreBackend::File, Some(path.clone())).unwrap();
        assert_eq!(saved, path);

        let config = Config::load(Some(path.clone())).unwrap();
        assert_eq!(config.credential_store, Some(CredentialStoreBackend::File));
        let text = fs::read_to_string(saved).unwrap();
        assert!(text.contains("credential_store = \"file\""));
    });

    match previous {
        Some(value) => std::env::set_var("RHO_HOME", value),
        None => std::env::remove_var("RHO_HOME"),
    }
    result.unwrap();
}

#[test]
fn saved_policy_backend_reads_legacy_without_deleting() {
    let _guard = env_lock();
    let rho_dir = tempfile::tempdir().unwrap();
    let config_path = rho_dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"
[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
"#,
    )
    .unwrap();
    let legacy_path = rho_dir.path().join(LEGACY_POLICY_FILE);
    fs::write(&legacy_path, "file\n").unwrap();

    let previous = std::env::var_os("RHO_HOME");
    std::env::set_var("RHO_HOME", rho_dir.path());

    let result = std::panic::catch_unwind(|| {
        let backend = saved_policy_backend(Some(&config_path)).unwrap();
        assert_eq!(backend, Some(CredentialStoreBackend::File));
        assert!(
            legacy_path.exists(),
            "status/read must not delete legacy policy"
        );
    });

    match previous {
        Some(value) => std::env::set_var("RHO_HOME", value),
        None => std::env::remove_var("RHO_HOME"),
    }
    result.unwrap();
}

#[test]
fn configured_provider_rebuild_uses_selected_auth_mode() {
    let store = Arc::new(MemoryCredentialStore::default());
    save_openrouter_oauth_key(store.as_ref(), "oauth-secret").unwrap();
    let config = Config::with_model("openrouter", "openai/gpt-4o", "openrouter-oauth");

    let provider = build_provider_from_config(&config, store).unwrap();

    assert_eq!(provider.identity().provider, "openrouter");
    assert_eq!(provider.identity().model, "openai/gpt-4o");
}

#[test]
fn initialize_from_config_migrates_legacy_policy_into_config() {
    let _guard = env_lock();
    let rho_dir = tempfile::tempdir().unwrap();
    let config_path = rho_dir.path().join("config.toml");
    fs::write(
        &config_path,
        r#"
[model]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
"#,
    )
    .unwrap();
    let legacy_path = rho_dir.path().join(LEGACY_POLICY_FILE);
    fs::write(&legacy_path, "file\n").unwrap();

    let previous = std::env::var_os("RHO_HOME");
    std::env::set_var("RHO_HOME", rho_dir.path());

    let result = std::panic::catch_unwind(|| {
        let mut config = Config::load(Some(config_path.clone())).unwrap();
        assert!(config.credential_store.is_none());
        initialize_from_config(&mut config, &config_path).unwrap();
        assert_eq!(config.credential_store, Some(CredentialStoreBackend::File));
        assert!(
            !legacy_path.exists(),
            "startup migration removes legacy file"
        );
        let reloaded = Config::load(Some(config_path.clone())).unwrap();
        assert_eq!(
            reloaded.credential_store,
            Some(CredentialStoreBackend::File)
        );
    });

    match previous {
        Some(value) => std::env::set_var("RHO_HOME", value),
        None => std::env::remove_var("RHO_HOME"),
    }
    result.unwrap();
}

// Covers: a first credential read while `config.toml` keeps changing opens
// no store, which would stay the process's, while a file that is broken
// still leaves the default one and an environment choice needs no file.
// Owner: credential store backend resolution
#[test]
fn a_config_still_being_saved_chooses_no_store() {
    use CredentialStoreBackend::{File, Os};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    fs::write(&path, "").unwrap();
    let read = || Ok(Config::load(Some(path.clone()))?.credential_store);
    let (saving, mut lines) = (path.clone(), 0);
    crate::settled_file::clock::on_pause(move |_| {
        lines += 1;
        fs::write(&saving, format!("# {lines}\n")).unwrap();
    });
    assert!(matches!(
        backend_from(None, read),
        Err(CredentialError::StoreUnavailable(_))
    ));
    assert_eq!(backend_from(Some(File), read).unwrap(), File);

    crate::settled_file::clock::on_pause(|_| {});
    fs::write(&path, "[behavior").unwrap();
    assert_eq!(backend_from(None, read).unwrap(), Os);
}
