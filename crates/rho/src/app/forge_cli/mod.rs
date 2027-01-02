//! `rho forge check`: runs an adapter as the daemon would and holds each
//! answer against the format, for the person who writes it. It asks what the
//! daemon asks, apart from `act`, which would change the pull request.

mod format;

use std::{collections::BTreeMap, fmt, path::Path, sync::Arc, time::Instant};

use anyhow::{anyhow, bail, Context as _};
use rho_protocol::{
    forge_adapter::{
        read_branch, read_description, read_detail, read_diff, read_resolved, read_status,
        read_summary, ActionKind, AnswerError, BranchRequest, Check as CheckAnswer, CheckStatus,
        CommitId, HostRequest, OptionalVerb, OrLater, PullRequestRequest, Repo, ResolveRequest,
        Rollup, Summary,
    },
    methods::{PullRequestActionKind, FORGE_DIFF_MAX_BYTES},
};
use serde::Serialize;
use serde_json::Value;

use self::format::{Findings, Format};
use crate::cli::ForgeCommand;
use rho_host_process::user_login::UserLogin;
use rho_other_agents::control_chars::{escape_controls, LineBreaks};
use rho_pull_requests::{
    script::{
        answer::{self, About, Offers},
        call::{Ready, Source, Verb},
        host::HostScript,
        too_long, web_host, Links,
    },
    url_on_adapter, ForgeRegistry, PrId,
};
use rho_pull_requests::{AdapterConfig, ForgeConfig, ForgeHost, ForgesConfig};
use rho_sessions::app::read_config_file;
use rho_sessions::app::shutdown_signal::{ShutdownSignals, TerminalClosed};

/// A branch no repository has, whose lookup must answer `null`.
const NO_BRANCH: &str = "rho-forge-check/no-such-branch";

/// A commit no repository has, git's null id, whose lookup must answer
/// `null`.
const NO_COMMIT: &str = "0000000000000000000000000000000000000000";

pub(super) async fn run(command: &ForgeCommand) -> anyhow::Result<()> {
    let ForgeCommand::Check {
        pull_request,
        host,
        env,
        command,
    } = command;
    let host = match host {
        Some(host) => host.to_ascii_lowercase(),
        None => web_host(pull_request).ok_or_else(|| {
            anyhow!("{pull_request} is not a URL, so it doesn't say which host the adapter is for; name it with --host")
        })?,
    };
    let forges = read_config_file()
        .context("could not read config.toml")?
        .forges;
    let login = Arc::new(UserLogin::of_this_account(
        rho_sessions::caller_context::SESSION_NAMES,
    ));
    let rho_home = rho_other_agents::paths::rho_dir()?;
    let others = other_hosts(&host, forges.clone(), &rho_home, &login).await?;
    let source = match command.as_slice() {
        [file] if file.ends_with(".star") => Source::script(script(file, &host)?, login),
        _ => {
            let mut variables = configured_variables(&forges, &host);
            for variable in env {
                let (name, source) = variable.split_once('=').unwrap_or((variable, variable));
                variables.insert(name.to_owned(), source.to_owned());
            }
            let config =
                AdapterConfig::new(command.clone(), variables).map_err(anyhow::Error::msg)?;
            let entry_host = ForgeHost::try_from(host.clone()).map_err(anyhow::Error::msg)?;
            let entry = ForgeConfig::Adapter(config.clone());
            entry.may_serve(&entry_host).map_err(anyhow::Error::msg)?;
            Source::program(host, config, login)
        }
    };
    // The adapter has a session of its own, which none of these reach:
    // dropping the check kills it.
    let (mut stops, mut closed) = (ShutdownSignals::install()?, TerminalClosed::install()?);
    let report = tokio::select! {
        report = check(&source, pull_request, &others) => report,
        signal = stops.recv() => bail!("interrupted by {}", signal?),
        () = closed.recv() => bail!("the terminal closed"),
    };
    print!("{}", escape_controls(&report.to_string(), LineBreaks::Keep));
    match report.wrong() {
        0 => Ok(()),
        1 => bail!("the adapter has 1 problem"),
        wrong => bail!("the adapter has {wrong} problems"),
    }
}

/// The hosts another forge than the one of `host` serves, as the daemon has
/// them with `forges` and the extensions that are on in `rho_home`.
async fn other_hosts(
    host: &str,
    forges: ForgesConfig,
    rho_home: &Path,
    login: &Arc<UserLogin>,
) -> anyhow::Result<Vec<String>> {
    let scripts = rho_sessions::extensions::host_scripts(rho_home)
        .context("could not read the Git host extensions")?;
    let trusted = ForgeRegistry::for_daemon(Arc::clone(login))
        .following(Box::new(move || {
            Box::pin(std::future::ready(forges.clone()))
        }))
        .with_scripts(Box::new(move || {
            Box::pin(std::future::ready(scripts.clone()))
        }))
        .trusted()
        .await;
    Ok(trusted
        .into_iter()
        .map(|served| served.host)
        .filter(|named| named != host)
        .collect())
}

/// What the script `file` says of `host`.
fn script(file: &str, host: &str) -> anyhow::Result<Arc<HostScript>> {
    let scripts = rho_sessions::extensions::host_script(file.as_ref())
        .with_context(|| format!("could not read {file}"))?;
    scripts
        .into_iter()
        .find(|script| script.host == host)
        .ok_or_else(|| anyhow!("{file} does not list {host} in git_hosts"))
}

/// The variables the entry of `host` in config.toml gives its adapter.
fn configured_variables(forges: &ForgesConfig, host: &str) -> BTreeMap<String, String> {
    match forges.iter().find(|(named, _)| *named == host) {
        Some((_, ForgeConfig::Adapter(adapter))) => adapter.env_from_env.clone(),
        Some((_, ForgeConfig::Gh(_))) | None => BTreeMap::new(),
    }
}

/// What a check found, call by call.
#[derive(Debug, Default)]
struct Report {
    calls: Vec<Call>,
    /// Whether it can do anything, which was not tried.
    acts: bool,
    /// Whether it answers `resolve`, and doesn't claim what was given.
    unresolved: bool,
}

/// What one call of the adapter showed.
#[derive(Debug, PartialEq, Eq)]
struct Call {
    /// The verb, and what it was asked for when that isn't the pull request.
    name: String,
    /// What it said, when it said it right.
    said: String,
    findings: Findings,
}

impl Report {
    fn wrong(&self) -> usize {
        self.calls
            .iter()
            .map(|call| call.findings.wrong.len())
            .sum()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for Call {
            name,
            said,
            findings: Findings { wrong, ignored },
        } in &self.calls
        {
            let verdict = if wrong.is_empty() { "ok   " } else { "wrong" };
            writeln!(formatter, "{verdict}  {name}: {said}")?;
            for wrong in wrong {
                writeln!(formatter, "       {wrong}")?;
            }
            for ignored in ignored {
                writeln!(formatter, "       warning: {ignored}")?;
            }
        }
        if self.unresolved {
            writeln!(
                formatter,
                "resolve was not run: the adapter doesn't claim the pull request as you gave it."
            )?;
        }
        if self.acts {
            writeln!(
                formatter,
                "act was not run: it would change the pull request."
            )?;
        }
        Ok(())
    }
}

/// Runs what `adapter` says it answers against the pull request the person
/// gave as `reference`. `others` are the hosts another forge serves, whose
/// links the daemon never asks this adapter about.
async fn check(adapter: &Source, reference: &str, others: &[String]) -> Report {
    let mut report = Report::default();
    let ready = match adapter.ready().await {
        Ok(ready) => ready,
        Err(failed) => {
            report.calls.push(Call {
                name: "program".to_owned(),
                said: adapter.named().to_string(),
                findings: wrong(failed.message),
            });
            return report;
        }
    };
    let check = Check {
        ready,
        host: adapter.host(),
        others,
        format: Format::new(),
    };
    check.run(reference, &mut report).await;
    report
}

struct Check<'a> {
    ready: Ready<'a>,
    host: &'a str,
    others: &'a [String],
    format: Format,
}

impl Check<'_> {
    async fn run(&self, reference: &str, report: &mut Report) {
        let Some(offers) = self.describe(report).await else {
            return;
        };
        report.acts = !offers.actions.is_empty();
        if offers.status {
            self.status(report).await;
        }
        let Some(pr) = &self.pull_request(reference, &offers, report).await else {
            return;
        };
        let summary = self.summary(pr, &offers, report).await;
        let head = if offers.detail {
            self.detail(pr, &offers, summary.as_ref(), report).await
        } else {
            None
        };
        if offers.diff {
            self.diff(pr, summary.as_ref(), report).await;
        }
        self.branch(pr, NO_BRANCH, &offers, report).await;
        if let Some(head) = head {
            self.branch(pr, &head, &offers, report).await;
        }
        if offers.by_commit {
            let no_commit = CommitId::try_from(NO_COMMIT.to_owned()).ok();
            let head = summary.and_then(|summary| summary.head_oid);
            for commit in [no_commit, head].iter().flatten() {
                self.detached(pr, commit, &offers, report).await;
            }
        }
    }

    /// The pull request `reference` names, as the daemon reads it: by the
    /// adapter's `resolve` when it claims it, and else by rho's own forms.
    async fn pull_request(
        &self,
        reference: &str,
        offers: &Offers,
        report: &mut Report,
    ) -> Option<PrId> {
        let reference = reference.trim();
        let elsewhere = web_host(reference).filter(|host| self.others.contains(host));
        if let Some(host) = elsewhere {
            report.calls.push(Call {
                name: "pull request".to_owned(),
                said: reference.to_owned(),
                findings: wrong(format!(
                    "{host} is already handled by another forge, so rho never passes links there to this adapter"
                )),
            });
            return None;
        }
        if !offers.links.claims(reference) {
            report.unresolved = offers.links != Links::default();
            let named = url_on_adapter(reference).filter(|named| named.pr.repo.host == self.host);
            if named.is_none() {
                report.calls.push(Call {
                    name: "pull request".to_owned(),
                    said: reference.to_owned(),
                    findings: wrong(format!(
                        "not a URL on {} ending in /pull/12, /pulls/12, /merge_requests/12 or /pull-requests/12, and neither `link_hosts` nor `reference_pattern` matches it, so rho would not call this adapter's `resolve`",
                        self.host
                    )),
                });
            }
            return named.map(|named| named.pr);
        }
        if let Some(why) = too_long(reference) {
            report.calls.push(Call {
                name: "pull request".to_owned(),
                said: String::new(),
                findings: wrong(why),
            });
            return None;
        }
        let request = ResolveRequest::new(self.host, reference);
        let (mut call, answer) = self.ask(Verb::Resolve, &request, read_resolved).await;
        let pr = match answer {
            Some(Some(answer)) => answer::resolved(self.host, answer)
                .map_err(|why| call.findings.wrong.push(why))
                .ok(),
            Some(None) => {
                call.findings.wrong.push(
                    "it answered null for a reference that `link_hosts` or `reference_pattern` claims"
                        .to_owned(),
                );
                None
            }
            None => None,
        };
        if let Some(pr) = &pr {
            call.said = format!("names {pr}");
        }
        report.calls.push(call);
        pr
    }

    async fn describe(&self, report: &mut Report) -> Option<Offers> {
        let request = HostRequest::new(self.host);
        let (mut call, answer) = self.ask(Verb::Describe, &request, read_description).await;
        let offers = answer.and_then(|description| {
            let merges = description
                .actions
                .contains(&OrLater::Known(ActionKind::Merge));
            let detail = description
                .verbs
                .contains(&OrLater::Known(OptionalVerb::Detail));
            if merges && !detail {
                call.findings.wrong.push(
                    "`actions`: `merge` needs the verb `detail`, whose `merge_methods` rho offers"
                        .to_owned(),
                );
            }
            let resolves = description
                .verbs
                .contains(&OrLater::Known(OptionalVerb::Resolve));
            let claims =
                !description.link_hosts.is_empty() || description.reference_pattern.is_some();
            if claims && !resolves {
                call.findings.wrong.push(
                    "`link_hosts` and `reference_pattern` need the verb `resolve`, which reads what they claim"
                        .to_owned(),
                );
            }
            // No mistake in a script with several hosts, which share it.
            if resolves && !claims {
                call.findings.ignored.push(
                    "`resolve`: rho will never call it because neither `link_hosts` nor `reference_pattern` declares what it matches"
                        .to_owned(),
                );
            }
            for host in &description.link_hosts {
                if self.others.iter().any(|other| other == host.as_str()) {
                    call.findings.wrong.push(format!(
                        "`link_hosts`: {} has a forge of its own, so rho never asks `resolve` about a link there",
                        host.as_str()
                    ));
                }
            }
            Offers::try_from(description)
                .map_err(|why| call.findings.wrong.push(why))
                .ok()
        });
        if let Some(offers) = &offers {
            call.said = format!(
                "{}, run as {}",
                described(offers),
                self.ready.program.display()
            );
        }
        report.calls.push(call);
        offers
    }

    async fn status(&self, report: &mut Report) {
        let request = HostRequest::new(self.host);
        let (mut call, answer) = self.ask(Verb::Status, &request, read_status).await;
        if let Some(status) = answer {
            let logins: Vec<&str> = status
                .accounts
                .iter()
                .map(|account| account.login.as_str())
                .collect();
            call.said = if logins.is_empty() {
                "signed out".to_owned()
            } else {
                format!("signed in as {}", logins.join(", "))
            };
        }
        report.calls.push(call);
    }

    async fn summary(&self, pr: &PrId, offers: &Offers, report: &mut Report) -> Option<Summary> {
        let (mut call, answer) = self
            .ask(Verb::Summary, &self.request(pr), read_summary)
            .await;
        if let Some(answer) = &answer {
            self.judge(&mut call, About::This(pr), answer, offers);
        }
        report.calls.push(call);
        answer
    }

    /// Checks `detail`, and gives the pull request's branch when the detail
    /// names it.
    async fn detail(
        &self,
        pr: &PrId,
        offers: &Offers,
        summary: Option<&Summary>,
        report: &mut Report,
    ) -> Option<String> {
        let (mut call, answer) = self.ask(Verb::Detail, &self.request(pr), read_detail).await;
        let head = answer.and_then(|answer| {
            self.judge(
                &mut call,
                About::This(pr),
                &answer.summary,
                offers,
            );
            call.said = format!(
                "{}, {} checks, {} posts, {} threads",
                call.said,
                answer.checks.len(),
                answer.posts.len(),
                answer.threads.len()
            );
            let failed = |check: &CheckAnswer| {
                matches!(check.status, CheckStatus::Failed | CheckStatus::Cancelled)
            };
            if answer.summary.rollup == Some(Rollup::Failing)
                && !answer.checks.is_empty()
                && !answer.checks.iter().any(failed)
            {
                call.findings.ignored.push(
                    "`rollup` is `failing` and no check in `checks` failed, so rho adds a failed one called \"all checks\""
                        .to_owned(),
                );
            }
            if summary.is_some_and(|summary| *summary != answer.summary) {
                call.findings.ignored.push(
                    "its summary fields differ from what `summary` said, so rho may read it again and again"
                        .to_owned(),
                );
            }
            let comments = answer.threads.iter().flat_map(|thread| &thread.comments);
            let mut ids: Vec<&str> = answer
                .posts
                .iter()
                .chain(comments)
                .map(|post| post.id.as_str())
                .collect();
            let posts = ids.len();
            ids.sort_unstable();
            ids.dedup();
            if ids.len() < posts || ids.first() == Some(&"") {
                call.findings.wrong.push(
                    "`posts`, `threads`: two posts share an `id`, or one has none, so rho would miss news"
                        .to_owned(),
                );
            }
            answer.head
        });
        report.calls.push(call);
        head
    }

    async fn diff(&self, pr: &PrId, summary: Option<&Summary>, report: &mut Report) {
        let (mut call, answer) = self.ask(Verb::Diff, &self.request(pr), read_diff).await;
        if let Some(answer) = answer {
            match answer::diff(answer, FORGE_DIFF_MAX_BYTES) {
                Ok(changes) => {
                    call.said = format!(
                        "{} files changed, {} bytes of patch, {} files left out",
                        changes.files,
                        changes.cut.patch.len(),
                        changes.cut.left_out.len()
                    );
                    let head = summary.and_then(|summary| summary.head_oid.as_ref());
                    if head.is_some_and(|head| *head.as_str() != changes.head_oid) {
                        call.findings.ignored.push(
                            "`head_oid`: isn't the one `summary` gave; that is right only when someone pushed in between"
                                .to_owned(),
                        );
                    }
                }
                Err(why) => call.findings.wrong.push(why),
            }
        }
        report.calls.push(call);
    }

    async fn branch(&self, pr: &PrId, branch: &str, offers: &Offers, report: &mut Report) {
        let request = BranchRequest::new(self.host, repo(pr), branch);
        let (mut call, answer) = self.ask(Verb::Branch, &request, read_branch).await;
        call.name = format!("branch {branch}");
        match answer {
            None => {}
            Some(None) => {
                call.said = "no pull request".to_owned();
                if branch != NO_BRANCH {
                    call.findings.ignored.push(
                        "it finds none for the branch of the pull request you gave; that is right only when the branch is in another repository, such as a fork"
                            .to_owned(),
                    );
                }
            }
            Some(Some(answer)) => {
                self.judge(&mut call, About::AnyOn(self.host), &answer, offers);
                if branch == NO_BRANCH {
                    call.findings.wrong.push(
                        "no repository has this branch, so the answer must be `null`".to_owned(),
                    );
                }
            }
        }
        report.calls.push(call);
    }

    /// Checks `branch` by commit alone, as for a detached head at `commit`:
    /// no pull request for [`NO_COMMIT`], and `pr` for its head, `commit`.
    async fn detached(&self, pr: &PrId, commit: &CommitId, offers: &Offers, report: &mut Report) {
        let request = BranchRequest::detached(self.host, repo(pr), commit.clone());
        let (mut call, answer) = self.ask(Verb::Branch, &request, read_branch).await;
        let commit = commit.as_str();
        let none_has = commit == NO_COMMIT;
        call.name = format!("branch at commit {}", commit.get(..12).unwrap_or(commit));
        match answer {
            None => {}
            Some(None) => {
                call.said = "no pull request".to_owned();
                if !none_has {
                    call.findings.ignored.push(
                        "it finds none for the head commit of the pull request you gave, so a detached head at it shows none"
                            .to_owned(),
                    );
                }
            }
            Some(Some(answer)) => {
                self.judge(&mut call, About::AnyOn(self.host), &answer, offers);
                if none_has {
                    call.findings.wrong.push(
                        "no repository has this commit, so the answer must be `null`".to_owned(),
                    );
                }
            }
        }
        report.calls.push(call);
    }

    fn request(&self, pr: &PrId) -> PullRequestRequest {
        PullRequestRequest::new(self.host, repo(pr), pr.number)
    }

    /// Holds `answer` to the rules the daemon does.
    fn judge(&self, call: &mut Call, about: About<'_>, answer: &Summary, offers: &Offers) {
        match answer::summary(about, answer.clone(), offers) {
            Ok(summary) => {
                call.said = match answer.repos.len() {
                    0 => format!("{}, {}", summary.id, summary.state.word()),
                    repos => format!(
                        "{}, {}, in {repos} repositories",
                        summary.id,
                        summary.state.word()
                    ),
                };
            }
            Err(why) => call.findings.wrong.push(why),
        }
    }

    /// Runs `verb`, and reads what it printed with `read` when all of it
    /// matches the format.
    async fn ask<T>(
        &self,
        verb: Verb,
        request: &impl Serialize,
        read: fn(&[u8]) -> Result<T, AnswerError>,
    ) -> (Call, Option<T>) {
        let started = Instant::now();
        let answer = self.ready.answer(verb, request).await;
        let mut call = Call {
            name: verb.word().to_owned(),
            said: format!("answered in {} ms", started.elapsed().as_millis()),
            findings: Findings::default(),
        };
        let answer = match answer {
            Ok(answer) => answer,
            Err(failed) => {
                call.findings = wrong(failed.message);
                return (call, None);
            }
        };
        if let Ok(answer) = serde_json::from_slice::<Value>(&answer) {
            let definition = format!("{}_output", verb.word());
            call.findings = self.format.hold(&definition, &answer);
        }
        match read(&answer) {
            Ok(answer) => (call, Some(answer)),
            Err(error) => {
                if call.findings.wrong.is_empty() {
                    call.findings.wrong.push(error.to_string());
                }
                (call, None)
            }
        }
    }
}

fn repo(pr: &PrId) -> Repo {
    Repo::new(&pr.repo.owner, &pr.repo.name)
}

fn wrong(why: String) -> Findings {
    Findings {
        wrong: vec![why],
        ignored: Vec::new(),
    }
}

/// Such as `Gitea, optional verbs: detail, status, actions: comment, merge`,
/// and `, lookup: commit` for an adapter that goes by commit.
fn described(offers: &Offers) -> String {
    let resolve = offers.links != Links::default();
    let verbs = [
        (offers.detail, "detail"),
        (offers.diff, "diff"),
        (offers.status, "status"),
        (resolve, "resolve"),
    ];
    let verbs: Vec<&str> = verbs
        .into_iter()
        .filter_map(|(has, verb)| has.then_some(verb))
        .collect();
    let actions: Vec<&str> = offers
        .actions
        .iter()
        .map(|action| match action {
            PullRequestActionKind::Comment => "comment",
            PullRequestActionKind::Ready => "ready",
            PullRequestActionKind::Draft => "draft",
            PullRequestActionKind::Merge => "merge",
            PullRequestActionKind::Custom => "custom",
            _ => "act",
        })
        .collect();
    let or_none = |words: Vec<&str>| match words.is_empty() {
        true => "none".to_owned(),
        false => words.join(", "),
    };
    let lookup = if offers.by_commit {
        ", lookup: commit"
    } else {
        ""
    };
    format!(
        "{}, optional verbs: {}, actions: {}{lookup}",
        offers.name,
        or_none(verbs),
        or_none(actions)
    )
}

#[cfg(all(test, unix))]
#[path = "forge_cli_tests.rs"]
mod tests;
