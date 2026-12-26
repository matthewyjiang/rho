//! The A2UI Express notation as a `ui` call with `notation: true` returns
//! it: whole, or in parts where the agent's runtime keeps less of a result.

use super::host::express_prompt;
use crate::tools::request_secret::SessionSecretAsks;

pub(super) fn secret_guidance(asks: SessionSecretAsks) -> String {
    let instead = match asks {
        SessionSecretAsks::Available => "Use `request_secret` instead.",
        SessionSecretAsks::Unavailable => "Ask the user to set it up outside the conversation.",
    };
    format!(
        "Obscured fields are not allowed. Never ask for a password, token or key in any \
         surface field, even an ordinary one. Submitted values go to the model and are saved \
         in the session file. {instead}"
    )
}

pub(crate) fn notation(asks: SessionSecretAsks) -> String {
    format!("{}\n\n{}", secret_guidance(asks), express_prompt())
}

/// How an agent of another runtime reads the notation, for the tool's
/// description and the agent's instructions (`prompt/agent_session.rs`),
/// which call the tool `tool`.
pub(crate) fn notation_note(tool: &str) -> String {
    format!(
        "Call `{tool}` with `notation: true` once before your first surface: it returns the \
         notation and shows nothing. Call it so again if the notation is no longer in the \
         conversation, such as after a compaction."
    )
}

/// Whether the notation takes more than one result of at most `limit`
/// bytes; `None` is no limit.
pub(super) fn is_split(limit: Option<usize>, asks: SessionSecretAsks) -> bool {
    limit.is_some_and(|limit| notation(asks).len() > limit)
}

/// Part `part`, from 1, of the notation in results of at most `limit`
/// bytes. Each but the last ends by saying how to get the next.
pub(crate) fn notation_part(
    text: &str,
    limit: Option<usize>,
    part: usize,
) -> Result<String, String> {
    let parts = split(text, limit);
    let count = parts.len();
    let text = part
        .checked_sub(1)
        .and_then(|index| parts.get(index))
        .ok_or_else(|| format!("the notation has no part {part}; its parts are 1 to {count}"))?;
    if part == count {
        return Ok((*text).to_owned());
    }
    Ok(format!("{text}{}", next_part(part, count)))
}

/// The closing line of part `part` of `count`.
fn next_part(part: usize, count: usize) -> String {
    format!(
        "\n[Part {part} of {count}. Before you write a surface, call this tool with \
         `notation: true` and `part: {}` for the next part.]",
        part + 1
    )
}

/// `text` in pieces that fit `limit` bytes with their closing line, cut
/// before a heading where one falls in a piece's second half, and otherwise
/// between lines.
fn split(text: &str, limit: Option<usize>) -> Vec<&str> {
    let Some(limit) = limit.filter(|limit| text.len() > *limit) else {
        return vec![text];
    };
    let room = limit.saturating_sub(next_part(99, 99).len());
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > room {
        let head = &rest[..rest.floor_char_boundary(room)];
        let cut = head
            .rfind("\n#")
            .filter(|heading| *heading > room / 2)
            .or_else(|| head.rfind('\n'))
            .map_or(head.len(), |newline| newline + 1);
        assert!(cut > 0, "a result limit of {limit} bytes holds no notation");
        let (piece, after) = rest.split_at(cut);
        pieces.push(piece);
        rest = after;
    }
    pieces.push(rest);
    pieces
}
