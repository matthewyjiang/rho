//! Why linking a machine failed, in words, and what fixes it.

use rho_protocol::{LinkState, VouchRefusal};

use super::{
    inline_choice::InlineChoiceOption,
    machines::{shown, Fix, MachinesChoice},
    machines_linking::Reach,
    InlineChoice,
};
use rho_daemon_link::machines_client::{
    host_key::{OfferedKey, Refused},
    link::NoLinkString,
    macos_firewall_commands::allow_path_rho_command,
    ssh::{SshFailure, INSTALL_COMMAND},
    steps::LinkFailure,
};

/// The first rho with `rho machines link --json`, which linking runs there.
const FIRST_RHO_THAT_LINKS: &str = "3.16";

/// The host key `failure` offers to trust.
pub(super) fn offered(failure: &LinkFailure) -> Option<&OfferedKey> {
    match failure {
        LinkFailure::Ssh(SshFailure::HostKey(Refused::New(key))) => Some(key),
        _ => None,
    }
}

/// Whether the host key isn't the one known, which may be an attack.
pub(super) fn is_changed_key(failure: &LinkFailure) -> bool {
    matches!(
        failure,
        LinkFailure::Ssh(SshFailure::HostKey(Refused::Changed))
    )
}

/// Why a link failed, and what fixes it, in order.
pub(super) struct FailurePage {
    pub(super) title: String,
    /// What the title leaves out, such as ssh's own words, or the command
    /// that fixes it.
    said: String,
    fixes: Vec<(char, &'static str, Fix)>,
}

impl FailurePage {
    fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            said: String::new(),
            fixes: Vec::new(),
        }
    }

    fn saying(mut self, said: &str) -> Self {
        self.said = shown(said);
        self
    }

    /// Shows `command` after `purpose`, which says where to run it, and
    /// offers to copy it, and to try again once it ran.
    fn command(mut self, purpose: &str, command: String) -> Self {
        self.said = format!("{purpose}: {command}\nThen choose Retry.");
        self.fixes.push(('c', "Copy command", Fix::Copy(command)));
        self
    }

    fn use_code(mut self) -> Self {
        self.fixes.push(('l', "Use link code", Fix::ShowCode));
        self
    }

    fn retry(mut self) -> Self {
        self.fixes.push(('r', "Retry", Fix::Retry));
        self
    }

    fn new_code(mut self) -> Self {
        self.fixes.push(('n', "New code", Fix::ShowCode));
        self
    }

    /// Whether it says or offers more than its title.
    pub(super) fn has_more(&self) -> bool {
        !(self.said.is_empty() && self.fixes.is_empty())
    }

    pub(super) fn choice(self, reach: Reach) -> (InlineChoice, MachinesChoice) {
        let options = (self.fixes.iter().enumerate())
            .map(|(index, (key, label, _))| {
                InlineChoiceOption::available(index.to_string(), *key, *label, "")
            })
            .collect();
        let choice = InlineChoice::new(&self.title, &self.said, options)
            // Nothing to pick.
            .unwrap_or_else(|_| InlineChoice::notice(self.title, self.said));
        let fixes = self.fixes.into_iter().map(|(.., fix)| fix).collect();
        (choice, MachinesChoice::Failure { fixes, reach })
    }
}

pub(super) fn expired_code() -> FailurePage {
    FailurePage::new("Link code expired").new_code()
}

/// What a person reads of `failure`, linking the machine called `name`,
/// already safe to show, and what they can do.
pub(super) fn failure_page(name: &str, failure: &LinkFailure) -> FailurePage {
    let title = |title: String| FailurePage::new(title);
    let on_host = format!("Run on {name}");
    match failure {
        LinkFailure::Ssh(failure) => match failure {
            SshFailure::NoSsh(why) => title("Can't run SSH".into()).saying(why).use_code(),
            SshFailure::Unreachable(said) => title(format!(
                "Can't reach {name}. Check that it's awake and online."
            ))
            .saying(said)
            .retry(),
            SshFailure::TimedOut => title(format!(
                "Can't reach {name}. Check that it's awake and online."
            ))
            .retry(),
            SshFailure::HostKey(Refused::New(_)) => title(format!("Unknown host key on {name}")),
            SshFailure::HostKey(Refused::Changed) => title(format!(
                "{name}'s host key changed. The connection may be intercepted."
            )),
            SshFailure::HostKey(Refused::Unverified) => {
                title(format!("Can't verify {name}'s host key"))
                    .use_code()
                    .retry()
            }
            SshFailure::KeyRejected(_) => {
                let command = format!("ssh-copy-id {}", shell_words::quote(name));
                title(format!("{name} rejected your SSH key"))
                    .command("To copy your key there, run on this machine", command)
                    .use_code()
                    .retry()
            }
            SshFailure::Ssh(said) => title(format!("SSH to {name} failed"))
                .saying(said)
                .use_code()
                .retry(),
            SshFailure::RhoMissing => title(format!("Rho isn't installed on {name}"))
                .command(&on_host, INSTALL_COMMAND.into())
                .retry(),
            SshFailure::RhoDidNotStart => title(format!("Rho didn't start on {name}"))
                .use_code()
                .retry(),
            SshFailure::RhoTooOld => too_old(name, /*version*/ None),
            SshFailure::Windows => title("SSH doesn't support Windows".into()).use_code(),
            SshFailure::Rho(said) => title(format!("Rho on {name} refused"))
                .saying(said)
                .use_code()
                .retry(),
            SshFailure::Unreadable => title(format!("Can't read what Rho on {name} answered"))
                .use_code()
                .retry(),
        },
        LinkFailure::TooOld(version) => too_old(name, version.as_deref()),
        LinkFailure::KeyNotSaved(why) => title(format!("Can't save {name}'s host key"))
            .saying(why)
            .use_code()
            .retry(),
        LinkFailure::NoLinkString(NoLinkString::ForDevice { .. }) => {
            title("This code pairs an app. Run `rho machines link` for a link code.".into())
        }
        LinkFailure::NoLinkString(NoLinkString::Newer) => {
            title("Rho update required on this machine".into())
        }
        LinkFailure::NoLinkString(NoLinkString::Malformed(why)) => {
            title("Link code isn't valid".into()).saying(why)
        }
        // The other machine answers the same for both.
        LinkFailure::CodeGone(_) => title("Link code expired or already used".into()).new_code(),
        LinkFailure::Firewall(_) => title(format!("{name}'s firewall blocks Rho"))
            .command(
                &format!("If {name} is a Mac, run there"),
                allow_path_rho_command(),
            )
            .retry(),
        LinkFailure::Other(said) => title(format!("Can't link {name}")).saying(said).retry(),
    }
}

fn too_old(name: &str, version: Option<&str>) -> FailurePage {
    let has = version.map_or_else(
        || format!("{name} has an older one."),
        |version| format!("{name} has {version}."),
    );
    FailurePage::new(format!("Rho {FIRST_RHO_THAT_LINKS} required. {has}"))
        .command(&format!("Run on {name}"), "rho update".into())
        .retry()
}

/// Why the machine `name` isn't linked with the new one, in few words, and
/// whether trying again may help.
pub(super) fn not_linked(name: &str, this: &str, refusal: Option<&VouchRefusal>) -> (String, bool) {
    match refusal {
        Some(VouchRefusal::GrantLowered) => (format!("{name} restricts {this}"), false),
        Some(VouchRefusal::NotAccepted) => (format!("{name} takes no links from {this}"), false),
        Some(VouchRefusal::NeedsUpdate) => ("Rho update required".into(), false),
        Some(VouchRefusal::Unavailable { state }) => match state {
            LinkState::Asleep { .. } => ("Asleep".into(), true),
            LinkState::NeedsUpdate { .. } => ("Rho update required".into(), false),
            LinkState::Unlinked { .. } => (format!("{name} unlinked {this}"), false),
            _ => ("Not online".into(), true),
        },
        Some(VouchRefusal::NoAnswer) => ("No answer".into(), true),
        Some(_) => ("Refused".into(), false),
        None => ("Failed".into(), true),
    }
}
