//! Explains every SQL literal in `rho` and `rho-providers` on the stores' real
//! schemas. A query must not read a whole table, sort, or build an index for
//! itself. `EXCEPTIONS` lists the ones that may.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use regex::Regex;
use rusqlite::{config::DbConfig, Connection, Row};

use rho_providers::model::{models_dev, provider_models};

use crate::{drafts::DraftStore, prompt_history::PromptHistoryStore, usage::SqliteUsageRecorder};

/// `statement | refused plan steps | what bounds the cost, or why it is rare`,
/// the first two as regexes. A step starts with the statistics it needs:
/// `none`, `skewed` (millions of rows) or `stale` (from a nearly empty store).
const EXCEPTIONS: &str = r"
from cursor|from search_journal_identity | SCAN (cursor|search_journal_identity) | one row
from (main\.)?pending | SCAN (main\.)?pending | holds only transcripts whose last read failed
prompt_entries | SCAN prompt_entries | trimmed to the history limit
from model_metadata\)|cliproxyapi_model_sources|provider_model | SCAN|ORDER BY | bounded by the model catalog
from sqlite_schema | SCAN (object|col) | reads the schema
^update sessions set file_size = null$ | SCAN sessions | once, when a new schema version opens the index
^select workspace_key, id, cwd, path, file_size, .* from sessions$ | SCAN sessions | KNOWN PROBLEM: each page of a list of all sessions reads every session
^select id, path, .* as rn from sessions \) | SCAN sessions|ORDER BY | KNOWN PROBLEM: as above, and sorts them
^select (id, )?path, .* as rn from sessions where (id >=|parent_workspace_key =) | ORDER BY | only the sessions one id prefix or one parent names
^select (path from main\.files|coalesce\(sum\(omitted\),0\) from files|key from files where id=\?1 order by key limit 1)$ | SCAN (main\.)?files|ORDER BY | KNOWN PROBLEM: each search reads a short row per session
^(with matches as|select count\(distinct e\.session\) from evidence_fts) .*evidence_fts match \?1 | TEMP B-TREE|AUTOMATIC|SCAN [lmr]$ | ranks only the messages that match
^SELECT (DISTINCT )?provider, model.* FROM usage_events WHERE session_id = \?1 OR | (skewed|stale): SCAN usage_events | KNOWN PROBLEM: with some statistics, reads the whole ledger at each model step
^SELECT DISTINCT provider, model FROM usage_events WHERE session_id = \?1 OR | FOR DISTINCT | only the models one session used
^SELECT DISTINCT provider, model FROM usage_events ORDER BY provider, model$ | SCAN usage_events|FOR DISTINCT | a person opens /spend or the usage page
^SELECT provider, model, input_tokens, .*, cost_usd_micros( , occurred_at_ms, purpose)? FROM usage_events$ | SCAN usage_events | as above
^SELECT provider, .* WHERE occurred_at_ms >= \?1 AND occurred_at_ms < \?2 ORDER BY workspace_path, session_id$ | ORDER BY | a person opens the usage page
^SELECT run_id, path FROM runs WHERE workspace_key = \?1 ORDER BY created_at DESC$ | ORDER BY | a person opens the attach picker
^(insert into|update) sessions|^select path from search_changes where seq | stale: SCAN search_changes | needs ANALYZE on a nearly empty store
from sessions where (id >=|parent_workspace_key =)|^SELECT run_id, path FROM runs|^SELECT slot, message, attachments FROM drafts | stale: SCAN | as above
^select e\.(rowid|anchor),e\.role|^(with matches as|select count\(distinct e\.session\)) | stale: SCAN | as above
^SELECT provider, .* WHERE occurred_at_ms >= \?1 AND occurred_at_ms < \?2 | stale: SCAN | KNOWN PROBLEM: with statistics, the usage page can read the whole ledger
";

/// Text a `{placeholder}` may stand for, besides a `const` or `let` of its name
/// and the clauses found in the sources.
/// The schema name keeps a table from being read as an alias.
const FILL: [&str; 5] = [
    "",
    "main.drafts",
    "main.draft_attachments",
    "main.files",
    "main.pending",
];

// Covers: a query that slows down as a home's history grows, and a new
// statement this test cannot read
// Owner: SQLite stores
#[test]
fn every_statement_uses_an_index() {
    let sources = sources();
    let find = |pattern: &str| -> Vec<String> {
        let pattern = Regex::new(pattern).unwrap();
        let found = pattern.captures_iter(&sources);
        found.map(|found| collapse(&found[1])).collect()
    };
    let statements = find(concat!(
        r#"(?i)"\s*((?:\{\w*\}\s*)?(?:select\s[^"]*from|insert [^"]*into|replace into|"#,
        r#"update\s+(?:or \w+ )?\S+\s+set|delete from|with \w[^"]* as)\s[^"]*)""#
    ));
    let mut clauses = find(concat!(
        r#""\s*((?:where|WHERE|group by|GROUP BY|order by|ORDER BY) [^"]*"#,
        r#"|[^"]*=\s?\?\d[^"]*)""#
    ));
    clauses.retain(|clause| !statements.contains(clause));

    // Each statement with every text its placeholders may have, and its parts.
    let placeholder = Regex::new(r"\{(\w*)\}").unwrap();
    let named = Regex::new(r#"(?:const|let) (\w+)(?:: &str)?\s*=\s*"([^"]*)""#).unwrap();
    let named: Vec<_> = named.captures_iter(&sources).collect();
    let mut open: Vec<_> = statements
        .iter()
        .map(|sql| (sql.clone(), vec![sql.clone()]))
        .collect();
    let mut filled = Vec::new();
    while let Some((sql, parts)) = open.pop() {
        let Some(name) = placeholder.captures(&sql) else {
            filled.push((collapse(&sql), parts));
            continue;
        };
        let of_name = named.iter().filter(|text| text[1] == name[1]);
        let mut texts: Vec<_> = of_name.map(|text| collapse(&text[2])).collect();
        if texts.is_empty() {
            texts = clauses.clone();
            texts.extend(FILL.map(str::to_owned));
        }
        for text in texts {
            let sql = sql.replacen(&name[0], &format!(" {text} "), 1);
            open.push((sql, [parts.as_slice(), &[text]].concat()));
        }
    }

    let regex = |text: &str| Regex::new(&format!("(?i){text}")).unwrap();
    let exceptions: Vec<Vec<_>> = EXCEPTIONS
        .trim()
        .lines()
        .map(|line| line.split(" | ").take(2).map(regex).collect())
        .collect();
    let refused = regex("SCAN|TEMP B-TREE|AUTOMATIC");
    // Rows a CTE or subquery made, a full-text match, and ties in an index's order.
    let fine =
        regex(r"SCAN (\(|CONSTANT|matches|ranked|json_each|pragma_)|INDEX \d+:\S*[M=]|FOR LAST");
    let home = tempfile::tempdir().unwrap();
    // Only a download creates this table.
    let downloaded = &find(r#""(create table [^"]*cliproxyapi[^"]*)""#)[0];
    let stores = create_stores(home.path(), downloaded);
    let (mut wrong, mut read, mut used) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let (mut plans, mut moved) = (BTreeMap::new(), BTreeSet::new());
    for (statistics, rows) in [("none", 0), ("skewed", 5_000_000), ("stale", 2)] {
        let stores = stores.each_ref().map(|path| with_statistics(path, rows));
        let mut counts = stores.each_ref().map(|_| 0);
        for (sql, parts) in &filled {
            let mut plan_in = stores.iter().map(|store| plan(store, sql)).enumerate();
            let Some((store, Ok(plan))) = plan_in.find(|(_, plan)| plan.is_ok()) else {
                continue;
            };
            counts[store] += 1;
            read.extend(parts);
            if *plans.entry(sql).or_insert_with(|| plan.clone()) != plan {
                moved.insert(statistics);
            }
            for step in plan
                .iter()
                .filter(|step| refused.is_match(step) && !fine.is_match(step))
            {
                let step = format!("{statistics}: {step}");
                let allows = |of: &Vec<Regex>| of[0].is_match(sql) && of[1].is_match(&step);
                if let Some(exception) = exceptions.iter().position(allows) {
                    used.insert(exception);
                } else {
                    wrong.insert(format!("needs an index or an exception: {step}\n    {sql}"));
                }
            }
        }
        println!("{statistics}: {counts:?} statements");
        assert!(!counts.contains(&0), "a store has no statements");
    }
    assert_eq!(moved.len(), 2, "statistics must change a plan: {moved:?}");
    for sql in statements
        .iter()
        .chain(&clauses)
        .filter(|sql| !read.contains(sql))
    {
        wrong.insert(format!(
            "no store can explain this, add its missing text to FILL:\n    {sql}"
        ));
    }
    for (index, line) in EXCEPTIONS.trim().lines().enumerate() {
        if !used.contains(&index) {
            wrong.insert(format!(
                "no plan needs this exception, remove it:\n    {line}"
            ));
        }
    }
    let wrong: Vec<_> = wrong.into_iter().collect();
    assert!(wrong.is_empty(), "\n  {}", wrong.join("\n  "));
}

/// The text on one line, without SQL comments and line continuations.
fn collapse(text: &str) -> String {
    let lines = text.lines().map(|line| line.split("--").next().unwrap());
    let words = lines.flat_map(str::split_whitespace);
    let words: Vec<_> = words.filter(|word| *word != "\\").collect();
    words.join(" ")
}

fn sources() -> String {
    let rho = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut open = vec![rho.join("src"), rho.join("../rho-providers/src")];
    let mut text = String::new();
    while let Some(path) = open.pop() {
        let name = path.to_string_lossy();
        if path.is_dir() {
            let entries = fs::read_dir(path).unwrap();
            open.extend(entries.map(|entry| entry.unwrap().path()));
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            text += &fs::read_to_string(path).unwrap();
        }
    }
    text
}

fn create_stores(home: &Path, downloaded: &str) -> [PathBuf; 8] {
    let at = |name: &str| home.join(name);
    DraftStore::open(at("drafts")).unwrap();
    PromptHistoryStore::open_path(at("history")).unwrap();
    SqliteUsageRecorder::new(at("usage")).unwrap();
    crate::session::Session::create_in_root(home, home).unwrap();
    drop(crate::session::search_index::open(home).unwrap());
    fs::create_dir(at("runs")).unwrap();
    drop(crate::subagent::RunIndexCleanup::open(&at("runs")).unwrap());
    provider_models::with_provider_models_cache_dir_for_tests(home.into(), || {
        provider_models::cached_provider_model("", "")
    });
    models_dev::with_models_dev_cache_dir_for_tests(home.into(), || {
        models_dev::cached_model_metadata("", "")
    });
    let models = "models.dev/models-dev-metadata.sqlite3";
    let db = Connection::open(at(models)).unwrap();
    db.execute_batch(downloaded).unwrap();
    let (sessions, search, runs) = ("index.sqlite3", "search.sqlite3", "runs/index.sqlite3");
    let providers = "provider-models.sqlite3";
    [
        "drafts", "history", "usage", sessions, search, runs, providers, models,
    ]
    .map(at)
}

/// Opens a store as `ANALYZE` leaves it when each table holds `rows` rows and
/// each column of an index halves them. SQLite reads statistics when it opens.
fn with_statistics(path: &Path, rows: i64) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch("analyze; delete from sqlite_stat1; delete from sqlite_stat4")
        .unwrap();
    let write = "insert into sqlite_stat1
        select tables.name, indexes.name, ?1 || ' ' || group_concat(
            iif(indexes.\"unique\" and columns.seqno = (select max(seqno) from pragma_index_info(indexes.name)),
                1, max(1, ?1 >> (columns.seqno + 1))), ' ' order by columns.seqno)
        from sqlite_schema tables, pragma_index_list(tables.name) indexes, pragma_index_info(indexes.name) columns
        where tables.type = 'table' and ?1 > 0 group by tables.name, indexes.name";
    db.execute(write, [rows]).unwrap();
    drop(db);
    let db = Connection::open(path).unwrap();
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRIGGER_EQP, true)
        .unwrap();
    db
}

fn plan(db: &Connection, sql: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = db.prepare(&format!("explain query plan {sql}"))?;
    // The header row of a trigger has no text.
    let step = |row: &Row| Ok(row.get::<_, Option<String>>(3)?.unwrap_or_default());
    statement.raw_query().mapped(step).collect()
}
