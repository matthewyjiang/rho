//! Full-text pages of the conversation tree. Keep a row whole unless it
//! cannot fit a message by itself, and continue by id, not by row number:
//! a branch can gain a turn anywhere in the traversal between requests.

use rho_protocol::{
    ErrorCode, RpcError, SessionTreeResponse, SessionTreeRow, TreeNodeId, TreeRowContent,
    TreeTextCursor,
};
use rho_sessions::app::session_events::encoded_len;

fn text(row: &mut SessionTreeRow) -> Option<&mut String> {
    match &mut row.content {
        TreeRowContent::Turn(turn) => turn.prompt.as_mut().map(|prompt| &mut prompt.text),
        _ => None,
    }
}

/// `limit` budgets the JSON rows, including separators. The daemon reserves
/// the envelope separately, including two node ids (`current` and `next`).
pub(super) fn read(
    mut rows: impl Iterator<Item = SessionTreeRow>,
    current: Option<TreeNodeId>,
    cursor: Option<TreeTextCursor>,
    limit: usize,
) -> Result<SessionTreeResponse, RpcError> {
    let mut page = SessionTreeResponse::new(Vec::new(), current);
    let mut left = limit;
    let mut offset = 0;
    let first = if let Some(cursor) = cursor {
        let mut row = rows.find(|row| row.id == cursor.row).ok_or_else(|| {
            RpcError::new(
                ErrorCode::ConversationMoved,
                "the tree no longer holds the requested row",
            )
        })?;
        if cursor.offset != 0 {
            let invalid =
                || RpcError::new(ErrorCode::InvalidParams, "invalid tree prompt byte offset");
            let prompt = text(&mut row).ok_or_else(invalid)?;
            offset = usize::try_from(cursor.offset).map_err(|_| invalid())?;
            if offset >= prompt.len() || !prompt.is_char_boundary(offset) {
                return Err(invalid());
            }
            prompt.drain(..offset);
        }
        Some(row)
    } else {
        rows.next()
    };
    for mut row in first.into_iter().chain(rows) {
        let bytes = encoded_len(&row).ok_or_else(|| {
            RpcError::new(ErrorCode::InternalError, "could not encode a tree row")
        })? + 1;
        if bytes <= left {
            left -= bytes;
            page.rows.push(row);
            continue;
        }
        if !page.rows.is_empty() {
            page.next = Some(TreeTextCursor::new(row.id, 0));
            break;
        }
        // A single oversized prompt: even a control byte takes at most
        // six bytes in JSON (\u0000). Never split a UTF-8 character.
        let too_large = || {
            RpcError::new(
                ErrorCode::InternalError,
                format!("tree row needs {bytes} bytes and cannot be split to fit the {limit}-byte page budget"),
            )
        };
        let prompt = text(&mut row).ok_or_else(too_large)?;
        let body = std::mem::take(prompt);
        let overhead = encoded_len(&row).ok_or_else(too_large)? + 1;
        let cut = body.floor_char_boundary(limit.saturating_sub(overhead) / 6);
        if cut == 0 {
            return Err(too_large());
        }
        *text(&mut row).ok_or_else(too_large)? = body[..cut].to_owned();
        page.next = Some(TreeTextCursor::new(row.id.clone(), (offset + cut) as u64));
        page.rows.push(row);
        break;
    }
    Ok(page)
}
