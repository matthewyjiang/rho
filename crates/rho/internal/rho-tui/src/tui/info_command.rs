use std::{borrow::Cow, path::PathBuf};

use ratatui::text::Line;
use rho_protocol::{SessionCapability, TokenUsage};
use rho_providers::model::{ContextUsage, ContextUsageSource, ModelMetadata};
use rho_providers::provider::{resolve_auth_mode, ProviderAuthKind};

use super::{
    command_block::CommandBlock,
    types::ExtraCosts,
    usage_cost::{context_fill_percent, resolved_context_window, session_total_cost_usd_micros},
    workspace::git_branch,
    App,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::claude_runtime::auth;
use rho_sessions::app::compaction_report::CompactionReport;
use rho_sessions::commands::SessionEngine;
use rho_sessions::presentation::number::format_usd;
use rho_sessions::presentation::number::grouped as format_number;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BillingInfo {
    Metered,
    Subscription,
    /// Another runtime's agent runs the session, on the person's own plan
    /// with its vendor.
    RuntimeSubscription(AgentRuntime),
    /// Kiro's: it reports no dollars, so any in its session were spent
    /// elsewhere, as by a subagent on a metered API.
    KiroCredits,
}

impl BillingInfo {
    /// Who bills a session `engine` runs, on `provider` signed in with
    /// `auth`.
    fn of_session(engine: &SessionEngine, provider: &str, auth: &str) -> Self {
        match AgentRuntime::try_from(engine.runtime) {
            Ok(AgentRuntime::Rho) => Self::from_provider_auth(provider, auth),
            Ok(AgentRuntime::Kiro) => Self::KiroCredits,
            Ok(
                runtime @ (AgentRuntime::ClaudeCli
                | AgentRuntime::Antigravity
                | AgentRuntime::Devin),
            ) => Self::RuntimeSubscription(runtime),
            // A runtime this rho does not know by name.
            Err(_) => Self::Subscription,
        }
    }

    fn from_provider_auth(provider: &str, auth: &str) -> Self {
        let kind = resolve_auth_mode(auth).map(|(_, mode)| mode.auth_kind);
        match kind {
            _ if provider == "openai-codex" => Self::Subscription,
            Some(
                ProviderAuthKind::CodexOAuth { .. }
                | ProviderAuthKind::XaiOAuth { .. }
                | ProviderAuthKind::Account(_),
            ) => Self::Subscription,
            _ => Self::Metered,
        }
    }

    fn description(self) -> Cow<'static, str> {
        match self {
            Self::Metered => "metered API".into(),
            Self::Subscription => "subscription".into(),
            Self::RuntimeSubscription(runtime) => {
                format!("{} subscription", runtime.display_name()).into()
            }
            Self::KiroCredits => "Kiro credits".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct RuntimeInfo {
    version: String,
    provider: String,
    model: String,
    /// Absent when the runtime sets it itself, so rho cannot say it.
    reasoning: Option<String>,
    permission_mode: String,
    advisor: String,
    billing: BillingInfo,
    /// The cost adds an estimate of the response under way.
    cost_estimated: bool,
    cwd: PathBuf,
    /// Directories added to the session's workspace scope.
    added_dirs: Vec<PathBuf>,
    branch: Option<String>,
    main_cost_usd_micros: Option<u64>,
    /// The session's tokens as its daemon counted them, if it did.
    tokens: Option<TokenUsage>,
    context_usage: Option<ContextUsage>,
    /// The Compaction section, read from the daemon after the overlay
    /// opens.
    compaction: CompactionSection,
    model_metadata: Option<ModelMetadata>,
    tree: Option<rho_sessions::session::tree::SessionTreeFacts>,
    tree_error: Option<String>,
    /// Session tree is read off the open path so a large file cannot delay the overlay.
    tree_loading: bool,
    /// Probed auth summaries for runtimes outside provider credentials
    /// (Claude, Antigravity, Devin, Kiro).
    external_runtimes: Vec<String>,
    /// Non-main spend for this conversation.
    extra: super::types::ExtraCosts,
}

/// What `/info` knows of the session's compaction.
#[derive(Clone, Debug, Default)]
enum CompactionSection {
    /// Nothing to show, or not read yet.
    #[default]
    Absent,
    Report(CompactionReport),
    /// Why the daemon could not report it.
    Unavailable(String),
}

impl RuntimeInfo {
    /// Fills the Compaction section with what the daemon answered.
    pub(super) fn set_compaction(&mut self, report: Result<CompactionReport, String>) {
        self.compaction = match report {
            Ok(report) => CompactionSection::Report(report),
            Err(error) => CompactionSection::Unavailable(error),
        };
    }

    pub(super) fn tree_loading(&self) -> bool {
        self.tree_loading
    }

    #[cfg(test)]
    pub(super) fn external_runtimes(&self) -> &[String] {
        &self.external_runtimes
    }

    pub(super) fn set_external_runtimes(&mut self, lines: Vec<String>) {
        self.external_runtimes = lines;
    }

    pub(super) fn set_tree(
        &mut self,
        tree: Option<rho_sessions::session::tree::SessionTreeFacts>,
        error: Option<String>,
    ) {
        self.tree = tree;
        self.tree_error = error;
        self.tree_loading = false;
    }

    pub(super) fn begin_tree_load(&mut self) {
        self.tree = None;
        self.tree_error = None;
        self.tree_loading = true;
    }
}

impl App {
    /// Open `/info` from in-memory state. External probes and the session tree
    /// fill in afterwards; this must not await either.
    pub(super) fn execute_info_command(&mut self) -> anyhow::Result<()> {
        let identity = self.info.services.diagnostics.identity();
        // A live turn may still be writing the tree. Read it only when idle.
        let (tree_error, tree_loading) = match self.current_session_id().as_deref() {
            Some(_) if self.is_ui_busy() => (
                Some("tree facts are available after the current model turn".into()),
                false,
            ),
            Some(_) => (None, true),
            None => (None, false),
        };
        // Loading stays false until the turn ends so the unavailable note
        // remains. The idle poll starts the read if the overlay is still open.
        self.info_tree_deferred = tree_error.is_some();
        let info = RuntimeInfo {
            version: identity.rho_version.to_string(),
            provider: identity.provider.to_string(),
            // `/info` keeps the id beside the name: it is where a person
            // looks the id up.
            model: match self.model_names().name(&identity.provider, &identity.model) {
                Some(name) => format!("{name} ({})", identity.model),
                None => identity.model.to_string(),
            },
            reasoning: self
                .session_engine
                .unavailable(SessionCapability::ModelSettings)
                .is_none()
                .then(|| identity.reasoning.to_string()),
            permission_mode: self.info.runtime.permission_mode.as_str().into(),
            advisor: self.advisor_status().detail(),
            billing: BillingInfo::of_session(
                &self.session_engine,
                &self.info.runtime.provider,
                &self.info.runtime.auth,
            ),
            cost_estimated: self.usage.live_stream.is_active(),
            cwd: self.info.runtime.cwd.clone(),
            added_dirs: self.info.runtime.added_dirs.as_slice().to_vec(),
            branch: git_branch(&self.info.runtime.cwd),
            main_cost_usd_micros: super::usage_cost::main_cost_with_live(
                self.usage.main_cost_usd_micros,
                &self.usage.live_stream,
                self.model_metadata.as_ref(),
            ),
            tokens: self.usage.tokens,
            context_usage: self.usage.current_context.clone(),
            // The daemon reports it once asked, below.
            compaction: CompactionSection::Absent,
            model_metadata: self.model_metadata.clone(),
            tree: None,
            tree_error,
            tree_loading,
            external_runtimes: checking_external_runtimes(),
            extra: self.usage.extra,
        };
        self.show_info_overlay(info);
        self.start_info_refresh();
        self.open_daemon_info_compaction();
        Ok(())
    }
}

/// Placeholder rows painted before the Claude, Antigravity, Devin and
/// Kiro probes return.
pub(super) fn checking_external_runtimes() -> Vec<String> {
    vec![
        "claude code: checking…".into(),
        format!("{}: checking…", AgentRuntime::Antigravity.as_str()),
        format!("{}: checking…", AgentRuntime::Devin.label()),
        format!("{}: checking…", AgentRuntime::Kiro.label()),
    ]
}

pub(super) async fn load_external_runtimes() -> Vec<String> {
    let (claude, antigravity, devin, kiro) = tokio::join!(
        auth::probe_snapshot(),
        rho_other_agents::antigravity_runtime::auth::query(),
        rho_other_agents::devin_runtime::auth::query(),
        rho_other_agents::kiro_runtime::auth::query(),
    );
    vec![
        claude.auth_description(),
        match antigravity {
            Ok(status) => format!(
                "{}: {}",
                AgentRuntime::Antigravity.as_str(),
                status.description()
            ),
            Err(error) => error.to_string(),
        },
        match devin {
            Ok(status) => format!("{}: {}", AgentRuntime::Devin.label(), status.description()),
            Err(error) => {
                let detail = error.to_string();
                // The error names `devin` itself; the row says it is a preview.
                let detail = detail.strip_prefix("devin: ").unwrap_or(&detail);
                format!("{}: {detail}", AgentRuntime::Devin.label())
            }
        },
        match kiro {
            Ok(status) => format!("{}: {}", AgentRuntime::Kiro.label(), status.description()),
            Err(error) => {
                let detail = error.to_string();
                let detail = detail.strip_prefix("kiro: ").unwrap_or(&detail);
                format!("{}: {detail}", AgentRuntime::Kiro.label())
            }
        },
    ]
}

pub(super) fn runtime_info_lines(info: &RuntimeInfo, width: usize) -> Vec<Line<'static>> {
    let mut block = CommandBlock::on_surface(width);
    block.push_header("rho", &format!("v{}", info.version));

    block.push_section("Model");
    block.push_field("Provider", &info.provider);
    block.push_field("Model", &info.model);
    if let Some(reasoning) = &info.reasoning {
        block.push_field("Reasoning", reasoning);
    }
    block.push_field("Permissions", &info.permission_mode);
    block.push_field("Advisor", &info.advisor);
    block.push_field("Billing", &info.billing.description());

    block.push_section("External runtimes");
    for line in &info.external_runtimes {
        block.push_note(line);
    }

    block.push_section("Session");
    if info.tree_loading {
        block.push_note("checking…");
    } else if let Some(tree) = &info.tree {
        block.push_field(
            "Active leaf",
            tree.active_leaf_id
                .as_ref()
                .map_or("none", |id| id.as_str()),
        );
        block.push_field("Nodes", &tree.node_count.to_string());
        block.push_field("Branches", &tree.branch_count.to_string());
    } else if let Some(error) = &info.tree_error {
        block.push_note(&format!("Session tree unavailable: {error}"));
    } else {
        block.push_note("No durable conversation state yet.");
    }

    block.push_section("Session usage");
    push_usage_fields(&mut block, info);

    match &info.compaction {
        CompactionSection::Report(report) if !report.rows.is_empty() => {
            block.push_section("Compaction");
            for row in &report.rows {
                block.push_field(&row.label, &row.value);
            }
        }
        CompactionSection::Unavailable(error) => {
            block.push_section("Compaction");
            block.push_note(&format!("Compaction unavailable: {error}"));
        }
        CompactionSection::Report(_) | CompactionSection::Absent => {}
    }

    block.push_section("Workspace");
    block.push_field("Directory", &info.cwd.display().to_string());
    for dir in &info.added_dirs {
        block.push_field("Added", &dir.display().to_string());
    }
    block.push_field(
        "Git branch",
        info.branch.as_deref().unwrap_or("not in a Git worktree"),
    );
    block.finish()
}

/// Plain-text report for the clipboard. Wider than the panel so a pasted
/// field stays one line instead of keeping the on-screen wrap.
const INFO_COPY_WIDTH: usize = 200;

pub(super) fn info_copy_text(info: &RuntimeInfo) -> String {
    runtime_info_lines(info, INFO_COPY_WIDTH)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn push_usage_fields(block: &mut CommandBlock, info: &RuntimeInfo) {
    if let Some(context) =
        format_context_row(info.context_usage.as_ref(), info.model_metadata.as_ref())
    {
        block.push_field("Context", &context);
    } else {
        block.push_field("Context", "not reported");
    }

    // A daemon that reports a context but no tokens predates them.
    if info.tokens.is_none() && info.context_usage.is_none() {
        block.push_note("No token usage recorded yet.");
    }
    if let Some(tokens) = info.tokens {
        push_token_fields(block, tokens);
    }
    push_cost_fields(block, info);
}

/// The counts the session's daemon reported; a count no provider reported
/// has no row.
fn push_token_fields(block: &mut CommandBlock, tokens: TokenUsage) {
    for (label, count) in [
        ("Input tokens", tokens.input_tokens),
        ("Output tokens", tokens.output_tokens),
        ("Cache read", tokens.cache_read_tokens),
        ("Cache write", tokens.cache_write_tokens),
    ] {
        if let Some(count) = count {
            block.push_field(label, &format_number(count));
        }
    }
    if let Some(percent) = tokens.cache_hit_percent() {
        block.push_field("Cache hit", &format!("{percent:.1}%"));
    }
}

fn push_cost_fields(block: &mut CommandBlock, info: &RuntimeInfo) {
    let main_cost_micros = info.main_cost_usd_micros;
    let extra = info.extra;
    let Some(total_micros) = session_total_cost_usd_micros(main_cost_micros, extra.total()) else {
        return;
    };
    let equivalent = cost_equivalent_suffix(info.billing);
    let main_qualifier = if info.cost_estimated {
        " estimated"
    } else {
        ""
    };

    for (label, value) in cost_field_rows(
        main_cost_micros,
        extra,
        total_micros,
        main_qualifier,
        equivalent,
    ) {
        block.push_field(label, &value);
    }
}

/// Labels for /info cost rows. One component stays a single labeled field;
/// multiple components break out each component plus Total.
fn cost_field_rows(
    main_cost_micros: Option<u64>,
    extra: ExtraCosts,
    total_micros: u64,
    main_qualifier: &str,
    equivalent: &str,
) -> Vec<(&'static str, String)> {
    let format_amount =
        |amount: u64, qualifier: &str| format!("{}{qualifier}{equivalent}", format_usd(amount));

    let mut rows = Vec::new();
    if let Some(main) = main_cost_micros {
        rows.push(("Main cost", format_amount(main, main_qualifier)));
    }
    for (label, amount) in [
        ("Subagent cost", extra.subagent),
        ("Advisor cost", extra.advisor),
        ("Cache warm cost", extra.cache_warm),
    ] {
        if amount > 0 {
            rows.push((label, format_amount(amount, "")));
        }
    }

    match rows.len() {
        0 => rows,
        1 => {
            if rows[0].0 == "Main cost" {
                rows[0].0 = "Cost";
            }
            rows
        }
        _ => {
            rows.push(("Total cost", format_amount(total_micros, "")));
            rows
        }
    }
}

fn cost_equivalent_suffix(billing: BillingInfo) -> &'static str {
    match billing {
        BillingInfo::Metered | BillingInfo::KiroCredits => "",
        BillingInfo::Subscription | BillingInfo::RuntimeSubscription(_) => " API equivalent",
    }
}

/// Formats the `/info` context row; shows consumption even when no limit is
/// reported.
fn format_context_row(
    context_usage: Option<&ContextUsage>,
    model_metadata: Option<&ModelMetadata>,
) -> Option<String> {
    let window = resolved_context_window(context_usage, model_metadata);
    let source = match context_usage.map(|usage| usage.source) {
        Some(ContextUsageSource::Estimated) => "estimated",
        Some(ContextUsageSource::ProviderReported) => "provider reported",
        Some(ContextUsageSource::UnknownAfterCompaction) => "unknown after compaction",
        None => "model limit",
    };
    let Some(tokens) = context_usage.and_then(|usage| usage.tokens) else {
        // Nothing reported at all: let the caller render its fallback row.
        let window = window?;
        return Some(format!(
            "unknown / {} tokens ({source})",
            format_number(window)
        ));
    };
    let Some(window) = window else {
        // Without a known limit there is no fill percent; still show consumption.
        return Some(format!("{} tokens ({source})", format_number(tokens)));
    };
    let percent = context_fill_percent(tokens, window);
    Some(format!(
        "{} / {} tokens ({percent:.1}%, {source})",
        format_number(tokens),
        format_number(window)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels<'a>(rows: &'a [(&'a str, String)]) -> Vec<&'a str> {
        rows.iter().map(|(label, _)| *label).collect()
    }

    fn extra(subagent: u64, advisor: u64, cache_warm: u64) -> ExtraCosts {
        ExtraCosts {
            subagent,
            advisor,
            cache_warm,
        }
    }

    #[test]
    fn cost_rows_cover_single_and_multi_component_layouts() {
        let cases: [(Option<u64>, ExtraCosts, &[&str]); 7] = [
            (Some(1_000), extra(0, 0, 0), &["Cost"]),
            (None, extra(2_000, 0, 0), &["Subagent cost"]),
            (None, extra(0, 3_000, 0), &["Advisor cost"]),
            (
                Some(1_000),
                extra(0, 3_000, 0),
                &["Main cost", "Advisor cost", "Total cost"],
            ),
            (
                Some(1_000),
                extra(2_000, 3_000, 0),
                &["Main cost", "Subagent cost", "Advisor cost", "Total cost"],
            ),
            (
                None,
                extra(2_000, 3_000, 0),
                &["Subagent cost", "Advisor cost", "Total cost"],
            ),
            (
                Some(1_000),
                extra(0, 0, 400),
                &["Main cost", "Cache warm cost", "Total cost"],
            ),
        ];
        for (main, extra, expected) in cases {
            let total = main.unwrap_or(0) + extra.total();
            assert_eq!(
                labels(&cost_field_rows(main, extra, total, "", "")),
                expected
            );
        }
    }

    // Covers: the /info context row shows consumption without a reported
    // limit, uses metadata when usage is absent, and falls back to the
    // caller's "not reported" row when nothing is known.
    // Owner: /info context row
    #[test]
    fn context_row_formats_usage_and_limit_combinations() {
        let mut metadata = ModelMetadata::default();
        metadata.advertised_context_window = Some(200_000);
        for (case, usage, metadata, expected) in [
            (
                "tokens without a reported limit",
                Some(ContextUsage::estimated(123_456, None)),
                None,
                Some("123,456 tokens (estimated)"),
            ),
            (
                "tokens with a reported limit",
                Some(ContextUsage::estimated(50_000, Some(200_000))),
                None,
                Some("50,000 / 200,000 tokens (25.0%, estimated)"),
            ),
            ("nothing known", None, None, None),
            (
                "metadata window without usage",
                None,
                Some(&metadata),
                Some("unknown / 200,000 tokens (model limit)"),
            ),
        ] {
            assert_eq!(
                format_context_row(usage.as_ref(), metadata),
                expected.map(String::from),
                "{case}"
            );
        }
    }

    #[test]
    fn cost_rows_preserve_main_qualifier_and_amounts() {
        let rows = cost_field_rows(
            Some(1_500_000),
            extra(500_000, 0, 0),
            2_000_000,
            " estimated",
            "",
        );
        assert_eq!(
            rows,
            vec![
                ("Main cost", "$1.500 estimated".into()),
                ("Subagent cost", "$0.500".into()),
                ("Total cost", "$2.000".into()),
            ]
        );
    }
}
