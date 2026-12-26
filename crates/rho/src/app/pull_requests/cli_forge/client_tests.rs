use super::*;
use pretty_assertions::assert_eq;

// Covers: the selected login reaches tea even when another account is the default.
// Owner: CLI transport
#[cfg(unix)]
#[tokio::test]
async fn tea_uses_only_the_saved_login_and_keeps_process_failures_retryable() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_str().unwrap();
    let env: ClientEnvironment = [
        ("HOME".into(), home.to_owned()),
        ("PATH".into(), home.to_owned()),
        ("GITEA_INSTANCE_URL".into(), "https://other.invalid".into()),
        ("GITEA_TOKEN".into(), "override".into()),
        ("HTTPS_PROXY".into(), "http://proxy.invalid".into()),
        ("no_proxy".into(), "localhost".into()),
    ]
    .into_iter()
    .collect();
    crate::executable::write_program(
        &dir.path().join("tea"),
        r#"#!/bin/sh
[ -z "$GITEA_INSTANCE_URL$GITEA_TOKEN" ] || exit 1
[ "$HTTPS_PROXY" = http://proxy.invalid ] && [ "$no_proxy" = localhost ] || exit 1
case "$*" in
  'login list --output json')
    if [ -f broken ]; then echo private-diagnostic >&2; exit 1; fi
    echo '[{"name":"other","url":"https://gitea.com","default":"true"},{"name":"work","url":"https://codeberg.org"}]' ;;
  'api --login work --method GET --include /user')
    echo 'HTTP/2.0 200 OK' >&2
    echo '{"login":"alice"}' ;;
  *) exit 1 ;;
esac
"#,
    );
    let api = Api::new(Site::Codeberg, env.clone()).await.unwrap();
    assert_eq!(api.account().await.unwrap(), "alice");
    std::fs::write(dir.path().join("broken"), "").unwrap();
    let Err(error) = Api::new(Site::Codeberg, env).await else {
        panic!("accepted a failed login listing")
    };
    assert_eq!(error.definite(), None);
    assert!(!error.to_string().contains("private-diagnostic"));
}

#[test]
fn tea_uses_the_exact_server_not_the_login_name_or_default() {
    let login = |name: &str, url: &str| Login {
        name: name.into(),
        url: url.into(),
    };
    let codeberg = || login("work", "https://codeberg.org/");
    let other = login("codeberg.org", "https://gitea.com");
    assert_eq!(
        tea_login(Site::Codeberg, vec![other, codeberg()]).unwrap(),
        "work"
    );
    for logins in [
        vec![login("work", "https://codeberg.org.example")],
        vec![login("work", "http://codeberg.org")],
        vec![codeberg(), login("WORK", "https://gitea.com")],
        vec![codeberg(), login("other", "https://codeberg.org")],
    ] {
        assert!(tea_login(Site::Codeberg, logins).is_err());
    }
}

#[test]
fn a_successful_tea_process_can_still_report_an_http_error() {
    assert_eq!(
        tea_status(b"HTTP/2.0 401 Unauthorized\nContent-Type: application/json\n"),
        Some(401)
    );
    assert_eq!(tea_status(b"unexpected output"), None);
}
