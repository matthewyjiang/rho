//! What `/mcp` shows of the tools that only read, and what changing a mark
//! does to a server's entry in `config.toml`.
//!
//! The mark is the user's (`read_only` in the server's `tools` table). What a
//! server says of its own tools shows beside it and may be suggested, never
//! taken over without the user's yes.

use std::{collections::BTreeSet, sync::Arc};

use rho_protocol::{
    McpToolInfo, SessionMcpInventoryAnswer, SessionMcpReloadOutcome, SessionMcpServerAnswer,
};
use serde_json::{json, Value};

use super::{
    picker::OverlayChrome, PickerBadge, PickerBadgePlacement, PickerBadgeTone, PickerItem,
    PickerLayout, UiPicker,
};

/// What a `read_only` list holds to mark the whole server.
const WHOLE_SERVER: &str = "*";
/// The row that marks what the server says only reads.
const TAKE_HINTS: &str = "take-hints";
/// The row that marks the whole server.
const WHOLE_SERVER_ROW: &str = "whole-server";
/// What the row of a tool holds before its name.
const TOOL_ROW: &str = "tool:";

/// The session's MCP servers as `/mcp` shows them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct McpServers {
    pub(super) inventory: SessionMcpInventoryAnswer,
    /// The servers the user's config marks whole, which the marks of their
    /// tools don't tell from each one marked.
    pub(super) marked_whole: BTreeSet<String>,
}

/// What `/mcp reload` did, and the servers read after it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct McpReloaded {
    pub(super) outcome: SessionMcpReloadOutcome,
    pub(super) servers: Result<Box<McpServers>, String>,
}

/// An open page of `/mcp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum McpPage {
    Loading,
    Servers(Arc<McpServers>),
    Server(Arc<McpServers>, ServerPage),
}

/// A page about one server, which opens over the servers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServerPage {
    pub(super) identity: String,
    pub(super) view: ServerView,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ServerView {
    /// Whether to mark the tools the server says only read.
    Question,
    Tools,
    /// Why its tools can't be marked: the server isn't the user's own.
    Unmarkable,
}

/// A change of a server's marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum McpMark {
    /// Marks the server whole, or takes every mark away.
    WholeServer(bool),
    /// Marks these tools, or takes their marks away.
    Tools { names: Vec<String>, only_read: bool },
}

/// What Enter does on a row of a server's page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ServerChoice {
    Back,
    ShowTools,
    Mark(McpMark),
    /// The whole server is marked, so single tools can't be changed.
    WholeServerIsOn,
    /// The tool's name is what marks a whole server, so nothing marks the
    /// tool alone.
    OnlyWithServer,
}

impl McpMark {
    /// `entry`, a server's entry in `config.toml`, with this change. `None`
    /// when the entry is not one Rho could have started.
    pub(super) fn apply(&self, mut entry: Value) -> Option<Value> {
        let fields = entry.as_object_mut()?;
        let mut tools = fields.remove("tools").unwrap_or_else(|| json!({}));
        let table = tools.as_object_mut()?;
        let mut marked: Vec<String> = match table.remove("read_only") {
            Some(list) => serde_json::from_value(list).ok()?,
            None => Vec::new(),
        };
        match self {
            Self::WholeServer(true) => marked = vec![WHOLE_SERVER.to_owned()],
            Self::WholeServer(false) if marked.iter().any(|name| name == WHOLE_SERVER) => {
                marked.clear();
            }
            Self::WholeServer(false) => {}
            // The whole server was marked since the tools were chosen.
            Self::Tools { .. } if marked.iter().any(|name| name == WHOLE_SERVER) => {}
            Self::Tools {
                names,
                only_read: true,
            } => {
                for name in names {
                    if name != WHOLE_SERVER && !marked.contains(name) {
                        marked.push(name.clone());
                    }
                }
            }
            Self::Tools {
                names,
                only_read: false,
            } => marked.retain(|name| !names.contains(name)),
        }
        // Rho 3.34.0 and older start no server whose entry has the list, so
        // an unused one goes.
        if !marked.is_empty() {
            table.insert("read_only".into(), json!(marked));
        }
        if !table.is_empty() {
            fields.insert("tools".into(), tools);
        }
        Some(entry)
    }
}

/// Whether `entry`, a server's entry in `config.toml`, marks it whole.
pub(super) fn marks_whole_server(entry: &Value) -> bool {
    entry["tools"]["read_only"]
        .as_array()
        .is_some_and(|marked| marked.iter().any(|name| name == WHOLE_SERVER))
}

impl McpServers {
    /// These servers with `mark` of the server `identity` as if it were
    /// saved, so the page shows it and the next key builds on it. The
    /// servers read again after the save replace them.
    pub(super) fn with_mark(&self, identity: &str, mark: &McpMark) -> Self {
        let mut servers = self.clone();
        match mark {
            McpMark::WholeServer(true) => {
                servers.marked_whole.insert(identity.to_owned());
            }
            McpMark::WholeServer(false) => {
                servers.marked_whole.remove(identity);
            }
            McpMark::Tools { .. } => {}
        }
        let tools = servers
            .inventory
            .servers
            .iter_mut()
            .filter(|server| server.server.identity == identity)
            .flat_map(|server| server.tools.iter_mut().flatten());
        for tool in tools {
            match mark {
                McpMark::WholeServer(on) => tool.read_only = Some(*on),
                McpMark::Tools { names, only_read } if names.contains(&tool.name) => {
                    tool.read_only = Some(*only_read);
                }
                McpMark::Tools { .. } => {}
            }
        }
        servers
    }

    /// The server `identity` and its tools, when it has some to show.
    fn tools_of(&self, identity: &str) -> Option<&[McpToolInfo]> {
        self.inventory
            .servers
            .iter()
            .find(|server| server.server.identity == identity)
            .and_then(tools)
    }

    /// The page of the server `identity`, if it has one: `shown` is what it
    /// showed before, if it is open. The question comes once, while nothing
    /// is marked, and never in place of the tools.
    pub(super) fn page_of(&self, identity: &str, shown: Option<ServerView>) -> Option<ServerPage> {
        let tools = self.tools_of(identity)?;
        let unmarked = tools.iter().all(|tool| tool.read_only == Some(false));
        let asks = shown != Some(ServerView::Tools) && unmarked && tools.iter().any(can_take_hint);
        Some(ServerPage {
            identity: identity.to_owned(),
            view: if !can_mark(tools) {
                ServerView::Unmarkable
            } else if asks {
                ServerView::Question
            } else {
                ServerView::Tools
            },
        })
    }

    /// What Enter does on the row `value` of `page`.
    pub(super) fn choose(&self, page: &ServerPage, value: &str) -> ServerChoice {
        let tools = self.tools_of(&page.identity).unwrap_or_default();
        let whole = self.marked_whole.contains(&page.identity);
        match page.view {
            ServerView::Question if value == TAKE_HINTS => {
                let hinted = tools.iter().filter(|tool| can_take_hint(tool));
                ServerChoice::Mark(McpMark::Tools {
                    names: hinted.map(|tool| tool.name.clone()).collect(),
                    only_read: true,
                })
            }
            ServerView::Question => ServerChoice::ShowTools,
            ServerView::Unmarkable => ServerChoice::Back,
            ServerView::Tools => match value.strip_prefix(TOOL_ROW) {
                None => ServerChoice::Mark(McpMark::WholeServer(!whole)),
                Some(_) if whole => ServerChoice::WholeServerIsOn,
                Some(WHOLE_SERVER) => ServerChoice::OnlyWithServer,
                Some(name) => {
                    let marked = tools
                        .iter()
                        .any(|tool| tool.name == name && tool.read_only == Some(true));
                    ServerChoice::Mark(McpMark::Tools {
                        names: vec![name.to_owned()],
                        only_read: !marked,
                    })
                }
            },
        }
    }

    /// The picker of `page`, without the servers it opens over. `None` once
    /// the server has no tools to show.
    pub(super) fn server_picker(self: &Arc<Self>, page: ServerPage) -> Option<UiPicker> {
        let tools = self.tools_of(&page.identity)?;
        let title = format!("{}: only reads", page.identity);
        let (items, subtitle, footnote) = match page.view {
            ServerView::Question => {
                let hinted = tools.iter().filter(|tool| can_take_hint(tool)).count();
                let all = count_tools(tools.len());
                let question = if hinted == 1 {
                    format!("1 of {all} says it only reads. Mark it?")
                } else {
                    format!("{hinted} of {all} say they only read. Mark them?")
                };
                let rows = vec![
                    PickerItem::new(format!("Mark {}", count_tools(hinted)), TAKE_HINTS.into()),
                    PickerItem::new("Choose myself".into(), String::new()),
                ];
                (rows, Some(question), None)
            }
            ServerView::Tools => (self.tool_rows(&page.identity, tools), None, None),
            ServerView::Unmarkable => (vec![unmarkable_row(&page.identity)], None, Some(ADD_IT)),
        };
        let question = subtitle.is_some();
        let mut picker = UiPicker::mcp(title, items, McpPage::Server(Arc::clone(self), page))
            .with_layout(PickerLayout::Overlay)
            .with_badge_placement(PickerBadgePlacement::Column)
            .with_overlay_chrome(OverlayChrome {
                nav_label: " TOOLS".into(),
                nav_keys_hint: "↑↓ tools".into(),
                ..OverlayChrome::default()
            })
            .with_overlay_notes(subtitle, footnote.map(str::to_owned))
            .with_confirm_verb(if question { "confirm" } else { "on/off" });
        if question {
            // Marking what a server says of itself takes a deliberate choice.
            picker.selected = 1;
        }
        Some(picker)
    }

    fn tool_rows(&self, identity: &str, tools: &[McpToolInfo]) -> Vec<PickerItem> {
        let whole = PickerItem {
            preview: Some("also tools it adds later".into()),
            badge: Some(on_off(self.marked_whole.contains(identity))),
            space_confirms: true,
            ..PickerItem::new("Whole server".into(), WHOLE_SERVER_ROW.into())
        };
        let rows = tools.iter().map(|tool| PickerItem {
            section: Some("TOOLS".into()),
            preview: Some(
                match tool.read_only_hint {
                    Some(true) => "says it only reads",
                    Some(false) => "says it can change things",
                    None => "says nothing",
                }
                .into(),
            ),
            badge: Some(on_off(tool.read_only == Some(true))),
            space_confirms: true,
            ..PickerItem::new(tool.name.clone(), format!("{TOOL_ROW}{}", tool.name))
        });
        std::iter::once(whole).chain(rows).collect()
    }
}

const ADD_IT: &str = "To mark them, add the server to your own config.";

fn unmarkable_row(identity: &str) -> PickerItem {
    let from = if from_plugin(identity) {
        "From a plugin"
    } else {
        "Not from your config"
    };
    PickerItem {
        selection_verb: Some("back"),
        ..PickerItem::new(
            format!("{from}, so its tools can't be marked."),
            String::new(),
        )
    }
}

/// Whether the server `identity` comes from a plugin, whose name is then
/// before a slash. No other server's name may have one.
fn from_plugin(identity: &str) -> bool {
    identity.contains('/')
}

fn on_off(on: bool) -> PickerBadge {
    PickerBadge {
        text: if on { "on" } else { "off" }.into(),
        tone: if on {
            PickerBadgeTone::Healthy
        } else {
            PickerBadgeTone::Muted
        },
    }
}

/// Whether `tool` can be marked because its server says it only reads. A
/// tool named `*` can't, as that name would mark the whole server.
fn can_take_hint(tool: &McpToolInfo) -> bool {
    tool.read_only_hint == Some(true) && tool.name != WHOLE_SERVER
}

/// Whether the user can mark `tools`, which all come from one server.
fn can_mark(tools: &[McpToolInfo]) -> bool {
    tools.iter().all(|tool| tool.read_only.is_some())
}

fn count_tools(count: usize) -> String {
    format!("{count} tool{}", super::plural_suffix(count))
}

/// Whether every tool of `server` is marked, so the user may have marked it
/// whole.
pub(super) fn all_marked(server: &SessionMcpServerAnswer) -> bool {
    tools(server).is_some_and(|tools| tools.iter().all(|tool| tool.read_only == Some(true)))
}

/// The tools of `server`, when it has some to show.
pub(super) fn tools(server: &SessionMcpServerAnswer) -> Option<&[McpToolInfo]> {
    server.tools.as_deref().filter(|tools| !tools.is_empty())
}

/// What the servers' list says of the tools of `server`, such as `15 tools ·
/// 12 only read`.
pub(super) fn summary(server: &SessionMcpServerAnswer) -> Option<String> {
    let tools = tools(server)?;
    let count = count_tools(tools.len());
    if !can_mark(tools) {
        return Some(if from_plugin(&server.server.identity) {
            format!("{count} · from a plugin")
        } else {
            count
        });
    }
    let marked = tools
        .iter()
        .filter(|tool| tool.read_only == Some(true))
        .count();
    Some(if marked == 0 {
        count
    } else if marked == tools.len() {
        format!("{count} · all only read")
    } else {
        format!("{count} · {marked} only read")
    })
}

#[cfg(test)]
#[path = "mcp_marks_tests.rs"]
mod tests;
