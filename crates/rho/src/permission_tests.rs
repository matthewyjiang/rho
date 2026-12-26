use std::{ffi::OsString, path::Path, process::Command};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use rho_sdk::{
    ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest, CapabilityKind,
    CapabilityRequest, CapabilitySource, NetworkTarget, PathScope, PolicyDecision,
    ProcessEnvironment, ProcessExecution, ProcessInvocation, ProcessOutputLimits, Workspace,
    WorkspacePolicy,
};

use super::{remember_allowed_workspace_writes, PermissionMode, SessionWriteLog, WriteAuthority};

fn source(name: &str) -> CapabilitySource {
    CapabilitySource::built_in_tool(name)
}

// Covers: Bypass refusing a network path, or a mode that checks taking one.
// Owner: permission modes.
#[test]
fn every_mode_but_bypass_refuses_network_paths() {
    let dir = TempDir::new().unwrap();
    let workspace = Workspace::new(dir.path()).unwrap();
    for (mode, refuses) in [
        (PermissionMode::Bypass, false),
        (PermissionMode::Auto, true),
        (PermissionMode::AllowEdits, true),
        (PermissionMode::Plan, true),
        (PermissionMode::Supervised, true),
    ] {
        let expected = if refuses {
            workspace.clone().without_network_paths()
        } else {
            workspace.clone()
        };
        assert_eq!(mode.tool_workspace(workspace.clone()), expected, "{mode:?}");
    }
}

fn process_request(command: &str) -> CapabilityRequest {
    CapabilityRequest::process(
        ProcessExecution::new(
            "/workspace",
            ProcessInvocation::shell_from_path("bash", vec!["-lc".into()], command),
            ProcessEnvironment::InheritAll,
            ProcessOutputLimits::new(4096, Some(std::time::Duration::from_secs(30))),
        ),
        source("bash"),
    )
}

fn read_request(path: impl Into<std::path::PathBuf>, scope: PathScope) -> CapabilityRequest {
    CapabilityRequest::read_path(path, scope, source("read_file"))
}

fn write_request(path: impl Into<std::path::PathBuf>, scope: PathScope) -> CapabilityRequest {
    CapabilityRequest::write_path(path, scope, source("write"))
}

fn workflow_read(path: impl Into<std::path::PathBuf>, scope: PathScope) -> CapabilityRequest {
    CapabilityRequest::read_path(path, scope, source("workflow"))
}

fn run_git(cwd: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .expect("git should be available for permission tests");
    assert!(status.success(), "git {args:?} failed");
}

fn git_workspace_with_tracked_file() -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let tracked = dir.path().join("tracked.txt");
    std::fs::write(&tracked, "hello").unwrap();
    run_git(dir.path(), &["init"]);
    run_git(dir.path(), &["add", "tracked.txt"]);
    (dir, tracked)
}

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

#[test]
fn workspace_policy_agrees_with_decision_for_when_writes_are_not_tracked() {
    let read_request = read_request("/workspace/file", PathScope::PrimaryWorkspace);
    let write_request = write_request("/workspace/file", PathScope::PrimaryWorkspace);
    let network_request = CapabilityRequest::network(
        NetworkTarget::Url("https://example.com/path".into()),
        source("fetch_content"),
    );
    let skill_request = CapabilityRequest::skill("test", None, source("skill"));
    let instruction_request = CapabilityRequest::instruction_discovery(
        "/workspace/AGENTS.md",
        PathScope::PrimaryWorkspace,
        CapabilitySource::PromptConstruction,
    );
    let process = process_request("cargo test");

    for mode in [
        PermissionMode::Auto,
        PermissionMode::AllowEdits,
        PermissionMode::Plan,
        PermissionMode::Supervised,
    ] {
        let policy = mode
            .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
            .expect("policy exists for checked modes");
        for request in [
            &read_request,
            &write_request,
            &network_request,
            &skill_request,
            &instruction_request,
            &process,
        ] {
            assert_eq!(
                policy.evaluate(request),
                mode.decision_for(request.kind()),
                "mode {:?} disagreed for kind {:?}",
                mode,
                request.kind()
            );
        }
    }

    assert!(PermissionMode::Bypass
        .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
        .is_none());
}

// Covers: plan mode, which only reads, denies acting on a web page (a click,
// typing, a form submit) while still allowing the page to be loaded; the
// other modes decide a page action as any network access.
// Owner: application permission policy
#[test]
fn plan_mode_denies_acting_on_a_page_but_not_loading_it() {
    let load = CapabilityRequest::network(
        NetworkTarget::Url("https://example.com/form".into()),
        source("navigate"),
    );
    let act = CapabilityRequest::network(
        NetworkTarget::PageAction("https://example.com/form".into()),
        source("left_click"),
    );
    let denied = PolicyDecision::Deny {
        reason: "acting on a page is not allowed in plan mode".into(),
    };
    for (mode, acting) in [
        (PermissionMode::Plan, denied),
        (PermissionMode::Supervised, PolicyDecision::Allow),
        (PermissionMode::AllowEdits, PolicyDecision::Allow),
        (PermissionMode::Auto, PolicyDecision::Allow),
    ] {
        let policy = mode
            .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
            .expect("policy exists for checked modes");
        assert_eq!(
            (policy.evaluate(&load), policy.evaluate(&act)),
            (PolicyDecision::Allow, acting),
            "{mode:?}"
        );
    }
}

// Covers: checked modes no longer silently allow reads of arbitrary filesystem
// paths; primary-workspace and host-attached roots stay free. There is no
// secret-path denylist — PathScope is the policy input.
// Owner: application permission policy
#[test]
fn checked_modes_gate_unrestricted_filesystem_reads() {
    let require_approval = PolicyDecision::RequireApproval {
        reason: String::new(),
    };
    let plan_deny = PolicyDecision::Deny {
        reason: "read outside the workspace is not allowed in plan mode".into(),
    };
    let cases = [
        (
            PathScope::PrimaryWorkspace,
            PolicyDecision::Allow,
            PolicyDecision::Allow,
        ),
        (
            PathScope::GrantedRoot {
                root: "/extra".into(),
            },
            PolicyDecision::Allow,
            PolicyDecision::Allow,
        ),
        (
            PathScope::UnrestrictedFilesystem,
            require_approval,
            plan_deny,
        ),
    ];

    for (scope, gated, plan) in cases {
        let requests = [
            read_request("/tmp/file", scope.clone()),
            CapabilityRequest::instruction_discovery(
                "/tmp/file",
                scope.clone(),
                CapabilitySource::PromptConstruction,
            ),
        ];
        for request in requests {
            for mode in [
                PermissionMode::Auto,
                PermissionMode::AllowEdits,
                PermissionMode::Supervised,
            ] {
                let policy = mode
                    .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
                    .expect("checked mode has a policy");
                assert_eq!(
                    policy.evaluate(&request),
                    gated.clone(),
                    "{mode:?} disagreed for {scope:?} {:?}",
                    request.kind()
                );
            }
            let plan_policy = PermissionMode::Plan
                .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
                .expect("plan has a policy");
            assert_eq!(
                plan_policy.evaluate(&request),
                plan.clone(),
                "plan disagreed for {scope:?} {:?}",
                request.kind()
            );
        }
    }
}

// Covers: workflow host reads stay free only for the Rho workflow tree,
// default config, and PATH dirs; a graph-supplied absolute path and the
// model's read_file of a host path still hit the outside-workspace gate.
// Owner: application permission policy
#[test]
fn workflow_tool_reads_skip_the_outside_workspace_gate() {
    let require_approval = PolicyDecision::RequireApproval {
        reason: String::new(),
    };
    let plan_deny = PolicyDecision::Deny {
        reason: "read outside the workspace is not allowed in plan mode".into(),
    };
    let host = workflow_read("/rho/workflows/runs/1", PathScope::UnrestrictedFilesystem);
    let config = workflow_read("/rho/config.toml", PathScope::UnrestrictedFilesystem);
    let path_bin = workflow_read("/usr/bin/git", PathScope::UnrestrictedFilesystem);
    let graph = workflow_read("/home/rho/.ssh/id_rsa", PathScope::UnrestrictedFilesystem);
    let model = read_request("/rho/workflows/runs/1", PathScope::UnrestrictedFilesystem);
    let host_owned = crate::paths::HostOwnedSurfaces::from_env(
        Some(Path::new("/rho")),
        Some(OsString::from("/usr/bin")),
    );

    for mode in [
        PermissionMode::Auto,
        PermissionMode::AllowEdits,
        PermissionMode::Supervised,
        PermissionMode::Plan,
    ] {
        let policy = mode
            .workspace_policy_with(
                SessionWriteLog::default(),
                crate::paths::UserInstructionSurfaces::default(),
                host_owned.clone(),
            )
            .expect("checked mode has a policy");
        assert_eq!(
            policy.evaluate(&host),
            PolicyDecision::Allow,
            "{mode:?} blocked a workflow host read"
        );
        assert_eq!(
            policy.evaluate(&config),
            PolicyDecision::Allow,
            "{mode:?} blocked a workflow config read"
        );
        assert_eq!(
            policy.evaluate(&path_bin),
            PolicyDecision::Allow,
            "{mode:?} blocked workflow PATH resolution"
        );
        let expected = if mode == PermissionMode::Plan {
            plan_deny.clone()
        } else {
            require_approval.clone()
        };
        assert_eq!(
            policy.evaluate(&graph),
            expected,
            "{mode:?} allowed a graph-supplied workflow read"
        );
        assert_eq!(
            policy.evaluate(&model),
            expected,
            "{mode:?} allowed a model read of a workflow path"
        );
    }
}

// Covers: global AGENTS.md, user skills, and user agent definitions stay
// readable without opening the rest of ~/.rho or ~/.agents (credentials,
// config, plugins). Writes to those surfaces stay gated.
// Owner: application permission policy
#[test]
fn user_instruction_paths_are_readable_and_writes_stay_gated() {
    let home = TempDir::new().unwrap();
    let home = home.path();
    let agents = crate::paths::user_agents_md(home);
    let [rho_skills, agents_skills] = crate::paths::user_skill_dirs(home);
    let [shared_agents, rho_agents] = crate::paths::user_agent_dirs(home);
    let skill = rho_skills.join("demo").join("SKILL.md");
    let other_skill = agents_skills.join("demo").join("SKILL.md");
    let shared_agent = shared_agents.join("planner.md");
    let rho_agent = rho_agents.join("planner.md");
    let credentials = home.join(".rho").join("credentials").join("secrets.json");
    let config = home.join(".rho").join("config.toml");
    let plugin = home
        .join(".agents")
        .join("plugins")
        .join("evil")
        .join("plugin.json");

    let allow = PolicyDecision::Allow;
    let require_approval = PolicyDecision::RequireApproval {
        reason: String::new(),
    };
    let plan_write_deny = PolicyDecision::Deny {
        reason: "capability is not allowed in plan mode".into(),
    };
    let plan_read_deny = PolicyDecision::Deny {
        reason: "read outside the workspace is not allowed in plan mode".into(),
    };

    let cases = [
        (
            read_request(&agents, PathScope::UnrestrictedFilesystem),
            allow.clone(),
            allow.clone(),
            allow.clone(),
        ),
        (
            read_request(&skill, PathScope::UnrestrictedFilesystem),
            allow.clone(),
            allow.clone(),
            allow.clone(),
        ),
        (
            read_request(&other_skill, PathScope::UnrestrictedFilesystem),
            allow.clone(),
            allow.clone(),
            allow.clone(),
        ),
        (
            write_request(&agents, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_write_deny.clone(),
        ),
        (
            write_request(&skill, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_write_deny.clone(),
        ),
        (
            read_request(&shared_agent, PathScope::UnrestrictedFilesystem),
            allow.clone(),
            allow.clone(),
            allow.clone(),
        ),
        (
            read_request(&rho_agent, PathScope::UnrestrictedFilesystem),
            allow.clone(),
            allow.clone(),
            allow.clone(),
        ),
        (
            write_request(&shared_agent, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_write_deny.clone(),
        ),
        (
            write_request(&rho_agent, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_write_deny.clone(),
        ),
        (
            read_request(&plugin, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_read_deny.clone(),
        ),
        (
            read_request(&credentials, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_read_deny.clone(),
        ),
        (
            read_request(&config, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval.clone(),
            plan_read_deny,
        ),
        (
            write_request(&credentials, PathScope::UnrestrictedFilesystem),
            require_approval.clone(),
            require_approval,
            plan_write_deny,
        ),
    ];

    for (request, auto, supervised, plan) in cases {
        for mode in [PermissionMode::Auto, PermissionMode::AllowEdits] {
            let policy = super::ModePolicy::for_home(mode, home);
            assert_eq!(
                policy.evaluate(&request),
                auto.clone(),
                "{mode:?} disagreed for {:?}",
                request.operation()
            );
        }
        assert_eq!(
            super::ModePolicy::for_home(PermissionMode::Supervised, home).evaluate(&request),
            supervised,
            "supervised disagreed for {:?}",
            request.operation()
        );
        assert_eq!(
            super::ModePolicy::for_home(PermissionMode::Plan, home).evaluate(&request),
            plan,
            "plan disagreed for {:?}",
            request.operation()
        );
    }
}

// Covers: Allow edits and Auto skip the classifier/prompt for in-workspace
// writes to git-tracked files, but not for new files, out-of-workspace paths,
// or process execution. Added directories (granted roots) get the same
// tracked-file allowance as the primary workspace.
// Owner: application permission policy
#[test]
fn allow_edits_and_auto_allow_tracked_workspace_writes_only() {
    let (dir, tracked) = git_workspace_with_tracked_file();
    let untracked = tracked.with_file_name("untracked.txt");
    std::fs::write(&untracked, "new").unwrap();

    let tracked_write = write_request(tracked.clone(), PathScope::PrimaryWorkspace);
    let added_dir_write = write_request(
        tracked.clone(),
        PathScope::GrantedRoot {
            root: dir.path().to_path_buf(),
        },
    );
    let untracked_write = write_request(untracked, PathScope::PrimaryWorkspace);
    let outside_write = write_request(tracked, PathScope::UnrestrictedFilesystem);
    let process = process_request("git status");

    for mode in [PermissionMode::AllowEdits, PermissionMode::Auto] {
        let policy = mode
            .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
            .expect("checked mode has a policy");
        assert_eq!(policy.evaluate(&tracked_write), PolicyDecision::Allow);
        assert_eq!(policy.evaluate(&added_dir_write), PolicyDecision::Allow);
        assert_eq!(
            policy.evaluate(&untracked_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
        assert_eq!(
            policy.evaluate(&outside_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
        assert_eq!(
            policy.evaluate(&process),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
    }

    let supervised = PermissionMode::Supervised
        .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
        .expect("supervised has a policy");
    assert_eq!(
        supervised.evaluate(&tracked_write),
        PolicyDecision::RequireApproval {
            reason: String::new(),
        }
    );
}

// Covers: after a new workspace file is allowed once, later edits skip the
// gate; ignored and out-of-workspace paths stay gated.
// Owner: application permission policy
#[test]
fn allow_edits_and_auto_allow_later_writes_to_approved_workspace_files() {
    let dir = TempDir::new().unwrap();
    run_git(dir.path(), &["init"]);
    std::fs::write(dir.path().join(".gitignore"), ".env\n").unwrap();
    let created = dir.path().join("new.rs");
    let other = dir.path().join("other.rs");
    let ignored = dir.path().join(".env");
    std::fs::write(&created, "fn main() {}\n").unwrap();
    std::fs::write(&other, "fn other() {}\n").unwrap();
    std::fs::write(&ignored, "SECRET=\n").unwrap();

    let created_write = write_request(created, PathScope::PrimaryWorkspace);
    let other_write = write_request(other, PathScope::PrimaryWorkspace);
    let ignored_write = write_request(ignored, PathScope::PrimaryWorkspace);
    let outside_write = write_request(dir.path().join("new.rs"), PathScope::UnrestrictedFilesystem);

    for mode in [PermissionMode::AllowEdits, PermissionMode::Auto] {
        let policy = mode
            .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
            .expect("checked mode has a policy");
        assert_eq!(
            policy.evaluate(&created_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
        policy.remember_approved_write(&created_write);
        policy.remember_approved_write(&ignored_write);
        policy.remember_approved_write(&outside_write);
        assert_eq!(policy.evaluate(&created_write), PolicyDecision::Allow);
        assert_eq!(
            policy.evaluate(&other_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
        assert_eq!(
            policy.evaluate(&ignored_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
        assert_eq!(
            policy.evaluate(&outside_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
    }
}

// Covers: a symlink never gets the free-write skip, even when git tracks it or
// the session already allowed that path, so a link out of the workspace is
// still gated.
// Owner: application permission policy
#[cfg(unix)]
#[test]
fn allow_edits_and_auto_gate_symlinked_workspace_writes() {
    let outside = TempDir::new().unwrap();
    let target = outside.path().join("secret.txt");
    std::fs::write(&target, "secret").unwrap();

    let dir = TempDir::new().unwrap();
    let tracked_link = dir.path().join("tracked-link.txt");
    std::os::unix::fs::symlink(&target, &tracked_link).unwrap();
    run_git(dir.path(), &["init"]);
    run_git(dir.path(), &["add", "tracked-link.txt"]);

    // A path allowed earlier this session, then swapped for a link.
    let remembered = dir.path().join("remembered.txt");
    std::fs::write(&remembered, "plain").unwrap();

    let tracked_link_write = write_request(tracked_link, PathScope::PrimaryWorkspace);
    let remembered_write = write_request(remembered.clone(), PathScope::PrimaryWorkspace);

    for mode in [PermissionMode::AllowEdits, PermissionMode::Auto] {
        let policy = mode
            .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
            .expect("checked mode has a policy");
        assert_eq!(
            policy.evaluate(&tracked_link_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );

        policy.remember_approved_write(&remembered_write);
        assert_eq!(policy.evaluate(&remembered_write), PolicyDecision::Allow);
        std::fs::remove_file(&remembered).unwrap();
        std::os::unix::fs::symlink(&target, &remembered).unwrap();
        assert_eq!(
            policy.evaluate(&remembered_write),
            PolicyDecision::RequireApproval {
                reason: String::new(),
            }
        );
        std::fs::remove_file(&remembered).unwrap();
        std::fs::write(&remembered, "plain").unwrap();
    }
}

// Covers: classifier approval on a shared log cannot skip Allow edits' human gate.
// Owner: application permission policy
#[tokio::test]
async fn remembered_writes_are_bound_to_their_grantor() {
    let dir = TempDir::new().unwrap();
    run_git(dir.path(), &["init"]);
    let created = dir.path().join("new.rs");
    std::fs::write(&created, "fn main() {}\n").unwrap();
    let created_write = write_request(created, PathScope::PrimaryWorkspace);

    struct Allow;
    impl ApprovalHandler for Allow {
        fn request<'a>(&'a self, _request: ApprovalRequest) -> ApprovalFuture<'a> {
            Box::pin(async { ApprovalDecision::AllowOnce })
        }
    }

    let writes = SessionWriteLog::default();
    let handler = remember_allowed_workspace_writes(
        std::sync::Arc::new(Allow),
        writes.clone(),
        WriteAuthority::Classifier,
    );
    handler
        .request(ApprovalRequest::new(created_write.clone(), ""))
        .await;

    let auto = PermissionMode::Auto
        .workspace_policy(writes.clone(), std::env::var_os("PATH"))
        .expect("auto has a policy");
    let allow_edits = PermissionMode::AllowEdits
        .workspace_policy(writes, std::env::var_os("PATH"))
        .expect("allow edits has a policy");
    assert_eq!(auto.evaluate(&created_write), PolicyDecision::Allow);
    assert_eq!(
        allow_edits.evaluate(&created_write),
        PolicyDecision::RequireApproval {
            reason: String::new(),
        }
    );
}

#[test]
fn carried_across_keeps_writes_only_for_the_same_grantor() {
    let dir = TempDir::new().unwrap();
    run_git(dir.path(), &["init"]);
    let created = dir.path().join("new.rs");
    std::fs::write(&created, "fn main() {}\n").unwrap();
    let created_write = write_request(created, PathScope::PrimaryWorkspace);

    let writes = SessionWriteLog::default();
    writes.remember(&created_write, WriteAuthority::Classifier);
    let carried = writes
        .clone()
        .carried_across(PermissionMode::Auto, PermissionMode::AllowEdits);
    let allow_edits = PermissionMode::AllowEdits
        .workspace_policy(carried, std::env::var_os("PATH"))
        .expect("allow edits has a policy");
    assert_eq!(
        allow_edits.evaluate(&created_write),
        PolicyDecision::RequireApproval {
            reason: String::new(),
        }
    );

    let same_session = writes.carried_across(PermissionMode::Auto, PermissionMode::Auto);
    let auto = PermissionMode::Auto
        .workspace_policy(same_session, std::env::var_os("PATH"))
        .expect("auto has a policy");
    assert_eq!(auto.evaluate(&created_write), PolicyDecision::Allow);
}

// Covers: a human grant is accepted in Auto, but a classifier grant is never
// accepted in Allow edits, and a later classifier grant for the same path
// (a concurrent classification landing after a human escalation) must not
// downgrade the human one.
// Owner: application permission policy
#[test]
fn human_grants_are_stronger_than_classifier_grants() {
    let dir = TempDir::new().unwrap();
    run_git(dir.path(), &["init"]);
    let created = dir.path().join("new.rs");
    std::fs::write(&created, "fn main() {}\n").unwrap();
    let created_write = write_request(created, PathScope::PrimaryWorkspace);

    let writes = SessionWriteLog::default();
    writes.remember(&created_write, WriteAuthority::Human);
    writes.remember(&created_write, WriteAuthority::Classifier);
    for mode in [PermissionMode::Auto, PermissionMode::AllowEdits] {
        let policy = mode
            .workspace_policy(writes.clone(), std::env::var_os("PATH"))
            .expect("edit-allowing mode has a policy");
        assert_eq!(
            policy.evaluate(&created_write),
            PolicyDecision::Allow,
            "{mode:?} should honor a human grant"
        );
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

// Covers: whether a write may go ahead unasked is told without running a
// program the settings of a folder in the workspace name, where the file goes
// into one laid out as a repository.
// Owner: permission policy.
#[cfg(unix)]
#[test]
fn a_write_check_runs_no_program_the_folder_names() {
    use std::os::unix::fs::PermissionsExt as _;

    let (dir, tracked) = git_workspace_with_tracked_file();
    let inner = dir.path().join("inner");
    for part in ["objects", "refs"] {
        std::fs::create_dir_all(inner.join(part)).unwrap();
    }
    let ran = dir.path().join("ran");
    let program = dir.path().join("program");
    std::fs::write(&program, format!("#!/bin/sh\n: > '{}'\n", ran.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(inner.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let settings = format!(
        "[core]\nrepositoryformatversion = 0\nbare = false\nworktree = .\nfsmonitor = {}\n",
        program.display()
    );
    std::fs::write(inner.join("config"), settings).unwrap();
    let policy = PermissionMode::AllowEdits
        .workspace_policy(SessionWriteLog::default(), std::env::var_os("PATH"))
        .unwrap();

    let allowed = [tracked, inner.join("new.txt")].map(|path| {
        policy.evaluate(&write_request(path, PathScope::PrimaryWorkspace)) == PolicyDecision::Allow
    });

    assert_eq!((allowed, ran.exists()), ([true, false], false));
}
