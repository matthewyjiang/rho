use std::{collections::HashMap, ffi::OsString, path::PathBuf};

use pretty_assertions::assert_eq;

use super::*;

fn only(roots: &[&str]) -> Workspaces {
    Workspaces::Only(roots.iter().map(PathBuf::from).collect())
}

fn scope(access: Access, workspaces: Workspaces) -> Scope {
    Scope::of(access, workspaces)
}

/// `scope`, of a line linked machine `origin` started, capped at `cap`.
fn stamped(scope: Scope, origin: &str, cap: PermissionMode) -> Scope {
    Scope {
        origin: Some(rho_protocol::DaemonId::new(origin).unwrap()),
        max_mode: Some(ModeCap(cap)),
        ..scope
    }
}

const MAC: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

// Covers: a scope passed down only narrows: the lesser access, of two
// nested workspace roots the deeper one, and of two mode caps the stricter,
// so neither side's limit is lost; a linked machine's origin stamp, once
// either side has one, stays.
// Owner: caller-context scope.
#[test]
fn scopes_intersect_to_what_both_allow() {
    let cases = [
        (
            Scope::FULL,
            scope(Access::Read, only(&["/work"])),
            scope(Access::Read, only(&["/work"])),
        ),
        (
            scope(Access::Write, only(&["/work/a", "/work/b"])),
            scope(Access::Write, only(&["/work/a/deep", "/work", "/home"])),
            scope(Access::Write, only(&["/work/a", "/work/a/deep", "/work/b"])),
        ),
        (
            scope(Access::Write, only(&["/work/a"])),
            scope(Access::Write, only(&["/work/ab"])),
            scope(Access::Write, only(&[])),
        ),
        (
            stamped(Scope::FULL, MAC, PermissionMode::AllowEdits),
            Scope::FULL,
            stamped(Scope::FULL, MAC, PermissionMode::AllowEdits),
        ),
        (
            stamped(Scope::FULL, MAC, PermissionMode::Auto),
            Scope {
                max_mode: Some(ModeCap(PermissionMode::Supervised)),
                ..Scope::FULL
            },
            stamped(Scope::FULL, MAC, PermissionMode::Supervised),
        ),
    ];
    for (left, right, both) in cases {
        assert_eq!(
            (left.intersect(&right), right.intersect(&left)),
            (both.clone(), both)
        );
    }
}

// Covers: the context a parent writes into a child's environment is the one
// the child reads back; unset variables read as a person's context, and a
// set variable that does not parse is an error rather than no limit.
// Owner: caller-context environment encoding.
#[test]
fn a_context_reads_back_from_the_environment_it_wrote() {
    let read = |variables: &[(&str, &str)]| {
        let variables: HashMap<String, OsString> = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(value)))
            .collect();
        CallerContext::from_env(|name| variables.get(name).cloned())
            .map_err(|error| error.to_string())
    };
    let restricted = CallerContext {
        depth: 2,
        scope: scope(Access::Read, only(&["/work"])),
    };
    let written: Vec<(&str, String)> = restricted.env();
    let written: Vec<(&str, &str)> = written
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();

    assert_eq!(
        [
            read(&written),
            read(&[]),
            read(&[(SESSION_DEPTH_ENV, "two")]),
            read(&[(SESSION_SCOPE_ENV, "write")]),
        ],
        [
            Ok(restricted),
            Ok(CallerContext::ROOT),
            Err("RHO_SESSION_DEPTH=\"two\" is not a depth".into()),
            Err("RHO_SESSION_SCOPE=\"write\" is not a scope".into()),
        ]
    );
    assert_eq!(
        CallerContext::ROOT.env(),
        vec![(SESSION_DEPTH_ENV, "0".to_owned())]
    );
}

// Covers: a person's terminal or a person's trigger taken for a session's
// agent, since a command of that session started the daemon whose
// environment stands for the login.
// Owner: caller context.
#[test]
fn a_login_is_in_no_session() {
    let daemons = [
        ("PATH", "/bin"),
        ("RHO_SESSION_ID", "someone"),
        ("RHO_SESSION_DEPTH", "2"),
        ("RHO_SESSION_SCOPE", "scope"),
    ];
    let daemons = daemons.map(|(name, value)| (name.to_owned(), value.to_owned()));
    let environment =
        rho_host_process::child_env::without_names(daemons.into_iter().collect(), SESSION_NAMES);
    assert_eq!(environment.iter().collect::<Vec<_>>(), [("PATH", "/bin")]);
}
