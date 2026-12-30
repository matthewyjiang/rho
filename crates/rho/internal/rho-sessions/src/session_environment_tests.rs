use pretty_assertions::assert_eq;
use rho_protocol::ClientEnvironment;
use rho_sdk::ProcessEnvironment;

use super::{SessionEnvironment, TrustMismatch};
use crate::workspace::{
    HooksSaid, ProjectTrust, ProjectTrusts, TRUST_PROJECT_AGENTS_ENV, TRUST_PROJECT_HOOKS_ENV,
    TRUST_PROJECT_OPENAPI_ENV, TRUST_PROJECT_PLUGINS_ENV,
};
use rho_other_agents::ambient::Ambient;

fn explicit(variables: &[(&str, &str)]) -> ProcessEnvironment {
    ProcessEnvironment::Explicit {
        variables: variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    }
}

fn client(variables: &[(&str, &str)]) -> ClientEnvironment {
    variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

// Covers: what a client says of a project's hooks, for each value it may
// send, and whether it knows Rho's setting: the setting (or an open
// session's own trust) decides only for one that knows it and sends
// nothing. A miss runs hooks for an app whose own switch is off.
// Owner: unit (session environment)
#[test]
fn only_a_client_that_knows_the_setting_leaves_hooks_to_it() {
    use ProjectTrust::{Trusted, Untrusted};
    let cases = [
        (None, /*knows*/ true, HooksSaid::Nothing),
        (Some(""), true, HooksSaid::Nothing),
        (Some("1"), true, HooksSaid::Trust(Trusted)),
        (Some("0"), true, HooksSaid::Trust(Untrusted)),
        (Some("yes"), true, HooksSaid::Trust(Untrusted)),
        (None, false, HooksSaid::Trust(Untrusted)),
        (Some("1"), false, HooksSaid::Trust(Trusted)),
    ];
    for (value, knows, expected) in cases {
        let sent = value.map(|value| (TRUST_PROJECT_HOOKS_ENV, value));
        let mut environment = client(sent.as_slice());
        if knows {
            environment = environment.knowing_hooks_setting();
        }
        assert_eq!(
            HooksSaid::of(&environment),
            expected,
            "{value:?}, knows the setting: {knows}"
        );
    }
}

// Covers: a prompt that says nothing of the project's hooks leaves the
// session's children what its client said when it opened, and nothing where
// the setting trusted them. A miss has a child run the hooks its session
// refuses, or go on running them once the setting is off.
// Owner: unit (session environment)
#[test]
fn a_silent_prompt_keeps_what_the_opening_client_said_of_hooks() {
    for opened_with in [None, Some("0"), Some("1")] {
        let sent = opened_with.map(|value| (TRUST_PROJECT_HOOKS_ENV, value));
        let session = SessionEnvironment::new(Ambient::client(sent.as_slice()))
            .with_hooks(HooksSaid::Nothing, ProjectTrust::Trusted);
        session.replace(Ambient::client(&[("PATH", "/prompt")]));
        assert_eq!(
            session.current(),
            Ambient::client(&[&[("PATH", "/prompt")], sent.as_slice()].concat()),
            "opened with {opened_with:?}"
        );
    }
}

// Covers: a session whose hooks trust Rho withheld takes a prompt whose
// client still grants it, without trusting the hooks or telling its children
// that they are trusted, and refuses every other difference; one that never
// had the trust refuses the prompt. A miss locks the person out of a session
// Rho opened by itself, or gives back the trust they took.
// Owner: unit (session environment)
#[test]
fn a_session_goes_on_without_hooks_trust_that_rho_withheld() {
    const HOOKS: (&str, &str) = (TRUST_PROJECT_HOOKS_ENV, "1");
    const AGENTS: (&str, &str) = (TRUST_PROJECT_AGENTS_ENV, "1");
    const UNTRUSTED: HooksSaid = HooksSaid::Trust(ProjectTrust::Untrusted);
    let refused = |variables: &[&'static str]| {
        Some(TrustMismatch {
            session_only: Vec::new(),
            other_only: variables.to_vec(),
        })
    };
    let cases = [
        (HooksSaid::Withheld, &[HOOKS][..], None),
        (HooksSaid::Withheld, &[][..], None),
        (
            HooksSaid::Withheld,
            &[HOOKS, AGENTS][..],
            refused(&[AGENTS.0]),
        ),
        (UNTRUSTED, &[HOOKS][..], refused(&[HOOKS.0])),
    ];
    for (opened, prompting, expected) in cases {
        let session =
            SessionEnvironment::new(Ambient::client(&[])).with_hooks(opened, ProjectTrust::Trusted);
        let said = HooksSaid::of(&client(prompting));
        assert_eq!(
            session.trust_mismatch(&Ambient::client(prompting), said),
            expected,
            "opened {opened:?}, prompted with {prompting:?}"
        );
    }

    let session = SessionEnvironment::new(Ambient::client(&[]))
        .with_hooks(HooksSaid::Withheld, ProjectTrust::Trusted);
    session.replace(Ambient::client(&[HOOKS, ("PATH", "/prompt")]));
    assert_eq!(
        (
            session.current(),
            session.project_trust(),
            session.hooks_said()
        ),
        (
            Ambient::client(&[("PATH", "/prompt")]),
            ProjectTrusts::UNTRUSTED,
            HooksSaid::Withheld,
        )
    );
}

// Covers: a client's environment reaches a session's processes without its
// provider credentials, and with every other variable (#1659).
// Owner: unit (session environment)
#[test]
fn a_clients_process_environment_loses_only_provider_credentials() {
    let cases = [
        (
            "credentials only",
            Ambient::client(&[
                ("OPENAI_API_KEY", "secret"),
                ("RHO_MYHOST_API_KEY", "secret"),
            ]),
            explicit(&[]),
        ),
        (
            "mixed",
            Ambient::client(&[
                ("PATH", "/bin"),
                ("OPENAI_API_KEY", "secret"),
                ("SSH_AUTH_SOCK", "/tmp/agent"),
                ("RHO_MYHOST_API_KEY", "secret"),
            ]),
            explicit(&[("PATH", "/bin"), ("SSH_AUTH_SOCK", "/tmp/agent")]),
        ),
        (
            // Windows children read it as `OPENAI_API_KEY`.
            "a credential named in another case",
            Ambient::client(&[("openai_api_key", "secret")]),
            if cfg!(windows) {
                explicit(&[])
            } else {
                explicit(&[("openai_api_key", "secret")])
            },
        ),
    ];
    for (name, ambient, expected) in cases {
        assert_eq!(
            super::process_environment(&ambient, /*dirs*/ None, Vec::new()),
            expected,
            "{name}"
        );
    }
}

// Covers: a prompt's replacement reaches every clone of a session's
// environment, both what MCP servers and hooks read and what process tools
// start with, so the two never disagree (#1659).
// Owner: unit (session environment)
#[test]
fn a_replacement_reaches_every_clone_and_the_process_handle() {
    let environment = SessionEnvironment::new(Ambient::client(&[("PATH", "/old")]));
    let clone = environment.clone();
    let process = environment.process();

    environment.replace(Ambient::client(&[
        ("PATH", "/new"),
        ("OPENAI_API_KEY", "secret"),
    ]));

    assert_eq!(
        (clone.current(), process.current()),
        (
            Ambient::client(&[("PATH", "/new"), ("OPENAI_API_KEY", "secret")]),
            explicit(&[("PATH", "/new")]),
        )
    );
}

// Covers: a session keeps the project trust of the environment it opened
// with when a prompt brings another, in both directions, and a workflow
// run's snapshot takes that trust with the environment current then, not
// the trust of the client that prompted for the run (#1779).
// Owner: unit (session environment)
#[test]
fn a_session_keeps_its_opening_trust_through_prompts_and_snapshots() {
    let trusting = [(TRUST_PROJECT_AGENTS_ENV, "1"), ("PATH", "/trusting")];
    let untrusting = [("PATH", "/untrusting")];
    let trusted = ProjectTrusts {
        agents: ProjectTrust::Trusted,
        ..ProjectTrusts::UNTRUSTED
    };
    let cases = [
        ("trusting opener", &trusting[..], &untrusting[..], trusted),
        (
            "untrusting opener",
            &untrusting[..],
            &trusting[..],
            ProjectTrusts::UNTRUSTED,
        ),
    ];
    for (name, opening, prompting, expected) in cases {
        let session = SessionEnvironment::new(Ambient::client(opening));
        session.replace(Ambient::client(prompting));
        let run = session.snapshot();

        assert_eq!(
            (
                session.project_trust(),
                run.project_trust(),
                run.current().path(),
            ),
            (
                expected,
                expected,
                Some(prompting[prompting.len() - 1].1.into())
            ),
            "{name}"
        );
    }
}

// Covers: an environment's project trust is compared with the session's by
// what each grants, not by the variables' text, and a difference names the
// variables on each side, so a host can refuse a prompt it would otherwise
// run with trust its client did not grant, or without trust it did (#1779).
// Owner: unit (session environment)
#[test]
fn a_trust_mismatch_names_the_variables_only_one_side_grants() {
    const HOOKS: &str = TRUST_PROJECT_HOOKS_ENV;
    const AGENTS: &str = TRUST_PROJECT_AGENTS_ENV;
    const PLUGINS: &str = TRUST_PROJECT_PLUGINS_ENV;
    const OPENAPI: &str = TRUST_PROJECT_OPENAPI_ENV;
    let mismatch = |session_only: &[&'static str], other_only: &[&'static str]| {
        Some(TrustMismatch {
            session_only: session_only.to_vec(),
            other_only: other_only.to_vec(),
        })
    };
    let cases = [
        ("neither trusts", &[][..], &[("PATH", "/bin")][..], None),
        (
            "the same trust, other variables",
            &[(HOOKS, "1"), ("PATH", "/a")][..],
            &[(HOOKS, "1"), ("PATH", "/b")][..],
            None,
        ),
        (
            "a value that grants nothing is no trust",
            &[][..],
            &[(AGENTS, "true"), (PLUGINS, "0")][..],
            None,
        ),
        (
            "the other trusts less",
            &[(HOOKS, "1"), (AGENTS, "1"), (OPENAPI, "1")][..],
            &[(AGENTS, "1")][..],
            mismatch(&[HOOKS, OPENAPI], &[]),
        ),
        (
            "the other trusts more",
            &[][..],
            &[(PLUGINS, "1")][..],
            mismatch(&[], &[PLUGINS]),
        ),
        (
            "each trusts what the other does not",
            &[(HOOKS, "1"), (PLUGINS, "1")][..],
            &[(PLUGINS, "1"), (AGENTS, "1")][..],
            mismatch(&[HOOKS], &[AGENTS]),
        ),
    ];
    for (name, opening, prompting, expected) in cases {
        let session = SessionEnvironment::new(Ambient::client(opening));

        assert_eq!(
            session.trust_mismatch(
                &Ambient::client(prompting),
                HooksSaid::of(&client(prompting))
            ),
            expected,
            "{name}"
        );
    }
}

// Covers: a secret given to a daemon session reaches the processes it and
// its clones (delegated agents) start, layered over a client variable of
// that name, until the asking session's turn guard drops; a workflow run's
// snapshot never gets it, since the run outlives the turn; a session in
// this process's own environment refuses it.
// Owner: unit (session environment)
#[test]
fn a_secret_reaches_the_sessions_processes_until_the_turn_ends() {
    let environment =
        SessionEnvironment::new(Ambient::client(&[("PATH", "/bin"), ("K", "client")]));
    let clone = environment.clone();
    let give = |environment: &SessionEnvironment| {
        environment.give_secret(
            crate::session_secrets::EnvName::parse("K").unwrap(),
            zeroize::Zeroizing::new("given-value".to_owned()),
            environment.secrets_view().turn(),
        )
    };
    let turn = environment.secrets_end_with_turn();
    give(&environment).unwrap();
    let given = (
        clone.process().current(),
        environment.snapshot().process().current(),
    );
    drop(turn);

    assert_eq!(
        (
            given,
            clone.process().current(),
            give(&SessionEnvironment::new(Ambient::ThisProcess)),
        ),
        (
            (
                explicit(&[("PATH", "/bin"), ("K", "given-value")]),
                explicit(&[("PATH", "/bin"), ("K", "client")]),
            ),
            explicit(&[("PATH", "/bin"), ("K", "client")]),
            Err(super::SecretRefused::ThisProcess),
        )
    );
}

// Covers: a later prompt cannot switch the session or its workflows to another client's key.
// Owner: unit (session environment)
#[test]
fn credentials_stay_with_the_opening_client_after_replacement() {
    let key = "OPENAI_API_KEY";
    let session = SessionEnvironment::new(Ambient::client(&[(key, "opening")]));
    session.replace(Ambient::client(&[(key, "later")]));

    for environment in [&session, &session.snapshot()] {
        assert_eq!(environment.current().read(key).as_deref(), Some("later"));
        for store in [
            environment.credentials(),
            environment.untracked_credentials(),
        ] {
            assert_eq!(store.environment_variable(key).as_deref(), Some("opening"));
        }
    }
}
