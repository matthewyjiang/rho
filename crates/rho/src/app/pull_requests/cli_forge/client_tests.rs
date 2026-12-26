use super::*;
use pretty_assertions::assert_eq;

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
