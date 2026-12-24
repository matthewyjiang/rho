use pretty_assertions::assert_eq;

use super::{login_auth_outcome, LoginAuthCopy, LoginAuthOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Auth {
    signed_in: bool,
}

#[derive(Clone, Copy, Debug)]
struct QueryErr(&'static str);

fn is_signed_in(status: &Auth) -> bool {
    status.signed_in
}

fn copy() -> LoginAuthCopy<Auth, QueryErr> {
    LoginAuthCopy {
        status_line_prefix: "test login",
        signed_in_notice: |_| "signed in".into(),
        incomplete_signed_out: |_| "still signed out".into(),
        incomplete_query_error: |error| format!("unread {}", error.0),
        failed: |error| format!("failed {error}"),
        child_failed_but_signed_in: |error, _| format!("signed in despite {error}"),
    }
}

// Covers: child result × auth probe maps onto complete / incomplete / failed
// Owner: tui external login
#[test]
fn login_auth_outcome_covers_child_and_probe_cells() {
    let signed_in = Auth { signed_in: true };
    let signed_out = Auth { signed_in: false };
    let child_err = "login exited with 1";
    let cases = [
        (
            Ok(()),
            Ok(signed_in),
            LoginAuthOutcome::Complete {
                notice: "signed in".into(),
            },
        ),
        (
            Ok(()),
            Ok(signed_out),
            LoginAuthOutcome::Incomplete {
                message: "still signed out".into(),
            },
        ),
        (
            Ok(()),
            Err(QueryErr("probe")),
            LoginAuthOutcome::Incomplete {
                message: "unread probe".into(),
            },
        ),
        (
            Err(child_err),
            Ok(signed_in),
            LoginAuthOutcome::Complete {
                notice: format!("signed in despite {child_err}"),
            },
        ),
        (
            Err(child_err),
            Ok(signed_out),
            LoginAuthOutcome::Failed {
                message: format!("failed {child_err}"),
            },
        ),
        (
            Err(child_err),
            Err(QueryErr("probe")),
            LoginAuthOutcome::Failed {
                message: format!("failed {child_err}"),
            },
        ),
    ];

    for (child, status, expected) in cases {
        let child = child.map_err(anyhow::Error::msg);
        let outcome = login_auth_outcome(child, status, is_signed_in, &copy());
        assert_eq!(outcome, expected);
    }
}
