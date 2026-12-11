//! Composer presentation for a pending interactive login.
//!
//! First-run setup paints the composer, not the transcript, so the authorize
//! URL and code live here.

use std::borrow::Cow;

use ratatui::text::Line;
use rho_providers::auth::{browser::BrowserOpen, login_prompt::LoginPrompt};

use super::{
    copy_interaction::CopyHit,
    markdown::copyable_header_line,
    render::{styled_line, truncate_one_line, LineFill},
    theme::Theme,
    PendingLoginComposer, PendingLoginFinish, PendingLoginStage,
};

/// Key hint for a pending login; only user-confirmed logins take Enter.
pub(super) fn login_key_hint(finish: &PendingLoginFinish) -> &'static str {
    match finish {
        PendingLoginFinish::ProviderCallback => "c copy  Esc cancel",
        PendingLoginFinish::UserConfirms { .. } => "Enter done  c copy  Esc cancel",
    }
}

pub(super) struct LoginComposerView {
    pub lines: Vec<Line<'static>>,
    pub copy_hit: Option<CopyHit>,
}

pub(super) fn login_composer_view(
    pending: &PendingLoginComposer,
    width: usize,
    hovered: bool,
) -> LoginComposerView {
    match &pending.stage {
        PendingLoginStage::Preparing => preparing_composer_view(&pending.label, width),
        PendingLoginStage::Prompted { prompt, finish } => prompt_composer_view(
            &pending.label,
            prompt,
            &browser_note(prompt),
            login_key_hint(finish),
            width,
            hovered,
        ),
    }
}

/// What the composer says of the browser, a line each. One that this
/// process did not open, and that must come back to a loopback listener
/// here, needs this machine, or the listener's port forwarded to it; the
/// command to forward it gets its own line, so a narrow terminal keeps it.
fn browser_note(prompt: &LoginPrompt) -> Vec<Cow<'static, str>> {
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

/// A login whose prompt the daemon still prepares, which Esc cancels.
fn preparing_composer_view(label: &str, width: usize) -> LoginComposerView {
    let lines = [format!("starting {label} login"), "Esc cancel".to_owned()]
        .into_iter()
        .map(|text| {
            styled_line(
                truncate_one_line(&text, width),
                width,
                Theme::dim(),
                LineFill::Natural,
            )
        })
        .collect();
    LoginComposerView {
        lines,
        copy_hit: None,
    }
}

fn prompt_composer_view(
    label: &str,
    prompt: &LoginPrompt,
    browser_note: &[Cow<'_, str>],
    key_hint: &str,
    width: usize,
    hovered: bool,
) -> LoginComposerView {
    let mut lines = vec![styled_line(
        truncate_one_line(&format!("waiting for {label} login"), width),
        width,
        Theme::dim(),
        LineFill::Natural,
    )];
    lines.push(styled_line(
        truncate_one_line(&prompt.instruction, width),
        width,
        Theme::dim(),
        LineFill::Natural,
    ));
    let copy_row = lines.len();
    let (url_line, copy_columns) =
        copyable_header_line(&prompt.url, width, Theme::accent(), Some(hovered));
    lines.push(url_line);
    if let Some(code) = &prompt.user_code {
        lines.push(styled_line(
            truncate_one_line(&format!("code {code}"), width),
            width,
            Theme::text_strong(),
            LineFill::Natural,
        ));
    }
    for note in browser_note {
        lines.push(styled_line(
            truncate_one_line(note, width),
            width,
            Theme::dim(),
            LineFill::Natural,
        ));
    }
    lines.push(styled_line(
        truncate_one_line(key_hint, width),
        width,
        Theme::dim(),
        LineFill::Natural,
    ));
    let copy_hit = copy_columns.map(|columns| CopyHit {
        row: copy_row,
        columns,
        text: prompt.copyable_url().to_string(),
    });
    LoginComposerView { lines, copy_hit }
}

pub(super) fn notice_lines(provider_label: &str, prompt: &LoginPrompt) -> Vec<String> {
    vec![
        prompt.url.clone(),
        format!("{provider_label} login pending"),
    ]
}

#[cfg(test)]
#[path = "login_presentation_tests.rs"]
mod tests;
