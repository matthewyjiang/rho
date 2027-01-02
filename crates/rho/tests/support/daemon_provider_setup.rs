//! Saving a provider through its setup form, `rho/provider/setup`, over the
//! daemon's socket, against a provider that checks every key over real HTTP.

use std::{
    net::TcpListener,
    sync::{Arc, Mutex},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{ProviderList, ProviderSetup},
    Client, ClientEnvironment, ProviderListParams, ProviderSetupParams, ProviderSetupResponse,
    SetupConnected, SetupMethod, SetupValues,
};
use rho_providers::credentials::CredentialStore;

use super::{
    auth::{Fixture, FIRST_KEY, KEY_ACCOUNT},
    key_checking_provider::{spawn_provider, spawn_provider_with},
};

const CREATE: &str = "+openai-compatible";
const PROXY: &str = "+cliproxyapi";

struct Setup {
    client: Client,
    environment: ClientEnvironment,
}

impl Setup {
    async fn connect(fixture: &Fixture) -> Self {
        Self {
            client: fixture.sandbox.connect().await,
            environment: fixture.sandbox.client_environment(),
        }
    }

    async fn method(&self, id: &str) -> SetupMethod {
        let params = ProviderListParams::new(self.environment.clone());
        let listed = self.client.request::<ProviderList>(&params).await.unwrap();
        listed
            .providers
            .into_iter()
            .flat_map(|entry| entry.setup.methods)
            .find(|method| method.id == id)
            .unwrap_or_else(|| panic!("no method {id}"))
    }

    /// Submits method `id`, as it is offered now, with `values` over what the
    /// form starts with.
    async fn submit(
        &self,
        id: &str,
        values: &[(&str, &str)],
        key: Option<&str>,
        model: Option<&str>,
    ) -> ProviderSetupResponse {
        let method = self.method(id).await;
        let mut all: SetupValues = method
            .fields
            .iter()
            .filter_map(|field| {
                let value = field.input.default_value()?;
                Some((field.id.clone(), value.to_owned()))
            })
            .collect();
        all.extend(
            values
                .iter()
                .map(|(id, value)| ((*id).into(), (*value).into())),
        );
        let mut params = ProviderSetupParams::new(&method, all, self.environment.clone());
        params.key = key.map(Into::into);
        params.model = model.map(Into::into);
        self.client.request::<ProviderSetup>(&params).await.unwrap()
    }
}

fn connected(response: ProviderSetupResponse) -> SetupConnected {
    match response {
        ProviderSetupResponse::Connected(connected) => connected,
        other => panic!("not connected: {other:?}"),
    }
}

fn invalid_field(response: ProviderSetupResponse) -> Option<String> {
    match response {
        ProviderSetupResponse::Invalid { field, .. } => field,
        other => panic!("not refused: {other:?}"),
    }
}

// Covers: a key its provider can't be asked about must still be savable, with
// a model the person names, even while the list an earlier key gave is fresh;
// the answer says what was signed in to and that nobody checked it.
// Owner: daemon provider setup, over the real socket and HTTP.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_nobody_can_check_is_saved_with_a_named_model() {
    let valid = Arc::new(Mutex::new(FIRST_KEY.to_owned()));
    let listing = Arc::new(Mutex::new(None));
    let address = spawn_provider_with(Arc::clone(&valid), Arc::clone(&listing));
    let address = format!("http://{address}/v1");
    let fixture = Fixture::start(&valid, &[]).await;
    let setup = Setup::connect(&fixture).await;

    let values = [("name", "lab"), ("address", address.as_str())];
    let first = connected(setup.submit(CREATE, &values, Some(FIRST_KEY), None).await);
    assert_eq!(
        (first.auth.as_str(), first.models.len(), first.checked),
        ("lab-api-key", 1, true)
    );

    let edit = "lab:lab-api-key";
    for status in [
        "403 Forbidden",
        "404 Not Found",
        "429 Too Many Requests",
        "503 Service Unavailable",
    ] {
        *listing.lock().unwrap() = Some(status);
        let key = format!("key after {status}");
        let asked = setup.submit(edit, &[], Some(&key), None).await;
        assert!(
            matches!(asked, ProviderSetupResponse::Manual { .. }),
            "{status}: {asked:?}"
        );
        let saved = connected(setup.submit(edit, &[], Some(&key), Some("private")).await);
        assert_eq!(
            (saved.auth.as_str(), saved.checked, saved.model.as_deref()),
            ("lab-api-key", false, Some("private")),
            "{status}"
        );
        let stored = fixture.store.get_secret("provider:lab:api-key").unwrap();
        assert_eq!(stored, Some(key));
    }

    // Without a key it signs in to the keyless profile.
    let values = [("name", "open"), ("address", address.as_str())];
    let open = connected(setup.submit(CREATE, &values, None, Some("private")).await);
    assert_eq!((open.auth.as_str(), open.checked), ("none", false));
    // A provider whose models ship with rho is never asked about a key.
    let xai = connected(
        setup
            .submit("xai:xai-api-key", &[], Some("any"), None)
            .await,
    );
    assert_eq!((xai.auth.as_str(), xai.checked), ("xai-api-key", false));
}

// Covers: a form must not send a saved key in clear text, take a name in use,
// or overwrite settings changed since it opened, and says which field to fix.
// Owner: daemon provider setup, over the real socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_form_sends_and_saves_nothing() {
    let valid = Arc::new(Mutex::new(FIRST_KEY.to_owned()));
    let fixture = Fixture::start(&valid, &[]).await;
    let setup = Setup::connect(&fixture).await;
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let address = server.local_addr().unwrap();
    let path = &fixture.sandbox.isolated.config_path;
    let mut config: toml::Table = std::fs::read_to_string(path).unwrap().parse().unwrap();
    config["providers"]["custom"]["mock"]["base_url"] = format!("https://{address}/v1").into();
    std::fs::write(path, config.to_string()).unwrap();
    fixture.store.set_secret(KEY_ACCOUNT, FIRST_KEY).unwrap();
    let before = std::fs::read(path).unwrap();

    let clear = format!("http://{address}/v1");
    let clear = [("address", clear.as_str())];
    let moved = setup.submit("mock:mock-api-key", &clear, None, None).await;
    assert_eq!(invalid_field(moved).as_deref(), Some("key"));
    let taken = setup.submit(CREATE, &[("name", "mock")], None, None).await;
    assert_eq!(invalid_field(taken).as_deref(), Some("name"));

    let mut stale = setup.method("mock:mock-api-key").await;
    stale.revision = "older".into();
    let params = ProviderSetupParams::new(&stale, SetupValues::new(), setup.environment.clone());
    let refused = setup.client.request::<ProviderSetup>(&params).await;
    assert_eq!(invalid_field(refused.unwrap()), None);

    assert!(server.accept().is_err(), "the key's old server was asked");
    assert_eq!(std::fs::read(path).unwrap(), before);
}

// Covers: a sign-in that is saved must not be reported as failed because its
// model list could not be kept; the log says why, without the key.
// Owner: daemon provider setup, over the real socket and HTTP.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_sign_in_succeeds_without_its_model_list() {
    let valid = Arc::new(Mutex::new(FIRST_KEY.to_owned()));
    let address = format!("http://{}/v1", spawn_provider(Arc::clone(&valid)));
    let blocked = tempfile::NamedTempFile::new().unwrap();
    let fixture = Fixture::start_with(&valid, |command| {
        command.env("XDG_CACHE_HOME", blocked.path());
    })
    .await;
    let setup = Setup::connect(&fixture).await;

    let values = [("name", "lab"), ("address", address.as_str())];
    let saved = connected(setup.submit(CREATE, &values, Some(FIRST_KEY), None).await);

    assert!(saved.checked);
    let log = fixture.sandbox.isolated.daemon_log();
    assert!(log.contains("could not save a model list"), "{log}");
    assert!(!log.contains(FIRST_KEY), "{log}");
    let config = std::fs::read_to_string(&fixture.sandbox.isolated.config_path).unwrap();
    assert!(config.contains(&address), "{config}");
}

// Covers: CLIProxyAPI can be set up before the config names it, and its saved
// key must not go to another base on the same server.
// Owner: daemon provider setup, over the real socket and HTTP.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proxy_key_stays_with_its_exact_base() {
    let valid = Arc::new(Mutex::new(FIRST_KEY.to_owned()));
    let server = spawn_provider(Arc::clone(&valid));
    let fixture = Fixture::start(&valid, &[]).await;
    let setup = Setup::connect(&fixture).await;
    let config = || std::fs::read_to_string(&fixture.sandbox.isolated.config_path).unwrap();
    let before = config();

    let team = format!("http://{server}/team/v1");
    let team = [("address", team.as_str())];
    let refused = setup.submit(PROXY, &team, Some("wrong"), None).await;
    assert_eq!(invalid_field(refused).as_deref(), Some("key"));
    assert_eq!(config(), before);

    let saved = connected(setup.submit(PROXY, &team, Some(FIRST_KEY), None).await);
    assert_eq!(
        (saved.provider.as_str(), saved.models.len(), saved.checked),
        ("cliproxyapi", 1, true)
    );
    let kept = connected(setup.submit(PROXY, &[], None, None).await);
    assert!(kept.checked);

    let before = config();
    let other = format!("http://{server}/other/v1");
    let moved = setup
        .submit(PROXY, &[("address", other.as_str())], None, None)
        .await;
    assert_eq!(invalid_field(moved).as_deref(), Some("key"));
    assert_eq!(config(), before);
}
