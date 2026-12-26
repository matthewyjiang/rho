use std::sync::Arc;

use super::{UserContent, WireEntry};
use crate::model::{ContentBlock, Message, ToolResult};

// Covers: a request that copies user content or tool results still sends the
// right bytes, but takes a second conversation's worth of memory.
// Owner: provider wire conversion
#[test]
fn wire_entries_share_large_payloads() {
    let blocks: Arc<[ContentBlock]> = vec![ContentBlock::Text("prompt".into())].into();
    let result = Arc::new(ToolResult::succeeded("call_1", "contents"));
    for message in [
        Message::User(Arc::clone(&blocks)),
        Message::BoundaryInput(Arc::clone(&blocks)),
        Message::ToolResult(Arc::clone(&result)),
    ] {
        let shared = match WireEntry::from(&message) {
            WireEntry::User(UserContent::Blocks(sent)) => Arc::ptr_eq(&sent, &blocks),
            WireEntry::ToolResult(sent) => Arc::ptr_eq(&sent, &result),
            _ => false,
        };
        assert!(shared, "{message:?}");
    }
}
