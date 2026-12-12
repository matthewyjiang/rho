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
    let forward = match prompt.browser {
        BrowserOpen::Launched => None,
        BrowserOpen::Skipped | BrowserOpen::Failed => loopback_forward(prompt),
    };
    match forward {
        Some(command) => vec![
            "open on this machine, or run on the browser machine (HOST = this SSH host):".into(),
            command.into(),
        ],
        None => vec![prompt.browser.note().into()],
    }
}

/// Preserve the callback host: `localhost` can name an IPv6-only listener.
fn loopback_forward(prompt: &LoginPrompt) -> Option<String> {
    if prompt.user_code.is_some() {
        return None;
    }
    let url = url::Url::parse(&prompt.url).ok()?;
    let (_, redirect) = url
        .query_pairs()
        .find(|(name, _)| name == "redirect_uri" || name == "callback_url")?;
    let redirect = url::Url::parse(&redirect).ok()?;
    let host = redirect.host()?;
    let loopback = match host {
        url::Host::Ipv4(address) => address.is_loopback(),
        url::Host::Ipv6(address) => address.is_loopback(),
        url::Host::Domain(name) => name == "localhost",
    };
    let port = redirect.port()?;
    loopback.then(|| format!(r#"ssh -N -L "{port}:{host}:{port}" HOST"#))
}

#[cfg(test)]
#[path = "login_prompt_print_tests.rs"]
mod tests;
