//! `rho machines sync`: keeping settings the same on a person's machines
//! from the command line (`docs/mesh.md`, "Syncing settings from the
//! command line"). What it does is [`machines_sync`]'s, which the
//! terminal's screens share; this file asks and prints.

use std::{
    fmt::Display,
    future::Future,
    time::{Duration, Instant},
};

use rho_protocol::{Client, DaemonFeature, DaemonIdentity, LinkedMachine};
use serde::Serialize;

use super::{
    could_not_say, need,
    prompt::{Choice, Person, PersonLeft},
    sync_text as say,
    text::{and_list, Reader},
};
use crate::{
    app::machines_sync::{
        self, decide, follow_the_same, is_near, read_until, set_up, share, Decision, Outcome,
        Setting, Standing, Started, Stop, SyncError, Syncs, Unreadable, View,
    },
    cli::SyncCommand,
};

/// Said wherever syncing is turned on.
const EXPERIMENTAL: &str = "experimental: keeps settings the same on all your machines";

/// Said before the yes: joining changes no setting by itself.
const DIFFERENCES_STAY: &str = "settings that differ stay as they are until you choose";

/// How long a wait may take before a person is told of it.
const SAY_WAITING: Duration = Duration::from_secs(1);

/// How long keeping every setting that differs goes on while they change.
//
// Tripwire: two daemons took 0.56 s at most for a whole first exchange with
// 26 writes (#2744).
const KEEP_WAIT: Duration = Duration::from_secs(10);

/// How long it leaves them alone in between.
const KEEP_AGAIN: Duration = Duration::from_millis(250);

/// How the question that turns syncing on is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    /// A person does, here and about each setting that differs.
    Person,
    /// Yes, and each setting that differs waits for `review`.
    Yes,
    /// Yes, and each setting that differs stays as it is, as an override.
    KeepSeparate,
}

/// What the question that turns syncing on says of this machine's own
/// settings.
#[derive(Clone, Copy)]
enum Own<'a> {
    /// `join`: they aren't shared.
    Stay,
    /// `start`: these are, as no other machine syncs.
    Shared(&'a [Setting]),
    /// `start` beside a machine that syncs: those it doesn't share are
    /// asked about later.
    AskedLater,
}

/// `rho machines sync`: runs `command`, or says how this machine stands.
pub(super) async fn run(
    client: &Client,
    reader: &Reader,
    command: Option<SyncCommand>,
    json: bool,
) -> anyhow::Result<()> {
    let what = "sync settings";
    need(client, DaemonFeature::SharedSetup, what)?;
    let view = settled(client)
        .await
        .map_err(|error| could_not_say(what, &error.to_string()))?;
    let this = view.this_machine.name.clone();
    let done = match command {
        None if json => print_json(&view),
        None => {
            let status = say::status(&view).map_err(|why| could_not_say(what, &why))?;
            print!("{status}");
            Ok(())
        }
        Some(SyncCommand::Start { yes }) => {
            let asks = if yes { Asks::Yes } else { Asks::Person };
            start(client, &view, asks).await
        }
        Some(SyncCommand::Join { keep_separate }) => {
            let asks = match keep_separate {
                true => Asks::KeepSeparate,
                false => Asks::Person,
            };
            join(client, reader, &view, asks).await
        }
        Some(SyncCommand::Review) => review(client, view).await,
        Some(SyncCommand::Stop {
            everywhere,
            restore,
            yes,
        }) => {
            let how = Stop {
                everywhere,
                restore,
            };
            stop(client, &view, how, yes).await
        }
    };
    or_left(client, &this, done).await
}

/// `rho machines sync --json`: the daemon's own record of the setup, and
/// the names its ids stand for.
fn print_json(view: &View) -> anyhow::Result<()> {
    #[derive(Serialize)]
    struct Document<'a> {
        this_machine: &'a DaemonIdentity,
        /// Absent while the links can't be read.
        #[serde(skip_serializing_if = "Option::is_none")]
        machines: Option<Vec<DaemonIdentity>>,
        setup: &'a rho_protocol::methods::SharedSetup,
    }
    let name =
        |machine: &LinkedMachine| DaemonIdentity::new(machine.identity.id.clone(), &machine.name);
    let machines = view.machines.as_ref().ok();
    let document = Document {
        this_machine: &view.this_machine,
        machines: machines.map(|machines| machines.iter().map(name).collect()),
        setup: view.setup(),
    };
    println!("{}", serde_json::to_string_pretty(&document)?);
    Ok(())
}

/// Reads the setup, waiting a moment for a `config.toml` that is being saved.
async fn settled(client: &Client) -> Result<View, SyncError> {
    read_until(client, SAY_WAITING, |view| {
        !matches!(view.unshared(), Err(Unreadable::StillSaving))
    })
    .await
}

/// `work`, telling a person who waits long for it what it waits for.
async fn telling<T>(work: impl Future<Output = T>) -> T {
    let mut work = std::pin::pin!(work);
    match tokio::time::timeout(SAY_WAITING, &mut work).await {
        Ok(done) => done,
        Err(_) => {
            eprintln!("waiting for linked machines…");
            work.await
        }
    }
}

/// Whether syncing can be turned on here now; `flag` is what a person
/// without a terminal passes instead of answering.
fn ready(view: &View, asks: Asks, flag: &str) -> anyhow::Result<()> {
    let machines = view.machines.as_ref();
    let machines = machines.map_err(|why| not_done(view, SyncError::LinksUnknown(why.clone())))?;
    if machines.is_empty() {
        return Err(not_done(
            view,
            "no machine is linked with it; link one with `rho machines link <host>`",
        ));
    }
    if asks == Asks::Person && !Person::can_answer() {
        return Err(not_done(
            view,
            format!("it needs {flag} without a terminal to ask at"),
        ));
    }
    Ok(())
}

fn failed(this: &str, error: SyncError) -> anyhow::Error {
    say::could_not_sync(this, &error.to_string())
}

/// Nothing was done on the machine of `view`, which may sync already.
fn not_done(view: &View, why: impl Display) -> anyhow::Error {
    let this = &view.this_machine.name;
    match view.is_syncing() {
        true => unfinished(this, &why.to_string()),
        false => say::could_not_sync(this, &why.to_string()),
    }
}

/// Syncing is on here, but not all that was asked for is done.
fn unfinished(this: &str, why: &str) -> anyhow::Error {
    anyhow::anyhow!("{this} syncs, but {why}; `rho machines sync` says what is left")
}

/// `rho machines sync start`: shares this machine's settings, or those not
/// shared yet when it syncs already.
async fn start(client: &Client, before: &View, asks: Asks) -> anyhow::Result<()> {
    let this = before.this_machine.name.as_str();
    let unshared = before.unshared().map_err(|why| not_done(before, why))?;
    let settings = unshared.len();
    if before.is_syncing() {
        if settings == 0 {
            println!("{this} syncs already");
            return Ok(());
        }
        ready(before, asks, "--yes")?;
        share_rest(client, attend(asks)?.as_mut(), this).await?;
        return say_left(client, this).await;
    }
    ready(before, asks, "--yes")?;
    println!("{EXPERIMENTAL}");
    print!("{}", say::needs_update(before));
    print!("{}", say::restricted(before));
    print!("{}", say::cannot_tell(before));
    let question = format!("sync {this}?");
    let own = if before.others().is_empty() {
        let settings = say::counted(settings, "setting becomes the", "settings become the");
        println!("{this}'s {settings} shared ones; none of them changes here");
        print!("{}", say::sharing_allows(before, &unshared));
        Own::Shared(&unshared)
    } else {
        println!("{}", say::who_syncs(before, DIFFERENCES_STAY));
        Own::AskedLater
    };
    turn_on(client, before, own, asks, &question).await
}

/// `rho machines sync join`: syncs with the machines that do already, then
/// asks about each setting that differs.
async fn join(client: &Client, reader: &Reader, before: &View, asks: Asks) -> anyhow::Result<()> {
    let this = before.this_machine.name.as_str();
    if before.is_syncing() {
        if asks == Asks::KeepSeparate {
            // An earlier one may not have come to all of them.
            println!("{this} syncs already");
            keep_all(client, this).await?;
            return say_left(client, this).await;
        }
        println!("{this} syncs already; settle what differs with `rho machines sync review`");
        return Ok(());
    }
    before.settings().map_err(|why| failed(this, why.into()))?;
    ready(before, asks, "--keep-separate")?;
    let may_sync = |machine: &LinkedMachine| {
        is_near(machine) && before.syncs(&machine.identity.id) != Syncs::NeedsUpdate
    };
    if !before.linked().iter().any(may_sync) {
        return Err(say::could_not_sync(
            this,
            &say::nobody_to_join(before, &reader.clock),
        ));
    }
    println!("{EXPERIMENTAL}");
    print!("{}", say::needs_update(before));
    print!("{}", say::restricted(before));
    let differ = match asks {
        Asks::KeepSeparate => "settings that differ stay as they are, as overrides",
        Asks::Person | Asks::Yes => DIFFERENCES_STAY,
    };
    println!("{}", say::who_syncs(before, differ));
    let question = format!("sync {this}?");
    turn_on(client, before, Own::Stay, asks, &question).await
}

/// The person who answers, if one does.
fn attend(asks: Asks) -> anyhow::Result<Option<Person>> {
    Ok(match asks {
        Asks::Person => Some(Person::attend()?),
        Asks::Yes | Asks::KeepSeparate => None,
    })
}

/// `work`, unless a person is there and leaves first.
async fn unless_left<T>(
    person: Option<&mut Person>,
    work: impl Future<Output = T>,
) -> Result<T, PersonLeft> {
    match person {
        Some(person) => person.unless_left(work).await,
        None => Ok(work.await),
    }
}

/// Turns syncing on once the person says yes to `question`, and goes on
/// with what there is to choose.
async fn turn_on(
    client: &Client,
    before: &View,
    own: Own<'_>,
    asks: Asks,
    question: &str,
) -> anyhow::Result<()> {
    let this = before.this_machine.name.as_str();
    let mut person = attend(asks)?;
    if let Some(person) = &mut person {
        if !person.agrees(question).await? {
            return Ok(());
        }
    }
    let started = unless_left(person.as_mut(), telling(set_up(client))).await?;
    let started = match started {
        Ok(started) => started,
        // How far it came is the daemon's to say.
        Err(error) => {
            return Err(match View::read(client).await {
                Ok(now) => not_done(&now, error),
                Err(_) => say::could_not_sync(
                    this,
                    &format!("{error}; `rho machines sync` says whether it syncs now"),
                ),
            })
        }
    };
    go_on(client, person.as_mut(), started, own, asks, this).await
}

/// What there is to say and to choose once syncing is on.
async fn go_on(
    client: &Client,
    mut person: Option<&mut Person>,
    started: Started,
    own: Own<'_>,
    asks: Asks,
    this: &str,
) -> anyhow::Result<()> {
    let view = match started {
        Started::Alone(view) => match own {
            Own::Shared(shown) => return share_shown(client, person, &view, shown, this).await,
            // The machine that synced stopped before the yes.
            Own::AskedLater => {
                share_rest(client, person, this).await?;
                return say_left(client, this).await;
            }
            Own::Stay => {
                println!("{this} syncs, but no linked machine that is online does yet; run `rho machines sync start` on the one whose settings to start from");
                return Ok(());
            }
        },
        Started::Joined(view) => view,
    };
    print!(
        "{}",
        say::joined(&view).map_err(|why| unfinished(this, &why.to_string()))?
    );
    match &mut person {
        Some(person) => ask_all(client, person, &view, Setting::waits).await?,
        None if asks == Asks::KeepSeparate => keep_all(client, this).await?,
        None => {}
    }
    match own {
        Own::Stay => {}
        Own::Shared(_) | Own::AskedLater => share_rest(client, person, this).await?,
    }
    say_left(client, this).await
}

/// Says what is left on this machine, if anything is.
async fn say_left(client: &Client, this: &str) -> anyhow::Result<()> {
    let now = syncing(client, this).await?;
    let left = say::left(&now).map_err(|why| unfinished(this, &why.to_string()))?;
    print!("{left}");
    Ok(())
}

/// The setup as it stands, on a machine that is known to have synced.
async fn syncing(client: &Client, this: &str) -> anyhow::Result<View> {
    let view = settled(client).await;
    let view = view.map_err(|error| unfinished(this, &error.to_string()))?;
    if !view.is_syncing() {
        return Err(say::could_not_sync(
            this,
            "another machine stopped it meanwhile",
        ));
    }
    Ok(view)
}

/// `done`; for a person who left, how the machine called `this` stands and
/// how to go on or back.
async fn or_left(client: &Client, this: &str, done: anyhow::Result<()>) -> anyhow::Result<()> {
    if (done.as_ref()).is_err_and(|error| error.is::<PersonLeft>()) {
        let now = settled(client).await;
        let now = now.map_err(|error| {
            anyhow::anyhow!(
                "stopped; can't tell how {this} stands: {error}; `rho machines sync` says"
            )
        })?;
        print!("{}", say::on_leaving(&now));
        // It said how things stand, and an "Error:" would read as if
        // syncing had failed.
        std::process::exit(1);
    }
    done
}

/// Shares the settings no machine shared yet, after asking a person if one
/// is there. Without one, only while the settings of every machine that
/// syncs are here: to go on without a machine is a person's choice.
async fn share_rest(
    client: &Client,
    mut person: Option<&mut Person>,
    this: &str,
) -> anyhow::Result<()> {
    let view = syncing(client, this).await?;
    let unshared = view.unshared();
    let unshared = unshared.map_err(|why| unfinished(this, &why.to_string()))?;
    if unshared.is_empty() {
        return Ok(());
    }
    if let Err(why) = &view.machines {
        let why = SyncError::LinksUnknown(why.clone());
        return Err(unfinished(this, &why.to_string()));
    }
    let mut absent = view.missing();
    absent.extend(view.refused());
    let absent = and_list(absent.into_iter());
    if person.is_some() || absent.is_empty() {
        print!("{}", say::sharing(&view, &unshared));
    }
    match &mut person {
        Some(person) => {
            let without = match absent.is_empty() {
                true => String::new(),
                false => format!(" without {absent}"),
            };
            if !person
                .agrees(&format!("share them{without}?"))
                .await?
            {
                return Ok(());
            }
        }
        None if absent.is_empty() => {}
        None => {
            return Err(unfinished(
                this,
                &format!("the settings of {absent} aren't here; `rho machines sync start` without --yes asks whether to go on without them"),
            ))
        }
    }
    share_shown(client, person, &view, &unshared, this).await
}

/// Shares `shown`, the settings the person was told of, as they were then.
async fn share_shown(
    client: &Client,
    person: Option<&mut Person>,
    view: &View,
    shown: &[Setting],
    this: &str,
) -> anyhow::Result<()> {
    match unless_left(person, telling(share(client, view, shown))).await? {
        Ok(now) => first(&now),
        Err(error) => {
            // Another machine may have stopped this one, which is said first.
            syncing(client, this).await?;
            return Err(unfinished(this, &error.to_string()));
        }
    }
    Ok(())
}

/// This machine's settings are shared: what to run on the others.
fn first(view: &View) {
    println!("syncing {}", view.this_machine.name);
    let next: Vec<_> = view.could_join().map(|m| m.name.clone()).collect();
    if !next.is_empty() {
        println!(
            "run `rho machines sync join` on {}",
            and_list(next.into_iter())
        );
    }
}

/// Keeps this machine's value of every setting that differs, as an
/// override; one that changes meanwhile, as it is then.
async fn keep_all(client: &Client, this: &str) -> anyhow::Result<()> {
    let started = Instant::now();
    loop {
        let view = syncing(client, this).await?;
        let settings = view.settings();
        let mut changed = None;
        for setting in settings.map_err(|why| unfinished(this, &why.to_string()))? {
            let differs = matches!(
                setting.standing,
                Standing::Undecided { .. } | Standing::Conflict { here: Some(_), .. }
            );
            if !differs {
                continue;
            }
            match decide(client, &view, &setting, &Decision::KeepMine).await {
                Ok(Outcome::Moved(_)) => changed = Some(SyncError::Changed),
                Ok(_) => {}
                Err(error) if error.may_retry() => changed = Some(error),
                Err(error) => return Err(unfinished(this, &error.to_string())),
            }
        }
        match changed {
            None => return Ok(()),
            Some(error) if started.elapsed() >= KEEP_WAIT => {
                return Err(unfinished(this, &error.to_string()))
            }
            // Again, with what they are now.
            Some(_) => tokio::time::sleep(KEEP_AGAIN).await,
        }
    }
}

/// `rho machines sync review`: one question for each setting that waits
/// here. Enter leaves it.
async fn review(client: &Client, view: View) -> anyhow::Result<()> {
    let what = "review what syncs";
    let this = view.this_machine.name.clone();
    if !view.is_syncing() {
        return Err(could_not_say(
            what,
            &format!("{this} isn't syncing; `rho machines sync` says how to start"),
        ));
    }
    // A value that does the same here is followed without a question.
    let view = follow_the_same(client, view)
        .await
        .map_err(|error| could_not_say(what, &error.to_string()))?;
    let settings = view.settings();
    let settings = settings.map_err(|why| could_not_say(what, &why.to_string()))?;
    let without = view.arrived() != view.others()
        && view.unshared().is_ok_and(|unshared| !unshared.is_empty());
    if !without && !settings.iter().any(Setting::needs_review) {
        println!("nothing to review");
        return Ok(());
    }
    if !Person::can_answer() {
        return Err(could_not_say(
            what,
            "it needs a terminal to ask at; `rho machines sync` lists what waits",
        ));
    }
    let mut person = Person::attend()?;
    ask_all(client, &mut person, &view, Setting::needs_review).await?;
    if without {
        share_rest(client, Some(&mut person), &this).await?;
    }
    Ok(())
}

/// Asks about each setting of `view` that `wanted` names, until the person
/// leaves.
async fn ask_all(
    client: &Client,
    person: &mut Person,
    view: &View,
    wanted: impl Fn(&Setting) -> bool,
) -> anyhow::Result<()> {
    let this = view.this_machine.name.as_str();
    let what = "review what syncs";
    let settings = view.settings();
    let settings = settings.map_err(|why| could_not_say(what, &why.to_string()))?;
    for setting in settings.iter().filter(|setting| wanted(setting)) {
        review_one(client, person, setting, this)
            .await
            .map_err(|error| match error.is::<PersonLeft>() {
                true => error,
                false => could_not_say(what, &error.to_string()),
            })?;
    }
    Ok(())
}

/// Asks about `asked` as it stands now, again for as long as an answer
/// leaves another question.
async fn review_one(
    client: &Client,
    person: &mut Person,
    asked: &Setting,
    this: &str,
) -> anyhow::Result<()> {
    loop {
        let view = person.unless_left(settled(client)).await??;
        if !view.is_syncing() {
            anyhow::bail!("another machine stopped it meanwhile");
        }
        let settings = view.settings()?;
        let Some(setting) = settings.iter().find(|now| now.is(asked)) else {
            return Ok(());
        };
        let Some(question) = say::review(setting, this) else {
            return Ok(());
        };
        println!("{question}");
        let choices = choices(setting, this, &view.others());
        if choices.is_empty() {
            return Ok(());
        }
        let Some(decision) = person.choose(&choices).await? else {
            println!("left as it is");
            return Ok(());
        };
        let decided = decide(client, &view, setting, &decision);
        match person.unless_left(decided).await? {
            Ok(came) => {
                println!("{}", say::outcome(setting, &decision, &came, this));
                // Either leaves a question about what there is now.
                if !matches!(came, Outcome::NeedsAnswer | Outcome::Moved(_)) {
                    return Ok(());
                }
            }
            Err(error) if error.may_retry() => println!("not done: {error}; asking again"),
            // It refuses this one alone; the next may do.
            Err(error @ SyncError::Daemon(rho_protocol::ClientError::Rpc { .. })) => {
                println!("not done: {error}");
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// What a person can choose about `setting`, leaving it last; nothing when
/// there is only something to know. A shared value whose effects here can't
/// be told is no choice. A side of a conflict is one all the same: it is for
/// all machines, and this one doesn't use it without another answer.
fn choices(setting: &Setting, this: &str, others: &[String]) -> Vec<Choice<Option<Decision>>> {
    let mut choices = Vec::new();
    let everywhere = |here: &str| {
        let also = match others {
            [] => String::new(),
            others => format!(", also {}", and_list(others.iter().cloned())),
        };
        let rest = format!("ll machines use {here}{also}");
        Choice::new('a', rest, Some(Decision::ShareMine))
    };
    match &setting.standing {
        Standing::NotShared | Standing::Same => {}
        Standing::Undecided { here, shared, .. } => {
            let rest = format!("eep {here} on {this}");
            choices.push(Choice::new('k', rest, Some(Decision::KeepMine)));
            if setting.can_use_shared() {
                let rest = format!("se {shared} on {this}");
                choices.push(Choice::new('u', rest, Some(Decision::UseShared)));
            }
            choices.push(everywhere(here));
        }
        Standing::Approval { here, proposed, .. } => {
            let rest = format!("eep {here} on {this}");
            choices.push(Choice::new('k', rest, Some(Decision::KeepMine)));
            if setting.can_use_shared() {
                let rest = format!("se {proposed} on {this}");
                choices.push(Choice::new('u', rest, Some(Decision::UseShared)));
            }
        }
        Standing::Conflict {
            here: Some(here),
            sides,
        } => {
            let rest = format!("eep {here} on {this}");
            choices.push(Choice::new('k', rest, Some(Decision::KeepMine)));
            for (at, side) in sides.iter().enumerate() {
                let whose = match side.machines.as_slice() {
                    [one] => format!("{one}'s value"),
                    several => format!("the value of {}", and_list(several.iter().cloned())),
                };
                let said = format!(" use {} on all machines, {whose}", side.text);
                choices.push(Choice::new(
                    at + 1,
                    said,
                    Some(Decision::Pick(side.clone())),
                ));
            }
        }
        Standing::Override { here, shared, .. } => {
            if setting.can_use_shared() {
                let rest = format!("se {shared} on {this} (ends its override)");
                choices.push(Choice::new('u', rest, Some(Decision::UseShared)));
            }
            if here != shared {
                choices.push(everywhere(here));
            }
        }
        Standing::Waiting {
            here: Some(here),
            shared,
            ..
        } => {
            if setting.can_use_shared() {
                choices.push(Choice::new('t', "ry again", Some(Decision::UseShared)));
            }
            let rest = format!("eep {here} on {this}");
            choices.push(Choice::new('k', rest, Some(Decision::KeepMine)));
            if here != shared {
                choices.push(everywhere(here));
            }
        }
        Standing::Conflict { here: None, .. } | Standing::Waiting { here: None, .. } => {}
    }
    if !choices.is_empty() {
        choices.push(Choice::new('l', "eave", None));
    }
    choices
}

/// `rho machines sync stop`: stops as `how` says, after asking unless
/// `yes`.
async fn stop(client: &Client, view: &View, how: Stop, yes: bool) -> anyhow::Result<()> {
    let this = view.this_machine.name.as_str();
    let what = format!("stop syncing on {this}");
    if !view.is_syncing() {
        println!("{this} isn't syncing");
        return Ok(());
    }
    if how.restore && !view.can_restore() {
        return Err(could_not_say(
            &what,
            "previous settings can be restored for 7 days after syncing starts; without --restore, each setting stays as it is now",
        ));
    }
    let others = view.others();
    let names = and_list(others.iter().cloned());
    let on = match (how.everywhere, others.is_empty()) {
        (true, false) => format!("{this} and {names}"),
        _ => this.to_owned(),
    };
    let then = if how.restore {
        format!("{this} gets back the values that syncing replaced here; values given to other machines stay there")
    } else if how.everywhere && !others.is_empty() {
        "each keeps its current settings".to_owned()
    } else {
        "it keeps its current settings".to_owned()
    };
    let question = format!("stop syncing on {on}? {then} [y/N] ");
    if !super::go_ahead(yes, &question, &format!("{this} still syncs"), &what)? {
        return Ok(());
    }
    let skipped = machines_sync::stop(client, view, how)
        .await
        .map_err(|error| could_not_say(&what, &error.to_string()))?;
    let mut said = format!("stopped syncing on {this}");
    if how.restore {
        said.push_str(" and restored the values that syncing replaced");
        if !skipped.is_empty() {
            said.push_str(&format!(
                "; not restored: {}",
                and_list(skipped.into_iter())
            ));
        }
    }
    if !others.is_empty() {
        said.push_str(&match how.everywhere {
            true => format!(
                "; asked {names} to stop too, {} connected",
                if others.len() == 1 {
                    "once it is"
                } else {
                    "each as soon as it is"
                }
            ),
            false => format!(
                "; {names} {} syncing",
                if others.len() == 1 { "keeps" } else { "keep" }
            ),
        });
    }
    println!("{said}");
    Ok(())
}
