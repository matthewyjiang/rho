use pretty_assertions::assert_eq;

use super::*;

fn client(name: &str) -> Option<UsedBy> {
    Some(UsedBy {
        name: name.to_owned(),
        version: "1.0.0".to_owned(),
    })
}

fn uses(entries: &[(&str, u64, Option<UsedBy>)]) -> TokenUses {
    TokenUses(
        entries
            .iter()
            .map(|(token, last_used, client)| {
                (
                    (*token).to_owned(),
                    TokenUse {
                        last_used: *last_used,
                        client: client.clone(),
                    },
                )
            })
            .collect(),
    )
}

// Covers: servers merge their uses in any order without losing each
// other's: each token keeps its latest use, and the latest client named.
// Owner: MCP server token uses.
#[test]
fn merging_keeps_each_tokens_latest_use_and_client() {
    let cases = [
        (
            "a later use replaces an earlier one, client and all",
            uses(&[("grok", 100, client("Grok"))]),
            uses(&[("grok", 200, client("Grok 2"))]),
            uses(&[("grok", 200, client("Grok 2"))]),
        ),
        (
            "an earlier use, from a server that merged late, changes nothing",
            uses(&[("grok", 200, client("Grok 2"))]),
            uses(&[("grok", 100, client("Grok"))]),
            uses(&[("grok", 200, client("Grok 2"))]),
        ),
        (
            "a later use whose client named nothing keeps the client named before",
            uses(&[("grok", 100, client("Grok"))]),
            uses(&[("grok", 200, None)]),
            uses(&[("grok", 200, client("Grok"))]),
        ),
        (
            "another token's use is added beside it",
            uses(&[("grok", 100, client("Grok"))]),
            uses(&[("claude", 50, client("Claude Desktop"))]),
            uses(&[
                ("claude", 50, client("Claude Desktop")),
                ("grok", 100, client("Grok")),
            ]),
        ),
    ];
    for (case, mut kept, newer, expected) in cases {
        kept.merge(newer);
        assert_eq!(kept, expected, "{case}");
    }
}

// Covers: two servers of one rho home each merge into the file, and it
// keeps both servers' tokens. Owner: MCP server token uses.
#[test]
fn each_servers_merge_keeps_the_others_uses() {
    let home = tempfile::tempdir().unwrap();
    update(home.path(), |kept| {
        kept.merge(uses(&[("grok", 100, client("Grok"))]));
    })
    .unwrap();
    update(home.path(), |kept| {
        kept.merge(uses(&[("claude", 200, client("Claude Desktop"))]));
    })
    .unwrap();
    assert_eq!(
        load(home.path()),
        uses(&[
            ("claude", 200, client("Claude Desktop")),
            ("grok", 100, client("Grok")),
        ])
    );
}

// Covers: a client's name and version are labels a person reads, so a
// client cannot make them carry control characters or megabytes.
// Owner: MCP server token uses.
#[test]
fn a_clients_name_drops_control_characters_and_is_cut() {
    let long = "x".repeat(MAX_LABEL_CHARS + 10);
    assert_eq!(
        UsedBy::named("Grok\u{1b}[31m Bot\n", &long),
        UsedBy {
            name: "Grok[31m Bot".to_owned(),
            version: "x".repeat(MAX_LABEL_CHARS),
        }
    );
}

// Covers: revoking a token forgets its uses, so a new token of the same
// name does not show the old one's client. Owner: MCP server token uses.
#[test]
fn forgetting_a_token_keeps_the_others_uses() {
    let home = tempfile::tempdir().unwrap();
    update(home.path(), |kept| {
        kept.merge(uses(&[
            ("claude", 200, client("Claude Desktop")),
            ("grok", 100, client("Grok")),
        ]));
    })
    .unwrap();
    forget(home.path(), "grok").unwrap();
    assert_eq!(
        load(home.path()),
        uses(&[("claude", 200, client("Claude Desktop"))])
    );
}
