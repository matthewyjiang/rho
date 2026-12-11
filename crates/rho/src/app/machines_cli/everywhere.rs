//! What `rho machines` does on every machine linked with this one at once
//! (`docs/mesh.md`): revoking a device everywhere (`unpair --everywhere`),
//! removing a machine from every machine (`unlink --everywhere`),
//! dismissing a revoke that can never reach its machine (`dismiss`), and
//! whether this machine takes the vouches of the others (`allow-vouched`).
//! What some machines have yet to do shows in `rho machines`.

use rho_protocol::{
    methods::{
        DeviceRevokeEverywhere, DeviceRevokes, DeviceRevokesDismiss, MeshAcceptVouched,
        MeshRemoveEverywhere,
    },
    Client, DaemonId, DaemonIdentity, DeviceKind, DeviceRevokeEverywhereParams,
    DeviceRevokesDismissParams, DeviceRevokesParams, MeshAcceptVouchedParams,
    MeshRemoveEverywhereParams, PendingRevokeState,
};

use super::{confirm, could_not, could_not_say, devices, linked, machines, need_join_once, text};
use crate::cli::VouchSetting;

/// `rho machines unpair DEVICE --everywhere`: revokes the device on this
/// machine at once and on every machine linked with it as each is
/// connected, after asking unless `yes`.
pub(super) async fn unpair(client: &Client, device: &str, yes: bool) -> anyhow::Result<()> {
    let what = format!("revoke {device} everywhere");
    need_join_once(client, &what)?;
    let paired = devices(client)
        .await
        .map_err(|error| could_not(&what, error))?;
    let Some(found) = paired.iter().find(|paired| {
        paired.name == device
            || paired
                .client_id
                .as_ref()
                .is_some_and(|client_id| client_id.as_str() == device)
    }) else {
        return Err(could_not_say(
            &what,
            "no device of that name or client id is paired; `rho machines` lists the devices that are",
        ));
    };
    let name = &found.name;
    if found.kind == Some(DeviceKind::Peer) {
        return Err(could_not_say(
            &what,
            &format!(
                "{name} is a linked machine, not a device; remove it from every machine with `rho machines unlink {name} --everywhere`"
            ),
        ));
    }
    let Some(client_id) = found.client_id.clone() else {
        return Err(could_not_say(
            &what,
            &format!(
                "{name}'s app sent no client id when it paired, so the machines can't tell it's the same device; unpair it on each machine with `rho machines unpair {name}`"
            ),
        ));
    };
    let listed = machines(client, &what).await?;
    if !yes {
        let names: Vec<&str> = std::iter::once(listed.this_machine.name.as_str())
            .chain(listed.machines.iter().map(|machine| machine.name.as_str()))
            .collect();
        let question = format!(
            "revoke {name} on {}? it can no longer reach any of them [y/N] ",
            text::and_list(names.into_iter().map(str::to_owned))
        );
        if !confirm(&question).map_err(|why| could_not_say(&what, &why))? {
            println!("left {name} paired");
            return Ok(());
        }
    }
    let revoked = client
        .request::<DeviceRevokeEverywhere>(&DeviceRevokeEverywhereParams::new(client_id))
        .await
        .map_err(|error| could_not(&what, error))?;
    let here = match revoked.revoked.as_slice() {
        [] => format!("{name} was paired with no device here"),
        names => format!("revoked {} here", text::and_list(names.iter().cloned())),
    };
    println!("{here}; {}", asked("revoke", revoked.machines));
    Ok(())
}

/// `rho machines unlink MACHINE --everywhere`: unlinks the machine here
/// and has every other machine linked with this one unlink it too as each
/// is connected, after asking unless `yes`.
pub(super) async fn unlink(client: &Client, name: &str, yes: bool) -> anyhow::Result<()> {
    let what = format!("remove {name} from every machine");
    need_join_once(client, &what)?;
    let listed = machines(client, &what).await?;
    let machine = linked(&listed, name).map_err(|why| could_not_say(&what, &why))?;
    let name = &machine.name;
    if !yes {
        let others: Vec<String> = listed
            .machines
            .iter()
            .filter(|other| other.identity.id != machine.identity.id)
            .map(|other| other.name.clone())
            .collect();
        let also = if others.is_empty() {
            String::new()
        } else {
            format!(" and on {}", text::and_list(others.into_iter()))
        };
        let question = format!(
            "unlink {name} here{also}? it can no longer start or drive sessions on any of them [y/N] "
        );
        if !confirm(&question).map_err(|why| could_not_say(&what, &why))? {
            println!("left {name} linked");
            return Ok(());
        }
    }
    let removed = client
        .request::<MeshRemoveEverywhere>(&MeshRemoveEverywhereParams::new(
            machine.identity.id.to_string(),
        ))
        .await
        .map_err(|error| could_not(&what, error))?;
    let here = if removed.unlinked_there {
        format!("unlinked {name}; {name} forgot this machine too")
    } else {
        format!("unlinked {name}")
    };
    println!("{here}; {}", asked("unlink", removed.told));
    Ok(())
}

/// That `machines` were asked to `verb` it too, by name, or that none
/// was.
fn asked(verb: &str, machines: Vec<DaemonIdentity>) -> String {
    let mut names: Vec<String> = machines.into_iter().map(|machine| machine.name).collect();
    if names.is_empty() {
        return "no other machine is linked with this one".to_owned();
    }
    names.sort();
    format!(
        "asked {} to {verb} it too, each as soon as it is connected; `rho machines` lists those that haven't yet",
        text::and_list(names.into_iter())
    )
}

/// `rho machines dismiss DEVICE MACHINE`: stops listing the revoke of
/// `device`, by name or client id, that machine `machine` was unlinked
/// before it took.
pub(super) async fn dismiss(client: &Client, device: &str, machine: &str) -> anyhow::Result<()> {
    let what = format!("dismiss the revoke of {device} on {machine}");
    need_join_once(client, &what)?;
    let revokes = client
        .request::<DeviceRevokes>(&DeviceRevokesParams::default())
        .await
        .map_err(|error| could_not(&what, error))?
        .revokes;
    let named = |id: &DaemonId, name: &str| id.as_str() == machine || name == machine;
    let found = revokes
        .iter()
        .filter(|revoke| {
            revoke.device.as_deref() == Some(device) || revoke.client_id.as_str() == device
        })
        .find_map(|revoke| {
            revoke
                .pending_on
                .iter()
                .find(|on| {
                    named(&on.machine.id, &on.machine.name)
                        && matches!(on.state, PendingRevokeState::Unlinked { .. })
                })
                .map(|on| (revoke.client_id.clone(), on.machine.clone()))
        });
    let Some((client_id, unlinked)) = found else {
        return Err(could_not_say(
            &what,
            &format!(
                "no revoke of {device} is listed as never reaching {machine}, which was unlinked before it revoked it; `rho machines` lists the revokes still pending"
            ),
        ));
    };
    let dismissed = client
        .request::<DeviceRevokesDismiss>(&DeviceRevokesDismissParams::new(
            client_id,
            unlinked.id.clone(),
        ))
        .await
        .map_err(|error| could_not(&what, error))?;
    if !dismissed.dismissed {
        return Err(could_not_say(
            &what,
            &format!(
                "{} still owes the revoke, which goes once the two are connected",
                unlinked.name
            ),
        ));
    }
    println!(
        "dismissed the revoke of {device} on {}; revoke it there directly if you haven't",
        unlinked.name
    );
    Ok(())
}

/// `rho machines allow-vouched on|off`: turns this machine's setting on
/// or off, and says what it does now.
pub(super) async fn allow_vouched(client: &Client, setting: VouchSetting) -> anyhow::Result<()> {
    let what = "change whether this machine accepts vouched devices";
    need_join_once(client, what)?;
    let accept = match setting {
        VouchSetting::On => true,
        VouchSetting::Off => false,
    };
    let set = client
        .request::<MeshAcceptVouched>(&MeshAcceptVouchedParams::new(accept))
        .await
        .map_err(|error| could_not(what, error))?;
    println!("this machine {}", text::vouch_setting(set.accept));
    Ok(())
}
