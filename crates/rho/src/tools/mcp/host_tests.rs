use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::ToolSpec,
    tool::{Tool, ToolContext, ToolFuture, ToolInvocation},
};
use serde_json::json;

use super::McpChanges;
use crate::tools::mcp::McpSessionReport;

struct Named(&'static str);

impl Tool for Named {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.0.into(),
            description: String::new(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        unreachable!("never called")
    }
}

fn named(tools: &[Arc<dyn Tool>]) -> Vec<String> {
    tools.iter().map(|tool| tool.spec().name).collect()
}

// Failure mode: two reloads in one turn hand the tool set a tool to remove
// that it never listed (the first reload added it, the second retired it),
// or drop a retirement, so a closed server's tool stays callable.
// Owner layer: MCP host change accumulation.
#[test]
fn a_later_reload_cancels_what_an_earlier_one_added() {
    let listed: Arc<dyn Tool> = Arc::new(Named("listed"));
    let brief: Arc<dyn Tool> = Arc::new(Named("brief"));
    let lasting: Arc<dyn Tool> = Arc::new(Named("lasting"));
    let mut changes = McpChanges {
        report: McpSessionReport::default(),
        retired: vec![Arc::clone(&listed)],
        added: vec![Arc::clone(&brief), Arc::clone(&lasting)],
    };

    changes.merge(McpChanges {
        report: McpSessionReport::default(),
        retired: vec![brief],
        added: Vec::new(),
    });

    assert_eq!(
        (named(&changes.retired), named(&changes.added)),
        (vec!["listed".to_owned()], vec!["lasting".to_owned()])
    );
}
