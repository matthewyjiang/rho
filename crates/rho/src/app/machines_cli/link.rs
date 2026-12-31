//! `rho machines link`: linking another machine with this one, both ways,
//! in one of three ways. Over the person's own ssh to it, once: rho there
//! mints a link string (`rho machines link --json`), which this machine
//! redeems. By a link string the other machine printed. Or by printing one
//! here and waiting for the other machine to redeem it. Each way has every
//! machine it runs on listen first (`rho/mesh/listen`), so that once linked
//! either can reach the other.

use super::{could_not_say, listen, text, Clock, Reader};
use rho_daemon_link::machines_client::{
    link::{link_string, mint_over_ssh, redeem, MINT},
    ssh::{Asks, Remote},
    steps::{code_taken, is_pairing_string, mint_code},
};
use rho_protocol::{Client, CodePairing};

/// `rho machines link [HOST|STRING]`, as the module says, printing the
/// machine linked, or, with `json` and neither, the link string.
pub(super) async fn run(
    client: &Client,
    reader: &Reader,
    target: Option<String>,
    json: bool,
    rho: Option<&str>,
) -> anyhow::Result<()> {
    let Some(target) = target else {
        return offer(client, json).await;
    };
    let linked = redeem(client, link_string_for(client, &target, rho).await?).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&linked)?);
    } else {
        print!("{}", text::linked(&linked, this_name(client), reader));
    }
    Ok(())
}

/// The link string for the machine `target` names: `target` itself, or
/// one rho mints on the ssh host `target`, run as `rho` there; with this
/// machine listening, as the module says, ready to [`redeem`] it.
pub(super) async fn link_string_for(
    client: &Client,
    target: &str,
    rho: Option<&str>,
) -> anyhow::Result<CodePairing> {
    if is_pairing_string(target) {
        let pairing = link_string(target).map_err(|why| could_not_say("link", &why.to_string()))?;
        listen(client, &format!("link {}", pairing.name)).await?;
        return Ok(pairing);
    }
    let what = format!("link {target}");
    listen(client, &what).await?;
    eprintln!("over ssh to {target}");
    let remote = Remote {
        host: target,
        rho,
        asks: Asks::Terminal,
    };
    let (minted, notes) = mint_over_ssh(&remote)
        .await
        .map_err(|why| could_not_say(&what, &why.said(&remote, MINT)))?;
    for note in notes {
        eprintln!("on {target}: {note}");
    }
    link_string(&minted.pairing).map_err(|why| could_not_say(&what, &why.to_string()))
}

/// `rho machines link` with no host or string: has this machine listen,
/// mints a link string, and prints it; unless `json`, waits until a
/// machine links with it.
async fn offer(client: &Client, json: bool) -> anyhow::Result<()> {
    let what = "offer a link";
    listen(client, what).await?;
    let code = mint_code(client).await?;
    let minted = &code.minted;
    if json {
        println!("{}", serde_json::to_string_pretty(minted)?);
        return Ok(());
    }
    let until = Clock::local().moment(minted.expires_at);
    eprintln!("paste this on the other machine with `rho machines link <string>`");
    eprintln!("it works once, until {until}");
    println!("{}", minted.pairing);
    eprintln!("waiting for a machine… (Ctrl+C stops waiting; the string stays good until {until})");
    let machine = code_taken(client, &code).await?;
    println!("linked {} and {}", this_name(client), machine.name);
    Ok(())
}

/// What this machine's daemon calls it, as its hello said.
pub(super) fn this_name(client: &Client) -> &str {
    client
        .daemon_identity()
        .map_or("this machine", |this| this.name.as_str())
}
