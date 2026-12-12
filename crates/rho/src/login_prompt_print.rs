//! CLI login prompts and browser guidance shared with the TUI.

use std::borrow::Cow;

use rho_providers::auth::{browser::BrowserOpen, login_prompt::LoginPrompt};

/// Print the authorize URL, optional device code, browser note, and instruction.
pub(crate) fn eprint_login_prompt(provider_label: &str, prompt: &LoginPrompt) {
    for line in login_prompt_lines(provider_label, prompt) {
        eprintln!("{line}");
    }
}

fn login_prompt_lines<'a>(provider_label: &str, prompt: &'a LoginPrompt) -> Vec<Cow<'a, str>> {
    let mut lines = vec![
        format!("{provider_label} login").into(),
        prompt.url.as_str().into(),
    ];
    if let Some(code) = &prompt.user_code {
        lines.push(format!("code: {code}").into());
    }
    if let Some(complete) = &prompt.url_with_code {
        if complete != prompt.url.as_str() {
            lines.push(complete.as_str().into());
        }
    }
    lines.extend(browser_note(prompt));
    lines.push(prompt.instruction.as_str().into());
    lines
}

/// A loopback callback needs a browser on this machine or a forwarded port.
/// Keep the command on its own line so a narrow composer can show it.
pub(crate) fn browser_note(prompt: &LoginPrompt) -> Vec<Cow<'static, str>> {
    match (prompt.browser, loopback_callback_port(&prompt.url)) {
        (BrowserOpen::Skipped | BrowserOpen::Failed, Some(port)) => vec![
            format!("open it in a browser on this machine, or forward port {port} first:").into(),
            format!("ssh -L {port}:127.0.0.1:{port}").into(),
        ],
        (browser, _) => vec![browser.note().into()],
    }
}

/// The port of the loopback listener that `authorization_url` sends the
/// browser back to, if it names one: as OAuth's `redirect_uri`, or
/// OpenRouter's `callback_url`.
fn loopback_callback_port(authorization_url: &str) -> Option<u16> {
    let url = url::Url::parse(authorization_url).ok()?;
    let (_, redirect) = url
        .query_pairs()
        .find(|(name, _)| name == "redirect_uri" || name == "callback_url")?;
    let redirect = url::Url::parse(&redirect).ok()?;
    let loopback = match redirect.host()? {
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
        url::Host::Domain(name) => name == "localhost",
    };
    loopback.then(|| redirect.port()).flatten()
}

#[cfg(test)]
#[path = "login_prompt_print_tests.rs"]
mod tests;
