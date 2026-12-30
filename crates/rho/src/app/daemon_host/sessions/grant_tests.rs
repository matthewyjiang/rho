use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::*;
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::caller_context::{Access, Scope};
use rho_sessions::hooks::{Presence, Watch};

fn grant(depth: u32, access: Access, roots: Option<&[&str]>) -> CallerContext {
    CallerContext {
        depth,
        scope: Scope::of(
            access,
            roots.map_or(Workspaces::Any, |roots| {
                Workspaces::Only(roots.iter().map(PathBuf::from).collect())
            }),
        ),
    }
}

// Covers: a session another session starts never opens with more than a
// session its parent's turn starts may have, whatever the request asks
// for: one level deeper than the parent at least, with no access or
// workspace the parent lacks; a request that asks for less keeps less; and
// a parent the daemon holds no grant for leaves what was asked (#1796).
// Owner: daemon session grants.
#[test]
fn a_child_opens_with_no_more_than_its_parents_turn_could_give() {
    let work = Some(["/work"].as_slice());
    let cases = [
        (
            "asking for everything under a limited parent",
            CallerContext::ROOT,
            Some(grant(1, Access::Write, work)),
            grant(2, Access::Write, work),
        ),
        (
            "asking for everything under a person's session",
            CallerContext::ROOT,
            Some(CallerContext::ROOT),
            grant(1, Access::Write, None),
        ),
        (
            "asking for less than the parent has",
            grant(4, Access::Read, Some(&["/work/deep"])),
            Some(grant(1, Access::Write, work)),
            grant(4, Access::Read, Some(&["/work/deep"])),
        ),
        (
            "asking for a workspace the parent does not reach",
            grant(2, Access::Write, Some(&["/home"])),
            Some(grant(1, Access::Read, work)),
            grant(2, Access::Read, Some(&[])),
        ),
        (
            "a parent no job of the daemon writes",
            grant(1, Access::Write, work),
            None,
            grant(1, Access::Write, work),
        ),
    ];
    for (name, asked, parents, limit) in cases {
        assert_eq!(opening(asked, parents.as_ref()), limit, "{name}");
    }
}

// Covers: a session the daemon opens again without the hooks trust it had
// knows that Rho withheld it, also when an earlier such opening did, and one
// that never had the trust does not. A miss refuses each prompt of the
// client that trusted the hooks, or takes one that grants new trust.
// Owner: unit (what a request brings a session)
#[test]
fn an_opening_knows_whether_rho_withheld_its_hooks_trust() {
    use HooksSaid::{Trust, Withheld};
    use ProjectTrust::{Trusted, Untrusted};
    let trusting = |hooks| ProjectTrusts {
        hooks,
        ..ProjectTrusts::UNTRUSTED
    };
    let cases = [
        (Trust(Trusted), Trusted, Trusted, Trust(Trusted)),
        (Trust(Trusted), Trusted, Untrusted, Withheld),
        (Withheld, Untrusted, Untrusted, Withheld),
        (Trust(Trusted), Untrusted, Untrusted, Trust(Untrusted)),
    ];
    for (said, had, left, expected) in cases {
        let with = OpenWith {
            environment: Ambient::client(&[]),
            hooks: said,
            setup: SessionSetup::default(),
            watch: Watch::new(Presence::NobodyThere),
            grant: CallerContext::ROOT,
        };
        assert_eq!(
            with.holding(trusting(had), trusting(left)).hooks,
            expected,
            "{said:?}, had {had:?}, left {left:?}"
        );
    }
}
