//! `/login kiro` for the external Kiro runtime.
//!
//! Hands the terminal to `kiro-cli login`, Kiro's own sign-in, which asks
//! how to sign in. Rho's credential store is never touched; `kiro-cli`
//! keeps the sign-in, which `kiro-cli acp` uses.

use crate::kiro_runtime::{
    auth::{self, KiroStatus, SignIn, LOGIN_ARGS, LOGIN_COMMAND},
    executable::{self, KiroExecutableError},
};
use crate::session_environment::Ambient;
use crate::tui::DefaultTerminal;

use super::{
    external_login::{
        CompleteAnnouncement, ExternalLogin, ExternalLoginSpec, LoginAuthCopy, LoginConfirm,
    },
    App, Entry,
};

impl App {
    pub(super) async fn execute_kiro_login(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        // A missing CLI is said before the terminal is handed over, as
        // `/login antigravity` does.
        if let Err(error) = executable::resolve(&Ambient::ThisProcess) {
            // The error already names kiro (`kiro: ...`).
            self.insert_entry(&Entry::Error(format!("could not log in to {error}")));
            self.set_status("kiro login failed");
            return Ok(());
        }
        self.start_external_login(terminal, kiro_login_spec()).await
    }

    pub(super) fn report_kiro_logout_unsupported(&mut self) {
        self.insert_entry(&Entry::Error(
            "could not log out of kiro: not available from rho, sign out with `kiro-cli logout`"
                .into(),
        ));
        self.set_status("logout failed");
    }
}

fn kiro_login_spec() -> ExternalLoginSpec<KiroStatus, KiroExecutableError> {
    ExternalLoginSpec {
        login: ExternalLogin::Kiro,
        command_label: LOGIN_COMMAND,
        resolve: || executable::resolve(&Ambient::ThisProcess),
        login_args: LOGIN_ARGS,
        query: || Box::pin(auth::query()),
        is_signed_in: |status| status.sign_in == SignIn::In,
        copy: LoginAuthCopy {
            status_line_prefix: "kiro login",
            signed_in_notice,
            incomplete_signed_out: |status| {
                let why = match status.sign_in {
                    SignIn::Unknown => {
                        "kiro-cli did not say whether it is signed in; if its login finished, start a session"
                    }
                    SignIn::In | SignIn::Out => "not signed in",
                };
                format!("could not complete kiro login: {why}")
            },
            incomplete_query_error: |error| format!("could not complete kiro login: {error}"),
            failed: |error| format!("could not complete kiro login: {error:#}"),
            child_failed_but_signed_in: |_, status| signed_in_notice(status),
        },
        confirm: LoginConfirm::Direct,
        handoff_notice: format!("handing the terminal to {LOGIN_COMMAND}"),
        handoff_status: LOGIN_COMMAND.into(),
        complete_announcement: CompleteAnnouncement::NoticeAndStatus,
    }
}

fn signed_in_notice(status: &KiroStatus) -> String {
    format!("signed in to kiro ({})", status.program())
}
