//! Codemode cards show highlighted source as the model generates it, then what it ran,
//! not what it printed. The card keeps one shape from start to finish; nested
//! calls are usually too fast to watch, and rows that vanish on completion make
//! the transcript jump, so the TUI ignores the bridge's progress rows (ACP and
//! the automation protocol still forward them).

use rho_protocol::display::{
    CodeWindow, ToolBody, ToolCard, ToolCardStatus, ToolFact, ToolFamily, ToolHeader,
};
use serde_json::Value;

use super::format::string_arg;
use crate::presentation::tool_output::strip_escapes;
use crate::tools::code_mode::script_calls;

/// Starlark is Python-shaped, and the bundled syntax set has no Starlark grammar.
const SCRIPT_LANGUAGE: &str = "python";

/// Every codemode card: the script as source, with an optional header detail.
/// Streaming, started, running, and interrupted cards pass no detail.
pub(super) fn preview_card(
    arguments: &Value,
    status: ToolCardStatus,
    primary: Option<String>,
) -> ToolCard {
    let lines = string_arg(arguments, "script")
        .map(|script| script.trim_end().lines().map(str::to_string).collect())
        .unwrap_or_default();
    script_card(lines, CodeWindow::Head, status, primary)
}

/// The source decoder already assembled these rows; retain the full history.
/// Collapsed, the card follows the newest generated rows.
pub(super) fn streaming_card(lines: Vec<String>) -> ToolCard {
    script_card(lines, CodeWindow::Tail, ToolCardStatus::Running, None)
}

fn script_card(
    lines: Vec<String>,
    window: CodeWindow,
    status: ToolCardStatus,
    primary: Option<String>,
) -> ToolCard {
    ToolCard::new(
        status,
        ToolFamily::Default,
        ToolHeader::call(crate::tools::code_mode::CODEMODE_TOOL_NAME, primary),
    )
    .with_body(ToolBody::Code {
        language: SCRIPT_LANGUAGE.into(),
        window,
        lines,
    })
}

/// Finished card: the call count, the failure reason when the script failed,
/// and the script. Live structured output supplies the nested-call count and
/// full diagnostic; replayed history has the count, unless an older rho saved
/// it, and finds the diagnostic in the text.
pub(super) fn finished_card(
    arguments: &Value,
    content: &str,
    ok: bool,
    data: Option<&Value>,
) -> ToolCard {
    let calls = data.and_then(script_calls);
    let primary = match calls {
        None | Some(0) => None,
        Some(1) => Some("1 call".into()),
        Some(count) => Some(format!("{count} calls")),
    };
    let mut card = preview_card(arguments, ToolCardStatus::from_finished(ok), primary);
    if !ok {
        let reason = data
            .and_then(|data| data.get("error"))
            .and_then(Value::as_str)
            .filter(|error| !error.trim().is_empty())
            .map(|error| format!("script failed: {}", strip_escapes(error)))
            .or_else(|| failure_reason(content));
        if let Some(reason) = reason {
            card.push_fact(ToolFact::Error { text: reason });
        }
    }
    card
}

/// Historical output can contain printed lookalike markers. The last marker
/// owns the complete diagnostic suffix; without it, prints are not an error.
fn failure_reason(content: &str) -> Option<String> {
    let marker = "script failed: ";
    let start = content.rfind(marker)?;
    if content[start + marker.len()..].trim().is_empty() {
        return None;
    }
    Some(content[start..].trim_end().to_string())
}

#[cfg(test)]
#[path = "interactive_presenter_codemode_tests.rs"]
mod tests;
