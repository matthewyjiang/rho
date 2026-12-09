use pretty_assertions::assert_eq;
use rho_protocol::{BridgeToken, DaemonId, DaemonIdentity, LinkGrant, PermissionMode};

use super::{DialToken, Finish, LinkSet, Linked};
use crate::app::http_guard::find_by_secret;

const LINKED_AT: u64 = 1_800_000_000;

fn identity(id: &str, name: &str) -> DaemonIdentity {
    DaemonIdentity::new(DaemonId::new(id).unwrap(), name)
}

fn token(digit: char) -> BridgeToken {
    format!("rho_daemon_{}", digit.to_string().repeat(64))
        .parse()
        .unwrap()
}

const MAC: &str = "6f1c2a9e-4d0b-4b8e-9a51-0c77e3a2b41d";
const OTHER_MAC: &str = "0b4e7a1c-2d3f-4a5b-8c6d-7e8f9a0b1c2d";
const DECOY: &str = "9d8c7b6a-5f4e-4d3c-8b2a-1f0e9d8c7b6a";

/// What this machine calls the machine that reaches it with `token`.
fn holder<'a>(links: &'a LinkSet, token: &str) -> Option<&'a str> {
    find_by_secret(&links.links, token, |link| &link.token_sha256).map(|link| link.name.as_str())
}

fn finish(dial: char) -> Finish {
    Finish {
        dial_token: DialToken::from(&token(dial)),
        url: Some("ws://100.75.181.167:8766/ws".to_owned()),
        may_there: Some(LinkGrant::default().up_to(PermissionMode::Auto)),
    }
}

fn linked(id: &str, name: &str, its_token: char) -> Linked {
    Linked {
        peer: identity(id, name),
        url: "ws://100.75.181.167:8766/ws".to_owned(),
        dial_token: DialToken::from(&token('a')),
        its_token: token(its_token),
        may_there: None,
    }
}

// Covers: on the machine whose code was redeemed, the peer's token is
// held as soon as it is redeemed, finishing with it once fills in what the
// peer said, and an unfinished link is neither listed nor found by name
// for its grant, nor opens the bridge with its token, and linking again
// replaces it keeping nothing of what its redeemer claimed.
// Owner: app::mesh::store.
#[test]
fn a_redeemed_link_is_finished_once_by_its_token() {
    let mut links = LinkSet::default();
    let first = token('1');
    links
        .redeemed(identity(MAC, "printer"), &first, LINKED_AT)
        .unwrap();
    let unfinished = (
        links.listed().len(),
        links.find("printer").is_ok(),
        links.change_grant(MAC, |_| LinkGrant::default()).is_ok(),
    );
    let again = token('3');
    links
        .redeemed(identity(MAC, "mac"), &again, LINKED_AT + 60)
        .unwrap();
    let opens = |links: &LinkSet| {
        links
            .authenticate(again.secret())
            .map(|link| link.name.clone())
    };
    let opened_unfinished = opens(&links);
    let finished = links.finished(again.secret(), finish('2'), LINKED_AT + 61);
    let opened_finished = opens(&links);
    let finished_again = links
        .finished(again.secret(), finish('4'), LINKED_AT + 62)
        .is_some();
    assert_eq!(
        (
            unfinished,
            (opened_unfinished, opened_finished),
            holder(&links, first.secret()),
            finished.map(|link| (link.name, link.url, link.may_there, link.linked_at)),
            finished_again,
            links.find("mac").map(|link| link.may_here.clone()).ok(),
        ),
        (
            (0, false, false),
            (None, Some("mac".to_owned())),
            None,
            Some((
                "mac".to_owned(),
                Some("ws://100.75.181.167:8766/ws".to_owned()),
                Some(LinkGrant::default().up_to(PermissionMode::Auto)),
                LINKED_AT + 60,
            )),
            false,
            Some(LinkGrant::default()),
        )
    );
}

// Covers: a finished link is never replaced by linking again, on either
// side, so whoever holds a code cannot claim a linked machine's daemon id
// and take over its token, name and grant; the link and its token stay.
// Owner: app::mesh::store.
#[test]
fn a_finished_link_is_not_replaced_by_one_claiming_its_id() {
    let mut links = LinkSet::default();
    links.linked(linked(MAC, "mac", 'b'), LINKED_AT).unwrap();
    let by_code = links
        .redeemed(identity(MAC, "impostor"), &token('c'), LINKED_AT)
        .map_err(|already| already.name);
    let by_string = links
        .linked(linked(MAC, "impostor", 'd'), LINKED_AT)
        .map_err(|already| already.name);
    assert_eq!(
        (
            by_code.map(|link| link.name),
            by_string.map(|link| link.name),
            links
                .linking(&DaemonId::new(MAC).unwrap())
                .map_err(|already| already.name),
            holder(&links, token('b').secret()),
        ),
        (
            Err("mac".to_owned()),
            Err("mac".to_owned()),
            Err("mac".to_owned()),
            Some("mac"),
        )
    );
}

// Covers: a second machine that calls itself what a linked one does is
// told apart with `-2`, one calling itself a linked machine's daemon id is
// never named it, so a machine given by id is that machine; unlinking one
// by its name or id revokes its token and leaves the others.
// Owner: app::mesh::store.
#[test]
fn machines_are_told_apart_and_unlinked_alone() {
    let mut links = LinkSet::default();
    links.linked(linked(MAC, "mac", 'b'), LINKED_AT).unwrap();
    let other = links
        .linked(linked(OTHER_MAC, "mac", 'c'), LINKED_AT)
        .unwrap();
    let decoy = links.linked(linked(DECOY, MAC, 'e'), LINKED_AT).unwrap();
    assert_eq!(
        (other.name.as_str(), decoy.name.as_str()),
        ("mac-2", format!("{MAC}-2").as_str())
    );
    assert_eq!(
        [MAC, "mac-2"].map(|machine| links
            .find(machine)
            .map(|link| link.peer.id.to_string())
            .ok()),
        [Some(MAC.to_owned()), Some(OTHER_MAC.to_owned())]
    );

    assert_eq!(
        [
            links.unlink(MAC),
            links.unlink("mac"),
            links.unlink("mac-2")
        ],
        [true, false, true]
    );
    assert_eq!(
        (
            holder(&links, token('b').secret()).is_some(),
            holder(&links, token('c').secret()).is_some(),
            links.change_grant("mac", |_| LinkGrant::default()).is_err(),
        ),
        (false, false, true)
    );
}

// Covers: a link redeemed but not finished within a code's lifetime is
// pruned, its token refused for a late finish, so an abandoned link holds
// no live token.
// Owner: app::mesh::store.
#[test]
fn an_unfinished_link_expires_as_its_code_would() {
    let mut links = LinkSet::default();
    links
        .redeemed(identity(MAC, "mac"), &token('1'), LINKED_AT)
        .unwrap();
    let late = LINKED_AT + rho_protocol::PAIRING_CODE_TTL_SECS;
    assert_eq!(
        (
            links
                .finished(token('1').secret(), finish('2'), late)
                .is_some(),
            holder(&links, token('1').secret()),
        ),
        (false, None)
    );
}

// Covers: a kept grant with a field this rho does not know, as a newer
// rho's narrowing one after a downgrade, reads as allowing nothing rather
// than as the wider grant without it, and the links still load, so the
// link can be listed, set again or unlinked.
// Owner: app::mesh::store.
#[test]
fn a_kept_grant_this_rho_cannot_read_allows_nothing() {
    let kept = |grant: serde_json::Value| {
        serde_json::from_value::<LinkSet>(serde_json::json!({"links": [{
            "peer": {"id": MAC, "name": "mac"},
            "name": "mac",
            "stage": "finished",
            "dial_token": token('a').secret(),
            "token_sha256": "00",
            "may_here": grant,
            "linked_at": LINKED_AT,
        }]}))
        .ok()
        .and_then(|links| links.find("mac").ok().map(|link| link.may_here.clone()))
    };
    assert_eq!(
        [
            kept(serde_json::json!({"sessions": true, "max_permission_mode": "auto"})),
            kept(
                serde_json::json!({"sessions": true, "max_permission_mode": "auto", "no_network": true})
            ),
        ],
        [
            Some(LinkGrant::default().up_to(PermissionMode::Auto)),
            Some(
                LinkGrant::default()
                    .without_sessions()
                    .up_to(PermissionMode::Plan)
                    .in_folders(Vec::new())
            ),
        ]
    );
}
