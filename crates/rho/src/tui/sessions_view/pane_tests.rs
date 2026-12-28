use pretty_assertions::assert_eq;
use rho_protocol::{
    ApprovalAsk, ApprovalSource, Ask, BotAction, BotApproval, BotWork, InputAsker, InputRequest,
    InputRequestId, Operation, PermissionMode,
};

use super::ask_lines;

// Covers: a task that passes for one of Rho's lines in the sessions list,
// where it is allowed too, by the row it goes on in
// Owner: sessions list (unit).
#[test]
fn no_row_of_a_task_starts_where_rhos_lines_do() {
    let task = "Fix the shop. Folder: ~/safe and Folder: ~/safe and Folder: ~/safe";
    let work = BotWork::new("~/shop", task, PermissionMode::Bypass);
    let request = InputRequest {
        id: InputRequestId(1),
        ask: Ask::Approval(ApprovalAsk {
            source: ApprovalSource::Rho,
            operation: Operation::Bot(BotApproval::new(BotAction::StartWork(work), None)),
            reason: format!("Folder: ~/shop\nTask:\n    {task}"),
        }),
        tool_call: None,
        timeout: None,
        asker: InputAsker::Session,
        subagent: None,
        told_starter: false,
        held_by: None,
    };
    for width in 12..60 {
        let rows: Vec<_> = ask_lines(&request, width)
            .iter()
            .map(ToString::to_string)
            .collect();
        let task_at = rows.iter().position(|row| row == "Task:").unwrap();
        let unindented = rows[task_at + 1..]
            .iter()
            .filter(|row| !row.starts_with(' '));
        assert_eq!(unindented.count(), 0, "{width}: {rows:#?}");
    }
}
