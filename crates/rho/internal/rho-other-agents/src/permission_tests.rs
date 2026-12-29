use pretty_assertions::assert_eq;
use rho_sdk::{CapabilityKind, PolicyDecision};

use super::PermissionMode;

#[test]
fn config_value_parsing_trims_and_rejects_unknown_values() {
    for (value, expected) in [
        ("  Plan  ", PermissionMode::Plan),
        ("SUPERVISED", PermissionMode::Supervised),
        ("allow_edits", PermissionMode::AllowEdits),
        ("allow-edits", PermissionMode::AllowEdits),
        ("auto", PermissionMode::Auto),
        ("bypass", PermissionMode::Bypass),
    ] {
        assert_eq!(
            value.parse::<PermissionMode>().unwrap(),
            expected,
            "{value}"
        );
    }
    assert_eq!(PermissionMode::AllowEdits.as_str(), "allow_edits");
    for invalid in ["paranoid", ""] {
        assert!(invalid.parse::<PermissionMode>().is_err(), "{invalid:?}");
    }
}

// Covers: the per-mode capability table: bypass allows everything, plan
// denies and supervised/allow-edits/auto ask only for write, process, and
// session control, so watching another session is free and acting on one
// is gated (#1714).
// Owner: application permission policy
#[test]
fn decision_for_follows_the_mode_table() {
    let ask = PolicyDecision::RequireApproval {
        // Boilerplate reasons stay empty; the approval surface is the signal.
        reason: String::new(),
    };
    for kind in all_capability_kinds() {
        let plan_deny = PolicyDecision::Deny {
            reason: match kind {
                CapabilityKind::SessionControl => "session control is not allowed in plan mode",
                _ => "capability is not allowed in plan mode",
            }
            .into(),
        };
        let gated = matches!(
            kind,
            CapabilityKind::Write | CapabilityKind::Process | CapabilityKind::SessionControl
        );
        let gate = |decision: &PolicyDecision| {
            if gated {
                decision.clone()
            } else {
                PolicyDecision::Allow
            }
        };
        for (mode, expected) in [
            (PermissionMode::Bypass, PolicyDecision::Allow),
            (PermissionMode::Plan, gate(&plan_deny)),
            (PermissionMode::Supervised, gate(&ask)),
            (PermissionMode::AllowEdits, gate(&ask)),
            (PermissionMode::Auto, gate(&ask)),
        ] {
            assert_eq!(mode.decision_for(kind), expected, "{mode:?} {kind:?}");
        }
    }
}

fn all_capability_kinds() -> [CapabilityKind; 7] {
    [
        CapabilityKind::Read,
        CapabilityKind::Write,
        CapabilityKind::Process,
        CapabilityKind::Network,
        CapabilityKind::Skill,
        CapabilityKind::InstructionDiscovery,
        CapabilityKind::SessionControl,
    ]
}

// Covers: a mode a runtime does not admit gives way to the closest one it
// admits that is at least as strict, never a looser one, and to nothing
// when it admits none that strict (the handoff to another runtime's rule).
// Owner: application permission policy
#[test]
fn a_mode_gives_way_to_the_closest_admitted_one_at_least_as_strict() {
    use PermissionMode::{AllowEdits, Auto, Bypass, Plan, Supervised};
    let antigravity = [Bypass, Plan];
    let unattended_claude = [Bypass, Auto, AllowEdits, Plan];
    let cases = [
        (
            "an admitted mode stays",
            Bypass,
            &antigravity[..],
            Some(Bypass),
        ),
        ("auto gives way to plan", Auto, &antigravity[..], Some(Plan)),
        (
            "supervised gives way to plan, not to a looser mode",
            Supervised,
            &unattended_claude[..],
            Some(Plan),
        ),
        (
            "allow edits stays where admitted",
            AllowEdits,
            &unattended_claude[..],
            Some(AllowEdits),
        ),
        ("nothing at least as strict", Plan, &[Bypass][..], None),
    ];
    for (name, mode, admitted, expected) in cases {
        assert_eq!(
            mode.closest_at_least_as_strict(admitted.iter().copied()),
            expected,
            "{name}"
        );
    }
}
