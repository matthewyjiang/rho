use pretty_assertions::assert_eq;

use super::*;

// Covers: each account `gh auth status --json hosts` names is listed by
// host: signed in with its details; a token the forge refused, said for
// people rather than as gh's raw 401; and a forge gh couldn't reach, in gh's
// first line. Where each token comes from reads as the keyring, a variable or
// a file, and empty scopes as none.
// Owner: pull request providers.
#[test]
fn accounts_read_as_gh_lists_them() {
    // Real `gh auth status --json hosts` accounts, from rho-ui's tests.
    let listed = br#"{"hosts":{
        "github.com":[{"state":"success","active":true,"host":"github.com","login":"octocat","tokenSource":"/home/me/.config/gh/hosts.yml","scopes":"repo, workflow","gitProtocol":"ssh"}],
        "ghe.example.com":[{"state":"error","error":"non-200 OK status code: 401 Unauthorized body: \"{}\"","active":true,"host":"ghe.example.com","login":"","tokenSource":"GH_TOKEN","gitProtocol":"https"}],
        "z.example.com":[{"state":"error","error":"Get \"https://z.example.com/\": dial tcp: connection refused\nretry later","active":false,"host":"z.example.com","login":"octocat","tokenSource":"keyring","scopes":""}]
    }}"#;
    let refused = GhAuth::Refused {
        why: "GitHub refused its token.".to_owned(),
    };
    let unreachable = GhAuth::Unreachable {
        why: "Get \"https://z.example.com/\": dial tcp: connection refused".to_owned(),
    };
    assert_eq!(
        accounts(listed),
        Some(vec![
            GhAccount::new("ghe.example.com", "", true, refused).with_details(
                Some("https".to_owned()),
                Some(GhTokenSource::Variable {
                    name: "GH_TOKEN".to_owned(),
                }),
                None,
            ),
            GhAccount::new("github.com", "octocat", true, GhAuth::SignedIn).with_details(
                Some("ssh".to_owned()),
                Some(GhTokenSource::File {
                    path: HostPath::new("/home/me/.config/gh/hosts.yml"),
                }),
                Some("repo, workflow".to_owned()),
            ),
            GhAccount::new("z.example.com", "octocat", false, unreachable).with_details(
                None,
                Some(GhTokenSource::Keyring),
                None,
            ),
        ])
    );
}
