use std::time::Duration;

use pretty_assertions::assert_eq;

use super::{
    super::{from_2x, CompactionLevels, CompactionPercents, Config, ConfigDocument, ConfigWarning},
    has_valid_entries, resolve,
};
use rho_providers::reasoning::ReasoningLevel;

fn parse_settings(text: &str) -> anyhow::Result<(Config, Vec<ConfigWarning>)> {
    Config::parse_settings_with_warnings(text)
}

fn load_error(text: &str) -> String {
    format!("{:#}", parse_settings(text).unwrap_err())
}

// Covers: a typed edit rewrites only the keys it changed; comments, key
// order, and untouched keys stay as the user wrote them.
// Owner: config save
#[test]
fn writing_a_key_keeps_comments_and_key_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let original = r#"# conversation defaults
[model]
provider = "openai" # pinned
model = "gpt-5.5"
auth = "api-key"

[compaction]
# when to compact
compact_threshold_percent = 80 # tuned by hand
auto_compact = true
"#;
    std::fs::write(&path, original).unwrap();

    Config::edit(&path, |config| {
        config.compact_threshold_percent = Some(70);
        config.fast_mode = true;
    })
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        r#"# conversation defaults
[model]
provider = "openai" # pinned
model = "gpt-5.5"
auth = "api-key"
fast_mode = true

[compaction]
# when to compact
compact_threshold_percent = 70 # tuned by hand
auto_compact = true
"#
    );
}

// Covers: a scalar edit must not re-encode hand-edited structured tables.
// Owner: config save
#[test]
fn writing_a_scalar_leaves_providers_byte_identical() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let original = r#"[behavior]
workspace_rewind = true
rtk = true # removed setting

[providers.custom.composer]   # local gateway
base_url   =   "http://127.0.0.1:8787/v1"   # spacing kept
"#;
    std::fs::write(&path, original).unwrap();

    Config::edit(&path, |config| config.workspace_rewind = false).unwrap();

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        original.replace("workspace_rewind = true", "workspace_rewind = false")
    );
}

// Covers: out-of-range values fail loudly instead of being clamped, and the
// error names the key, the limit, and the place.
// Owner: config load
#[test]
fn out_of_range_values_name_the_key_limit_and_place() {
    for (text, expected) in [
        (
            "[compaction]\ncompact_threshold_percent = 101\n",
            "`compaction.compact_threshold_percent`: must be at most 100 (line 2, column 29)",
        ),
        (
            "[compaction]\ncompact_target_percent = 0\n",
            "`compaction.compact_target_percent`: must be at least 1 (line 2, column 26)",
        ),
        (
            "[behavior]\nagent_concurrency = 513\n",
            "`behavior.agent_concurrency`: must be at most 512 (line 2, column 21)",
        ),
        (
            "[behavior]\nagent_concurrency = 0\n",
            "`behavior.agent_concurrency`: must be at least 1 (line 2, column 21)",
        ),
        (
            "[behavior]\nagent_concurrency = \"lots\"\n",
            "`behavior.agent_concurrency`: must be a whole number or \"unlimited\" (line 2, column 21)",
        ),
        (
            "[behavior]\nprovider_max_retries = 4294967296\n",
            "`behavior.provider_max_retries`: must be at most 4294967295 (line 2, column 24)",
        ),
        (
            "[output]\nmax_output_bytes = -1\n",
            "`output.max_output_bytes`: must be at least 1 (line 2, column 20)",
        ),
    ] {
        assert_eq!(load_error(text), expected, "{text}");
    }
}

// Covers: a key a newer Rho wrote keeps Rho from starting, goes
// unsaid, or is gone from the file once Rho saves it; a look at a file that
// may be half saved takes the key for one it knows.
// Owner: config load
#[test]
fn an_unknown_key_is_ignored_said_and_kept() {
    let text = "telemetry = \"off\"\n\n[behavior]\nfrom_newer = \"beta\"\n\n[newer.table]\nkey = 1\n\n[model]\ncontext_window = 1\n";
    let placed = [
        "unknown key `telemetry` (line 1, column 1)",
        "unknown key `behavior.from_newer` (line 4, column 1)",
        "unknown key `newer.table.key` (line 7, column 1)",
        "unknown key `model.context_window` (line 10, column 1)",
    ];
    let (_, warnings) = parse_settings(text).unwrap();
    assert_eq!(
        warnings,
        placed.map(|placed| ConfigWarning::UnknownKey {
            placed: placed.into()
        })
    );
    assert!(!has_valid_entries(&ConfigDocument::parse(text).unwrap()));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    Config::edit(&path, |config| config.max_output_bytes = 5).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert_eq!(saved, format!("{text}\n[output]\nmax_output_bytes = 5\n"));
}

// Covers: a slip in a key, or a wrong value, drops a setting, such as the
// permission mode, with only a warning.
// Owner: config load
#[test]
fn a_slip_or_a_wrong_value_is_an_error() {
    for (text, expected) in [
        (
            "[behavior]\npermision_mode = \"plan\"\n",
            "unknown key `behavior.permision_mode`; did you mean `behavior.permission_mode`? (line 2, column 1)",
        ),
        (
            "[behaviour]\npermission_mode = \"plan\"\n",
            "unknown key `behaviour.permission_mode`; did you mean `behavior.permission_mode`? (line 2, column 1)",
        ),
        (
            "[providrs.openai]\nauth = \"api-key\"\n",
            "unknown key `providrs.openai.auth`; did you mean `providers`? (line 2, column 1)",
        ),
        (
            "[model]\nprovder = \"openai\"\n",
            "unknown key `model.provder`; did you mean `model.provider`? (line 2, column 1)",
        ),
        (
            "[behavior]\nedit_tool = \"sed\"\n",
            "`behavior.edit_tool`: must be one of auto, str_replace, apply_patch (line 2, column 13)",
        ),
    ] {
        assert_eq!(load_error(text), expected, "{text}");
    }
}

// Covers: a file rho 2.x saved is refused naming the rho that converts it,
// rather than loaded without the settings it kept under other keys, while a mistake in a later file is still named as such.
// Owner: config load
#[test]
fn a_2x_file_says_which_rho_converts_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let shown = path.display();
    let converts = format!(
        "{shown} is from Rho 2.x; install and run Rho 3.46 once to convert it, then update to 4.0"
    );
    for (text, expected) in [
        ("model = \"gpt-5.5\"\n", converts.clone()),
        ("[model]\nprovider = \"openai\"\n\n[display]\nzen_mode = true\n", converts.clone()),
        ("[behavior]\nedit_tool = \"hashline\"\n", converts.clone()),
        ("[providers.custom.mock]\nedit_tool = \"hashline\"\n", converts),
        (
            "[behavior]\nenable_subagent = true\n",
            format!("invalid config file {shown}: unknown key `behavior.enable_subagent`; did you mean `behavior.enable_subagents`? (line 2, column 1)"),
        ),
    ] {
        std::fs::write(&path, text).unwrap();
        let error = Config::load(Some(path.clone())).unwrap_err();
        assert_eq!(format!("{error:#}"), expected, "{text}");
    }
    // What 3.46 leaves as it is, so sending someone back to it would not help.
    for left in [
        "# Colors\n[display]\n",
        "[display]\nfrom_newer = 1\n",
        "[internal_agents.advisor]\nedit_tool = \"hashline\"\n",
    ] {
        let doc = ConfigDocument::parse(left).unwrap();
        assert_eq!(from_2x("config.toml", /*file*/ None, &doc), None, "{left}");
    }
}

// Covers: a rho 2.x file linked from a folder nothing can write, as Nix
// leaves it, is not sent to 3.46 for a conversion it can't save, but names
// the keys to change at its source.
// Owner: config load
#[cfg(unix)]
#[test]
fn a_read_only_2x_file_names_the_keys_to_change() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};
    let store = tempfile::tempdir().unwrap();
    let saved = store.path().join("store-config.toml");
    std::fs::write(
        &saved,
        "model = \"gpt-5.5\"\n[behavior]\nedit_tool = \"hashline\"\n[display]\nzen_mode = true\n",
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    std::os::unix::fs::symlink(&saved, &path).unwrap();
    let mode = |mode| std::fs::set_permissions(store.path(), Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let error = Config::load(Some(path.clone())).unwrap_err();
    mode(0o755).unwrap();
    assert_eq!(
        format!("{error:#}"),
        format!("{} is from Rho 2.x and is read-only, so Rho can't convert it; run Rho 3.46 once to see where these keys moved, then update the file's source: `model`, `display.zen_mode`, `behavior.edit_tool`", path.display())
    );
}

// Covers: every bad key in one file is reported at once, not one per load.
// Owner: config load
#[test]
fn every_bad_key_is_reported() {
    assert_eq!(
        load_error("[behavior]\nagent_concurrency = 0\n[compaction]\ncompact_threshold_percent = 0\n"),
        "`behavior.agent_concurrency`: must be at least 1 (line 2, column 21)\n`compaction.compact_threshold_percent`: must be at least 1 (line 4, column 29)"
    );
}

// Covers: no error or warning about a file holds a value of it, nor a name
// that is itself what is wrong, whichever table it is in, and each says
// which line to look at.
// Owner: config load
#[test]
fn problems_name_a_line_and_never_quote_the_file() {
    /// No real key.
    const TOKEN: &str = "sk-MADEUP 7f3a@host";
    let line_two = [
        "[behavior]\nedit_tool = \"{}\"\n",
        "[behavior]\nagent_concurrency = \"{}\"\n",
        "[behavior]\nworkspace_rewind = \"{}\"\n",
        "[model]\nmodel = \"@{}\"\n",
        "[model.aliases]\ndeep = \"{}\"\n",
        "[model.aliases]\n\"{}\" = \"openai/gpt-5.5\"\n",
        "[model.aliases]\ndeep = \"{}\"\nfast = [1]\n",
        "[internal_agents.advisor]\nreasoning = \"{}\"\n",
        "[internal_agents.advisor]\nkind = [\"{}\"]\n",
        "[providers.custom.mock]\nbase_url = \"{}\"\n",
        "[providers.custom.mock]\nbase_url = [\"{}\"]\n",
        "[providers.custom]\n\"{}\" = { base_url = \"https://x.example\" }\n",
        "[providers.cliproxyapi]\napi = \"{}\"\n",
        "[providers.ollama]\nbase_url = \"{}\"\n",
        "[browser]\nexecutable = \"{}\"\n",
        "[browser]\nunload_idle_after = \"{}\"\n",
        "[openapi.x]\nspec = [\"{}\"]\n",
        "[prompt_templates]\n\"{}\" = \"text\"\n",
        "[prompt_templates]\nreview = [\"{}\"]\n",
        "[mcp.servers.gh]\n\"{} = 1\n",
        "[browser]\nexecutable = [\"{}\"]\n",
        // A wrong name, and something wrong under it.
        "[openapi]\n\"{}\" = { base_url = \"x\" }\n",
        "[providers.custom]\n\"{}\" = { url = \"x\" }\n",
        "[prompt_templates]\n\"{}\" = [\"a\"]\n",
        "[model.aliases]\n\"{}\" = 1\n",
        "[providers.custom]\nMADEUP_7f3a = { url = \"x\" }\n",
    ];
    for text in line_two {
        let text = text.replace("{}", TOKEN);
        let error = load_error(&text);
        assert!(!error.contains("MADEUP"), "{text}{error}");
        assert!(error.contains("(line 2, column "), "{text}{error}");
    }

    let stdio = "[mcp.servers.gh]\ntransport = \"stdio\"\ncommand = \"x\"\n";
    for (server, expected) in [
        ("[mcp.servers.gh]\ntransport = \"{}\"\n".to_owned(), "`transport`: expected `stdio` or `streamable_http` (line 2, column 13)"),
        (format!("{stdio}env = \"{{}}\"\n"), "`env`: expected a map (line 4, column 7)"),
        (format!("{stdio}enabled = \"{{}}\"\n"), "`enabled`: expected a boolean (line 4, column 11)"),
        (
            // Two wrong in the same way: the first is said.
            format!("{stdio}env = \"{{}}\"\nenv_from_env = \"{{}}\"\n"),
            "`env`: expected a map (line 4, column 7)",
        ),
        (
            // Two wrong in different ways: the first, with its own reason.
            format!("{stdio}env = \"{{}}\"\nargs = \"{{}}\"\n"),
            "`env`: expected a map (line 4, column 7)",
        ),
        (
            "[mcp.servers.gh]\ntransport = \"stdio\"\ncommand = [\"{}\"]\n".to_owned(),
            "`command`: expected a string (line 3, column 11)",
        ),
        (
            // The `url` is right only beside `allow_insecure_http`.
            "[mcp.servers.gh]\ntransport = \"streamable_http\"\nurl = \"http://10.0.0.5/mcp\"\nallow_insecure_http = true\nheaders = \"{}\"\n".to_owned(),
            "`headers`: expected a map (line 5, column 11)",
        ),
        (
            "[mcp.servers.gh]\ntransport = \"streamable_http\"\nurl = \"http://10.0.0.5/mcp\"\nallow_insecure_http = \"{}\"\n".to_owned(),
            "`allow_insecure_http`: expected a boolean (line 4, column 23)",
        ),
        (
            format!("{stdio}cmd = \"{{}}\"\nargs = \"{{}}\"\n"),
            "unknown field `cmd`, expected one of `enabled`, `tools`, `log_level`, `sampling`, `command`, `args`, `cwd`, `env`, `env_from_env`, `env_from_secret` (line 4, column 1)",
        ),
        (
            format!("{stdio}env = {{ A = \"{{}}\" }}\nenv_from_env = {{ A = \"B\" }}\n"),
            "stdio env repeats child variable `A` across env and env_from_env (line 1, column 14)",
        ),
        (
            format!("{stdio}env_from_secret = [\"{{}}\"]\n"),
            "`env_from_secret`: an MCP secret name must contain only ASCII letters, digits, '-' or '_' (line 4, column 19)",
        ),
        (
            format!("{stdio}env = {{ \"{{}}=\" = \"y\" }}\n"),
            "`env`: stdio env variable name must not contain '=' (line 4, column 7)",
        ),
        (
            "[mcp.servers.\"{}\"]\ntransport = \"stdio\"\ncommand = \"x\"\n".to_owned(),
            "server identity must contain only ASCII letters, digits, '-' or '_' (line 1, column 14)",
        ),
    ] {
        let text = server.replace("{}", TOKEN);
        let (config, _) = parse_settings(&text).unwrap();
        let invalid = &config.mcp.invalid_servers;
        let errors = invalid
            .iter()
            .map(|server| server.error.as_str())
            .collect::<Vec<_>>();
        assert_eq!(errors, [expected], "{text}");
        assert!(!invalid[0].identity.contains("MADEUP"), "{invalid:?}");
    }

    let (_, warnings) = parse_settings(&format!(
        "[internal_agents.advisor]\nruntime = \"claude-cli\"\nauth = \"{TOKEN}\"\n\
         [internal_agents.compaction]\nruntime = \"{TOKEN}\"\n"
    ))
    .unwrap();
    assert!(!warnings.is_empty());
    assert!(!format!("{warnings:?}").contains("MADEUP"), "{warnings:?}");
}

// Covers: a config that sets a compaction number keeps the levels it had
// before rho chose them by the window, on every window; one that sets neither
// follows the window; and one left by clearing either of two loads.
// Owner: config load
#[test]
fn compaction_levels_follow_what_the_file_sets() {
    let own = |threshold, target| CompactionLevels::Own(CompactionPercents { threshold, target });
    let cases = [
        (Some(40), Some(6), own(40, 6)),
        (Some(70), Some(30), own(70, 30)),
        (Some(70), None, own(70, 50)),
        (Some(51), None, own(51, 50)),
        (None, Some(30), own(85, 30)),
        (None, Some(45), own(85, 45)),
        (None, Some(84), own(85, 84)),
        (None, None, CompactionLevels::Automatic),
        // These did not load before.
        (Some(50), None, own(50, 25)),
        (Some(40), None, own(40, 20)),
        (Some(2), None, own(2, 1)),
        (None, Some(85), own(93, 85)),
        (None, Some(99), own(100, 99)),
    ];
    for (threshold, target, expected) in cases {
        let line = |key: &str, percent: Option<u8>| {
            percent.map_or(String::new(), |percent| format!("{key} = {percent}\n"))
        };
        let text = format!(
            "[compaction]\n{}{}",
            line("compact_threshold_percent", threshold),
            line("compact_target_percent", target)
        );
        let (config, _) = parse_settings(&text).unwrap();
        assert_eq!(config.compaction_levels(), expected, "{text}");
    }
}

// Covers: the compaction target must stay below the threshold, at load and
// when an edit would break it (and then nothing is written).
// Owner: config load
#[test]
fn compaction_target_at_or_above_threshold_is_rejected() {
    assert_eq!(
        load_error("[compaction]\ncompact_threshold_percent = 60\ncompact_target_percent = 60\n"),
        "`compaction.compact_target_percent`: must be below compaction.compact_threshold_percent (line 3, column 26)"
    );
    // Nothing fits below a threshold of 1, and the error says what the one
    // the file leaves out is.
    assert_eq!(
        load_error("[compaction]\ncompact_threshold_percent = 1\n"),
        "`compaction.compact_target_percent`: must be below compaction.compact_threshold_percent; compaction.compact_target_percent is unset, so 1 (line 1, column 2)"
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let original = "[compaction]\ncompact_threshold_percent = 60\ncompact_target_percent = 40\n";
    std::fs::write(&path, original).unwrap();
    assert!(Config::edit(&path, |config| config.compact_target_percent = Some(70)).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}

// Covers: every registry row saves to the key it loads from, so a config
// saved from scratch reloads to the same values.
// Owner: config registry
#[test]
fn every_agent_setting_round_trips_through_a_fresh_file() {
    // Absolute on every platform; a TOML literal string keeps Windows'
    // backslashes as they are.
    let executable = std::env::temp_dir().join("chrome");
    let (loaded, _) = parse_settings(&format!(
        r#"
[model]
provider = "anthropic"
model = "claude-sonnet-4-5"
auth = "anthropic-api-key"
reasoning = "high"
fast_mode = true

[behavior]
permission_mode = "auto"
advisor_mode = true
enable_subagents = false
agent_concurrency = 3
workspace_rewind = false
keep_cache_warm = true
inline_shell = "zsh"
edit_tool = "apply_patch"
credential_store = "file"

[internal_agents.advisor]
provider = "openai"
model = "gpt-5.5"
auth = "api-key"
reasoning = "low"

[internal_agents.permission-classifier]
provider = "openai"
model = "gpt-5.5-mini"
auth = "api-key"
reasoning = "minimal"

[questionnaire]
timeout_seconds = 30

[compaction]
auto_compact = false
compact_threshold_percent = 70
compact_target_percent = 30

[output]
max_output_bytes = 4096

[codemode]
mode = "only"

[web_search]
mode = "backend"
backend = "exa"
openai.connection = "codex"
openai.api_base_url = "https://openai.example/v1"
exa.connection = "mcp"
exa.api_base_url = "https://exa.example"
exa.mcp_url = "https://exa.example/mcp"
brave.api_base_url = "https://brave.example"
firecrawl.api_base_url = "https://firecrawl.example"

[xai]
image_generation = true

[browser]
executable = '{}'
sandbox = false
unload_idle_after = "90s"
"#,
        executable.display()
    ))
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    loaded.save(Some(path.clone())).unwrap();

    assert_eq!(
        format!("{:#?}", Config::load(Some(path)).unwrap()),
        format!("{loaded:#?}")
    );
}

// Covers: a file with `[forges]` from Rho 3 opens, says that the table
// no longer works, and keeps it for Rho 3.46 when Rho saves it.
// Owner: config load
#[test]
fn the_removed_forges_table_is_named_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let forges = "[forges.\"ghe.example.com\"]\ngh = \"gh\"\n\n[forges.\"git.example.com\"]\ncommand = [\"gitea\"]\n";
    std::fs::write(&path, forges).unwrap();

    let (config, warnings) = resolve(&ConfigDocument::read(&path).unwrap()).unwrap();
    assert_eq!(warnings, [ConfigWarning::RemovedForges]);

    config.save(Some(path.clone())).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains(forges));
}

// Covers: `[browser]` refuses an idle limit of zero, which would close the
// browser between every two calls, and a relative executable, which the
// daemon would resolve against another directory than the CLI.
// Owner: config load
#[test]
fn browser_rejects_a_zero_idle_limit_and_a_relative_executable() {
    for (line, expected) in [
        (
            r#"unload_idle_after = "0s""#,
            "must be greater than zero (line 2, column 21)",
        ),
        (
            r#"unload_idle_after = "soon""#,
            "must be a duration such as \"5m\" (line 2, column 21)",
        ),
        (
            r#"unload_idle_after = "5""#,
            "must be a duration such as \"5m\" (line 2, column 21)",
        ),
        (
            r#"executable = "chrome/chrome""#,
            "must be an absolute path (line 2, column 14)",
        ),
    ] {
        assert_eq!(
            load_error(&format!("[browser]\n{line}\n")),
            format!("`browser`: {expected}"),
            "{line}"
        );
    }
}

// Covers: forms with fallback answers expire by default, after the measured
// default or the user's override, and `timeout_seconds = 0` turns expiry off.
// Owner: config load
#[test]
fn questionnaire_expiry_is_on_by_default_and_zero_turns_it_off() {
    for (text, expected) in [
        ("", Some(Duration::from_secs(300))),
        (
            "[questionnaire]\ntimeout_seconds = 30\n",
            Some(Duration::from_secs(30)),
        ),
        ("[questionnaire]\ntimeout_seconds = 0\n", None),
    ] {
        let (config, _) = parse_settings(text).unwrap();
        assert_eq!(config.questionnaire.expiry.duration(), expected, "{text:?}");
    }
}

// Covers: reading a missing file is the defaults and never creates it.
// Owner: config load
#[test]
fn loading_a_missing_file_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    Config::load(Some(path.clone())).unwrap();
    assert!(!path.exists());
}

// Covers: Rho-only keys under a delegating entry are reported and dropped, not
// silently kept where nothing would ever read them.
// Owner: config load
#[test]
fn a_claude_cli_internal_agent_drops_rho_provider_and_auth() {
    let (config, warnings) = parse_settings(
        r#"
[internal_agents.advisor]
runtime = "claude-cli"
model = "opus"
provider = "anthropic"
auth = "anthropic-api-key"
"#,
    )
    .unwrap();

    assert_eq!(
        config
            .internal_agent_model(crate::config::agent_keys::ADVISOR_AGENT_ID)
            .map(|selection| selection.target.clone()),
        Some(crate::config::InternalAgentTarget::ClaudeCli {
            model: Some("opus".into())
        })
    );
    assert_eq!(
        warnings,
        vec![
            ConfigWarning::Normalized {
                key: "internal_agents.provider",
                from: "for agent 'advisor'".into(),
                to: "no value; [internal_agents.advisor] runtime claude-cli has no Rho provider or auth".into(),
            },
            ConfigWarning::Normalized {
                key: "internal_agents.auth",
                from: "for agent 'advisor'".into(),
                to: "no value; [internal_agents.advisor] runtime claude-cli has no Rho provider or auth".into(),
            },
        ]
    );
}

// Covers: nothing fills in a conversation model nobody chose. A `[model]`
// table naming one of provider and model leaves it unset and loads; an
// `@alias` naming a provider chooses one. While it is unset, an internal
// agent entry that would fill in from it has no model, with a warning that
// says so, and one that names its own, through an alias too, keeps it.
// Owner: config load
#[test]
fn a_conversation_model_nobody_chose_stays_unset() {
    const ALIASES: &str = "[model.aliases]\ndeep = \"anthropic/claude-opus-4-8\"\n";
    let loaded = |text: &str| {
        let (config, warnings) = parse_settings(&format!("{text}\n{ALIASES}")).unwrap();
        let chosen = config
            .conversation_model
            .as_ref()
            .map(|chosen| format!("{}/{}", chosen.provider, chosen.model));
        let agents = config.internal_agents.keys().cloned().collect::<Vec<_>>();
        let waiting = warnings
            .iter()
            .map(|warning| match warning {
                ConfigWarning::Normalized { from, .. } => from.clone(),
                other => panic!("unexpected warning {other:?}"),
            })
            .collect::<Vec<_>>();
        (chosen, agents, waiting)
    };
    let anthropic = Some("anthropic/claude-opus-4-8".to_owned());
    let agents = "[internal_agents.advisor]\nreasoning = \"high\"\n\n\
        [internal_agents.compaction]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\n\n\
        [internal_agents.session-title]\nmodel = \"@deep\"\n";
    assert_eq!(
        [
            loaded(""),
            loaded("[model]\nprovider = \"anthropic\"\n"),
            loaded("[model]\nmodel = \"gpt-5.5\"\n"),
            loaded("[model]\nmodel = \"@deep\"\n"),
            loaded(agents),
        ],
        [
            (None, vec![], vec![]),
            (None, vec![], vec![]),
            (None, vec![], vec![]),
            (anthropic, vec![], vec![]),
            (
                None,
                vec!["compaction".into(), "session-title".into()],
                vec!["for agent 'advisor'".into()],
            ),
        ]
    );
}

// Covers: an internal agent entry waiting for a conversation model
// outlasts a write to another entry, so setting up a model later fills it
// in rather than finding it gone.
// Owner: config save
#[test]
fn a_write_keeps_an_entry_waiting_for_a_conversation_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[internal_agents.advisor]\nreasoning = \"high\"\n\n\
         [internal_agents.compaction]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\nauth = \"api-key\"\n",
    )
    .unwrap();

    Config::edit(&path, |config| {
        config.internal_agents.remove("compaction");
    })
    .unwrap();
    Config::edit(&path, |config| {
        config.set_conversation_model(
            "anthropic".into(),
            "claude-opus-4-8".into(),
            "anthropic-api-key".into(),
            crate::config::AuthOrigin::Inferred,
        );
    })
    .unwrap();

    let config = Config::load(Some(path)).unwrap();
    let advisor = config.internal_agents["advisor"].expect_rho();
    assert_eq!(
        (
            config
                .internal_agents
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            (advisor.provider.as_str(), advisor.model.as_str()),
            config.internal_agents["advisor"].reasoning,
        ),
        (
            vec!["advisor"],
            ("anthropic", "claude-opus-4-8"),
            Some(ReasoningLevel::High),
        )
    );
}

// Covers: only agents declared as delegating may delegate, so a hand-edited
// runtime key on a structured internal agent falls back to the conversation
// selection rather than keeping the rejected runtime's model name.
// Owner: config load
#[test]
fn internal_agents_that_cannot_delegate_fall_back_to_the_rho_runtime() {
    let (config, warnings) = parse_settings(
        r#"
[model]
provider = "openai"
model = "gpt-5.5"

[internal_agents.compaction]
runtime = "claude-cli"
model = "opus"
"#,
    )
    .unwrap();

    assert_eq!(
        conversation_triple(&config, "compaction"),
        (
            config.expect_conversation_model().provider.clone(),
            config.expect_conversation_model().model.clone(),
            config.expect_conversation_model().auth.clone()
        )
    );
    assert_eq!(
        warnings,
        vec![ConfigWarning::Normalized {
            key: "internal_agents.runtime",
            from: "for agent 'compaction'".into(),
            to: "\"rho\" with the conversation selection; agent 'compaction' cannot delegate"
                .into(),
        }]
    );
}

// Covers: an unusable runtime value must not fail the whole config load, and it
// takes the entry's provider, model, and auth with it. Keeping only some of
// them would route a conversation model through the entry's credentials.
// Owner: config load
#[test]
fn an_unknown_internal_agent_runtime_falls_back_with_a_warning() {
    let (config, warnings) = parse_settings(
        r#"
[model]
provider = "anthropic"
model = "claude-sonnet-4-5"
auth = "anthropic-api-key"

[internal_agents.advisor]
runtime = "codex"
model = "codex-mini"
provider = "openai"
auth = "api-key"
"#,
    )
    .unwrap();

    assert_eq!(
        conversation_triple(&config, crate::config::agent_keys::ADVISOR_AGENT_ID),
        (
            "anthropic".to_string(),
            "claude-sonnet-4-5".to_string(),
            "anthropic-api-key".to_string()
        )
    );
    assert_eq!(
        warnings,
        vec![ConfigWarning::Normalized {
            key: "internal_agents.runtime",
            from: "for agent 'advisor'".into(),
            to: "\"rho\" with the conversation selection".into(),
        }]
    );
}

/// The stored Rho provider, model, and auth for one internal agent.
fn conversation_triple(config: &Config, id: &str) -> (String, String, String) {
    let selection = config.internal_agent_model(id).unwrap().expect_rho();
    (
        selection.provider.clone(),
        selection.model.clone(),
        selection.auth.clone(),
    )
}

// Covers: a catalog (plugin) agent's entry replaces the model its file names,
// so an entry missing provider or model (a bare-model alias names no
// provider; a provider-qualified one names both), or naming another runtime,
// is dropped with a warning instead of silently pinning the conversation model;
// internal agents keep filling the gap from the conversation model.
// Owner: config load
#[test]
fn catalog_agent_entries_without_a_model_are_dropped_with_a_warning() {
    let (config, warnings) = parse_settings(
        r#"
[model]
provider = "openai"
model = "gpt-5.5"

[internal_agents.plugin-reviewer]
reasoning = "high"

[internal_agents.plugin-auditor]
runtime = "claude-cli"
model = "opus"

[internal_agents.plugin-fast]
model = "@fast"

[internal_agents.plugin-deep]
model = "@deep"

[model.aliases]
deep = "anthropic/claude-opus-4-8"
fast = "gpt-5.5-mini"

[internal_agents.compaction]
reasoning = "high"
"#,
    )
    .unwrap();

    assert_eq!(
        (
            config.internal_agent_model("plugin-reviewer"),
            config.internal_agent_model("plugin-auditor"),
            config.internal_agent_model("plugin-fast"),
            config
                .internal_agent_model("plugin-deep")
                .and_then(crate::config::InternalAgentModelConfig::rho)
                .map(|rho| (rho.provider.as_str(), rho.model.as_str())),
            conversation_triple(&config, "compaction"),
        ),
        (
            None,
            None,
            None,
            Some(("anthropic", "claude-opus-4-8")),
            (
                config.expect_conversation_model().provider.clone(),
                config.expect_conversation_model().model.clone(),
                config.expect_conversation_model().auth.clone()
            )
        )
    );
    assert_eq!(
        warnings,
        ["plugin-auditor", "plugin-fast", "plugin-reviewer"]
            .map(|id| ConfigWarning::Normalized {
                key: "internal_agents",
                from: format!("for agent '{id}'"),
                to: "no override; a catalog agent's entry must name a Rho provider and model"
                    .into(),
            })
            .to_vec()
    );
}

// Covers: a `goal-judge` table left from before `/goal` was removed, empty as
// the old full example had it or filled in, loads without an entry and
// without the catalog-agent warning. Owner: config load
#[test]
fn a_leftover_goal_judge_table_is_dropped_quietly() {
    for table in [
        "[internal_agents.goal-judge]\n",
        "[internal_agents.goal-judge]\nprovider = \"openai\"\nmodel = \"gpt-5.5\"\n",
    ] {
        let (config, warnings) = parse_settings(table).unwrap();

        assert_eq!(
            (config.internal_agent_model("goal-judge"), warnings),
            (None, Vec::new()),
            "{table}"
        );
    }
}

// Covers: a custom host configured before Rho shipped a built-in of the same
// name (OpenCode Zen as `opencode`) loads with a warning when it points at the
// built-in's API base, and fails loudly for any other base
// Owner: config load
#[test]
fn custom_provider_shadowed_by_a_builtin_is_skipped_with_a_warning() {
    let _lock = rho_providers::provider::custom_provider_registry_test_lock();
    let (config, warnings) = parse_settings(
        r#"
[providers.custom.opencode]
base_url = "https://opencode.ai/zen/v1/"

[providers.custom.composer]
base_url = "http://127.0.0.1:8787/v1"
"#,
    )
    .unwrap();

    assert_eq!(
        config.providers.custom.keys().collect::<Vec<_>>(),
        ["composer"]
    );
    assert_eq!(
        warnings,
        vec![ConfigWarning::ShadowedCustomProvider {
            name: "opencode".into()
        }]
    );

    // Another gateway must not hand its stored key to opencode.ai, and the Go
    // route on the same host must not silently become Zen billing.
    for base_url in [
        "https://private-gateway.example/v1",
        "https://opencode.ai/inference/go/v1",
    ] {
        assert!(
            parse_settings(&format!(
                "[providers.custom.opencode]\nbase_url = \"{base_url}\"\n"
            ))
            .is_err(),
            "{base_url}"
        );
    }
}
