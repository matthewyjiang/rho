//! `rho forge check`: runs an adapter as the daemon would and holds each
//! answer against the format, for the person who writes it. It asks what the
//! daemon asks, apart from `act`, which would change the pull request.

mod format;

use std::{collections::BTreeMap, fmt, sync::Arc, time::Instant};

use anyhow::{anyhow, bail, Context as _};
use rho_protocol::{
    forge_adapter::{
        read_branch, read_description, read_detail, read_resolved, read_status, read_summary,
        ActionKind, AnswerError, BranchRequest, Check as CheckAnswer, CheckStatus, HostRequest,
        OptionalVerb, OrLater, PullRequestRequest, Repo, ResolveRequest, Rollup, Summary,
    },
    methods::PullRequestActionKind,
};
use serde::Serialize;
use serde_json::Value;

use self::format::{Findings, Format};
use super::{
    pull_requests::{
        adapter::{
            answer::{self, About, Offers},
            run::{Adapter, Ready, Verb},
        },
        url_on_adapter, Named, PrId, RepoId,
    },
    read_config_file,
    shutdown_signal::{ShutdownSignals, TerminalClosed},
    user_login::UserLogin,
};
use crate::{
    cli::ForgeCommand,
    config::{AdapterConfig, ForgeConfig, ForgeHost},
    control_chars::{escape_controls, LineBreaks},
};

/// A branch no repository has, whose lookup must answer `null`.
const NO_BRANCH: &str = "rho-forge-check/no-such-branch";

pub(super) async fn run(command: &ForgeCommand) -> anyhow::Result<()> {
    let ForgeCommand::Check {
        pull_request,
        env,
        command,
    } = command;
    let named = url_on_adapter(pull_request);
    // A link only the adapter reads is checked on the link's own host.
    let host = match &named {
        Some(named) => named.pr.repo.host.clone(),
        None => link_host(pull_request).ok_or_else(|| {
            anyhow!("{pull_request} is not a pull request's URL; give one that ends in /pull/12, /pulls/12, /merge_requests/12 or /pull-requests/12, or a link the adapter's resolve reads")
        })?,
    };
    let adapter_host = host.clone();
    let host = &host;
    let mut variables = configured_variables(host)?;
    for variable in env {
        let (name, source) = variable.split_once('=').unwrap_or((variable, variable));
        variables.insert(name.to_owned(), source.to_owned());
    }
    let config = AdapterConfig::new(command.clone(), variables).map_err(anyhow::Error::msg)?;
    let host = ForgeHost::try_from(host.clone()).map_err(anyhow::Error::msg)?;
    let entry = ForgeConfig::Adapter(config.clone());
    entry.may_serve(&host).map_err(anyhow::Error::msg)?;

    let login = Arc::new(UserLogin::of_this_account());
    let adapter = Adapter::new(adapter_host, config, login);
    // The adapter has a session of its own, which none of these reach:
    // dropping the check kills it.
    let (mut stops, mut closed) = (ShutdownSignals::install()?, TerminalClosed::install()?);
    let report = tokio::select! {
        report = async {
            let named = match named {
                Some(named) => named,
                None => resolve_link(&adapter, pull_request).await?,
            };
            anyhow::Ok(check(&adapter, &named, pull_request).await)
        } => report?,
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

/// The variables the entry of `host` in config.toml gives its adapter.
fn configured_variables(host: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let config = read_config_file().context("could not read config.toml")?;
    let entry = config.forges.iter().find(|(named, _)| *named == host);
    Ok(match entry {
        Some((_, ForgeConfig::Adapter(adapter))) => adapter.env_from_env.clone(),
        Some((_, ForgeConfig::Gh(_))) | None => BTreeMap::new(),
    })
}

/// What a check found, call by call.
#[derive(Debug, Default)]
struct Report {
    calls: Vec<Call>,
    /// Whether it can do anything, which was not tried.
    acts: bool,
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
        if self.acts {
            writeln!(
                formatter,
                "act was not run: it would change the pull request."
            )?;
        }
        Ok(())
    }
}

/// The host of `link`, an `http` or `https` URL.
fn link_host(link: &str) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    matches!(url.scheme(), "http" | "https")
        .then(|| url.host_str().map(str::to_ascii_lowercase))
        .flatten()
}

/// The pull request `link` names, as the adapter's `resolve` reads it,
/// when its `link_hosts` claim it.
async fn resolve_link(adapter: &Adapter, link: &str) -> anyhow::Result<Named> {
    let ready = adapter
        .ready()
        .await
        .map_err(|failed| anyhow!(failed.message))?;
    let request = HostRequest::new(adapter.host());
    let description = ready
        .ask(Verb::Describe, "", &request, read_description)
        .await
        .map_err(|failed| anyhow!(failed.message))?;
    let offers = Offers::try_from(description).map_err(anyhow::Error::msg)?;
    if !offers.links.claims(link) {
        bail!("{link} is not a pull request's URL in rho's forms, and the adapter's link_hosts don't claim it");
    }
    let request = ResolveRequest::new(adapter.host(), link);
    let resolved = ready
        .ask(Verb::Resolve, "", &request, read_resolved)
        .await
        .map_err(|failed| anyhow!(failed.message))?;
    let Some(resolved) = resolved else {
        bail!("the adapter's resolve says {link} is none of its pull requests");
    };
    Ok(Named {
        pr: PrId {
            repo: RepoId {
                host: adapter.host().to_owned(),
                owner: resolved.repo.owner,
                name: resolved.repo.name,
            },
            number: resolved.number,
        },
        url: link.to_owned(),
    })
}

/// Runs what `adapter` says it answers against the pull request `named`,
/// which the person gave as `reference`.
async fn check(adapter: &Adapter, named: &Named, reference: &str) -> Report {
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
        repo: Repo::new(&named.pr.repo.owner, &named.pr.repo.name),
        named,
        reference,
        format: Format::new(),
    };
    check.run(&mut report).await;
    report
}

struct Check<'a> {
    ready: Ready<'a>,
    host: &'a str,
    repo: Repo,
    named: &'a Named,
    /// The pull request as the person gave it.
    reference: &'a str,
    format: Format,
}

impl Check<'_> {
    async fn run(&self, report: &mut Report) {
        let Some(offers) = self.describe(report).await else {
            return;
        };
        report.acts = !offers.actions.is_empty();
        if offers.status {
            self.status(report).await;
        }
        let summary = self.summary(&offers, report).await;
        let head = if offers.detail {
            self.detail(&offers, summary.as_ref(), report).await
        } else {
            None
        };
        self.branch(NO_BRANCH, &offers, report).await;
        if let Some(head) = head {
            self.branch(&head, &offers, report).await;
        }
        if offers.resolve {
            self.resolve(&offers, report).await;
        }
    }

    /// Checks that `resolve` names the pull request the person gave, when
    /// the adapter claims how they gave it.
    async fn resolve(&self, offers: &Offers, report: &mut Report) {
        let request = ResolveRequest::new(self.host, self.reference);
        let (mut call, answer) = self.ask(Verb::Resolve, &request, read_resolved).await;
        let claimed = offers.links.claims(self.reference);
        match answer {
            Some(Some(resolved)) => {
                let named = &self.named.pr;
                let same = resolved.repo == self.repo && resolved.number == named.number;
                call.said = format!(
                    "names {}/{}#{}",
                    resolved.repo.owner, resolved.repo.name, resolved.number
                );
                if !same {
                    call.findings.wrong.push(format!(
                        "it names another pull request than {named}, which the check reads"
                    ));
                }
            }
            Some(None) if claimed => call.findings.wrong.push(
                "it answered null for a reference that `link_hosts` or `reference_pattern` claims"
                    .to_owned(),
            ),
            Some(None) => call.said = "not one of its references".to_owned(),
            None => {}
        }
        report.calls.push(call);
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
            let links_without_resolve = !description.verbs.contains(&OrLater::Known(OptionalVerb::Resolve))
                && (!description.link_hosts.is_empty() || description.reference_pattern.is_some());
            if links_without_resolve {
                call.findings.wrong.push(
                    "`link_hosts` and `reference_pattern` need the verb `resolve`, which reads what they claim"
                        .to_owned(),
                );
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

    async fn summary(&self, offers: &Offers, report: &mut Report) -> Option<Summary> {
        let (mut call, answer) = self.ask(Verb::Summary, &self.request(), read_summary).await;
        if let Some(answer) = &answer {
            self.judge(&mut call, About::This(&self.named.pr), answer, offers);
        }
        report.calls.push(call);
        answer
    }

    /// Checks `detail`, and gives the pull request's branch when the detail
    /// names it.
    async fn detail(
        &self,
        offers: &Offers,
        summary: Option<&Summary>,
        report: &mut Report,
    ) -> Option<String> {
        let (mut call, answer) = self.ask(Verb::Detail, &self.request(), read_detail).await;
        let head = answer.and_then(|answer| {
            self.judge(
                &mut call,
                About::This(&self.named.pr),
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

    async fn branch(&self, branch: &str, offers: &Offers, report: &mut Report) {
        let request = BranchRequest::new(self.host, self.repo.clone(), branch);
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

    fn request(&self) -> PullRequestRequest {
        PullRequestRequest::new(self.host, self.repo.clone(), self.named.pr.number)
    }

    /// Holds `answer` to the rules the daemon does.
    fn judge(&self, call: &mut Call, about: About<'_>, answer: &Summary, offers: &Offers) {
        match answer::summary(about, answer.clone(), offers) {
            Ok(summary) => {
                call.said = format!("{}, {}", summary.id, summary.state.word());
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
        let ran = self.ready.run(verb, request).await;
        let mut call = Call {
            name: verb.word().to_owned(),
            said: format!("answered in {} ms", started.elapsed().as_millis()),
            findings: Findings::default(),
        };
        let ran = match ran {
            Ok(ran) => ran,
            Err(failed) => {
                call.findings = wrong(failed.message);
                return (call, None);
            }
        };
        if let Some(refused) = ran.refusal(verb) {
            call.findings = wrong(refused.message);
            return (call, None);
        }
        if let Ok(answer) = serde_json::from_slice::<Value>(&ran.stdout) {
            let definition = format!("{}_output", verb.word());
            call.findings = self.format.hold(&definition, &answer);
        }
        match read(&ran.stdout) {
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

fn wrong(why: String) -> Findings {
    Findings {
        wrong: vec![why],
        ignored: Vec::new(),
    }
}

/// Such as `Gitea: detail, status; can comment, merge`.
fn described(offers: &Offers) -> String {
    let verbs = [(offers.detail, "detail"), (offers.status, "status")];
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
    format!(
        "{}, optional verbs: {}, actions: {}",
        offers.name,
        or_none(verbs),
        or_none(actions)
    )
}

#[cfg(all(test, unix))]
#[path = "forge_cli_tests.rs"]
mod tests;
