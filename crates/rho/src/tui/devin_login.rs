//! `/login devin` for the external Devin runtime.
//!
//! Hands the terminal to `devin auth login`, the Devin CLI's own sign-in,
//! with its pasted-token flow wherever no browser can open here, as over
//! SSH. Rho's credential store is never touched; the Devin CLI keeps the
//! token, which `devin acp --cloud` uses.

use crate::devin_runtime::{
    auth::{self, DevinProbeError, DevinStatus},
    executable::{self, LoginFlow},
};
use crate::session_environment::Ambient;
use crate::tui::DefaultTerminal;

use super::{
    external_login::{CompleteAnnouncement, ExternalLoginSpec, LoginAuthCopy, LoginConfirm},
    App, Entry,
};

impl App {
    pub(super) async fn execute_devin_login(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let flow = LoginFlow::for_this_process(/*pasted_token*/ false);
        self.start_external_login(terminal, devin_login_spec(flow))
            .await
    }

    pub(super) fn report_devin_logout_unsupported(&mut self) {
        self.insert_entry(&Entry::Error(
            "could not log out of devin: not available from rho, sign out with `devin auth logout`"
                .into(),
        ));
        self.set_status("logout failed");
    }
}

fn devin_login_spec(flow: LoginFlow) -> ExternalLoginSpec<DevinStatus, DevinProbeError> {
    let (command, handoff_notice) = match flow {
        LoginFlow::Browser => (
            "devin auth login",
            "handing the terminal to devin auth login",
        ),
        LoginFlow::PastedToken => (
            "devin auth login --force-manual-token-flow",
            "handing the terminal to devin auth login --force-manual-token-flow",
        ),
    };
    ExternalLoginSpec {
        command_label: command,
        resolve: || executable::resolve(&Ambient::ThisProcess).map_err(DevinProbeError::from),
        login_args: flow.args(),
        query: || Box::pin(auth::query()),
        is_signed_in: |status| status.signed_in,
        copy: LoginAuthCopy {
            status_line_prefix: "devin login",
            signed_in_notice,
            incomplete_signed_out: |_| "could not complete devin login: not signed in".into(),
            incomplete_query_error: |error| format!("could not complete devin login: {error}"),
            failed: |error| format!("could not complete devin login: {error:#}"),
            child_failed_but_signed_in: |_, status| signed_in_notice(status),
        },
        confirm: LoginConfirm::Direct,
        handoff_notice,
        handoff_status: command.into(),
        complete_announcement: CompleteAnnouncement::NoticeAndStatus,
        after_success: None,
    }
}

fn signed_in_notice(status: &DevinStatus) -> String {
    format!("signed in to devin (devin {})", status.version)
}
