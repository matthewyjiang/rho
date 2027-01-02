//! The lists of `/machines`, from what `machines` keeps.

use rho_daemon_link::version::this_rho_is_older_than;
use rho_protocol::{DaemonId, LinkGrant, LinkState, LinkedMachine};

use super::{
    config_row::ConfigRow,
    machines::{shown, Change, MachineRow},
    machines_failures::{failure_page, is_changed_key, not_linked, offered},
    machines_linking::{is_full, links_others, OthersStage, Stage},
    picker::{align_badges, DetailBlock, DetailSheet, PickerDetail},
    sync_machines::SyncRows,
    App, PickerBadge, PickerBadgeTone, PickerItem, UiPicker,
};
use rho_daemon_link::machines_client::{
    join::OtherResult,
    labels::{link_state, may_here, may_there, Clock, Reader},
    ssh_hosts::ssh_hosts,
};
use rho_other_agents::{paths::shown_folder, permission::PermissionMode};

fn row(label: impl Into<String>, row: MachineRow, verb: &'static str) -> PickerItem {
    PickerItem {
        selection_verb: Some(verb),
        ..PickerItem::new(label.into(), ConfigRow::from(row).encode())
    }
}

fn badge(text: impl Into<String>, tone: PickerBadgeTone) -> Option<PickerBadge> {
    Some(PickerBadge {
        text: text.into(),
        tone,
    })
}

/// `detail`, in full below the list, as the row may cut what it shows.
fn with_detail(item: PickerItem, detail: impl Into<PickerDetail>) -> PickerItem {
    PickerItem {
        detail: Some(detail.into()),
        detail_wraps: true,
        ..item
    }
}

fn picker(title: impl Into<String>, mut items: Vec<PickerItem>) -> UiPicker {
    align_badges(&mut items);
    // `mac` finds that machine, not every row of the section `Machines`.
    UiPicker::config(title, items).with_literal_filter()
}

fn reader() -> Reader {
    Reader {
        clock: Clock::local(),
        home: rho_other_agents::paths::home_dir(),
    }
}

impl App {
    pub(super) fn machines_picker(&self) -> Option<UiPicker> {
        let section = Some("Machines".to_owned());
        let mut items = Vec::new();
        if let Some(listed) = &self.machines.listed {
            let this = shown(&listed.this_machine.name);
            items.push(PickerItem {
                preview: Some("This machine".into()),
                ..row(&this, MachineRow::Close { of: this.clone() }, "close")
            });
            let reader = reader();
            items.extend((listed.machines.iter()).map(|machine| machine_row(machine, &reader)));
        }
        if let Some(linking) = (self.machines.linking.as_ref()).filter(|link| link.is_open()) {
            let (text, tone) = match &linking.stage {
                Stage::Failed(_) => ("Not linked", PickerBadgeTone::Warning),
                Stage::Linking => ("Linking…", PickerBadgeTone::Muted),
                Stage::Joined { others, .. } => match others {
                    OthersStage::Linking => ("Linking to others…", PickerBadgeTone::Muted),
                    OthersStage::Done(_) | OthersStage::Failed(_) | OthersStage::NotWanted => {
                        ("Not linked to all", PickerBadgeTone::Warning)
                    }
                },
            };
            items.push(PickerItem {
                badge: badge(text, tone),
                ..row(linking.name(), MachineRow::Linking, "open")
            });
        }
        items.push(row("Link machine…", MachineRow::LinkMachine, "link"));
        for item in &mut items {
            item.section.clone_from(&section);
        }
        let SyncRows { waiting, settings } = self.sync_machine_rows();
        let items = [waiting, items, settings].concat();
        Some(picker("Machines", items))
    }

    /// One linked machine; none once it isn't linked.
    pub(super) fn machine_picker(&self, id: &DaemonId) -> Option<UiPicker> {
        let machine = self.linked_machine(id)?;
        let (this, name, reader) = (self.this_machine_name(), shown(&machine.name), reader());
        let close = || MachineRow::Close { of: name.clone() };
        let here = PickerItem {
            badge: badge(
                access_word(&machine.may_here),
                if is_full(&machine.may_here) {
                    PickerBadgeTone::Warning
                } else {
                    PickerBadgeTone::Muted
                },
            ),
            preview: Some(access_words(&machine.may_here, &reader)),
            ..row(
                format!("Access to {this}"),
                MachineRow::Access { id: id.clone() },
                "change",
            )
        };
        let there = PickerItem {
            badge: badge(
                machine.may_there.as_ref().map_or("Not known", access_word),
                PickerBadgeTone::Muted,
            ),
            preview: Some(format!("Set on {name}")),
            ..row(format!("Access to {name}"), close(), "back")
        };
        Some(picker(
            &name,
            vec![
                with_detail(here, shown(&may_here(machine, &reader))),
                with_detail(there, shown(&may_there(machine, &this))),
                row("Unlink…", MachineRow::Unlink { id: id.clone() }, "unlink"),
            ],
        ))
    }

    /// What a linked machine may do here, as `rho machines allow` sets it.
    pub(super) fn machine_access_picker(&self, id: &DaemonId) -> Option<UiPicker> {
        let machine = self.linked_machine(id)?;
        let grant = &machine.may_here;
        let reader = reader();
        let allow = |change| MachineRow::Allow {
            id: id.clone(),
            change,
        };
        let selected = |is: bool| {
            is.then(|| PickerBadge {
                text: "selected".into(),
                tone: PickerBadgeTone::Selected,
            })
        };
        let sessions = Some("Sessions, up to".to_owned());
        let mut items = vec![PickerItem {
            section: sessions.clone(),
            badge: selected(!grant.sessions),
            detail: Some(
                format!(
                    "{} may only list, read and wait for sessions here",
                    shown(&machine.name)
                )
                .into(),
            ),
            detail_wraps: true,
            ..row("No sessions", allow(Change::NoSessions), "allow")
        }];
        let mut modes = PermissionMode::ALL;
        modes.sort_by_key(|mode| mode.restrictiveness_rank());
        items.extend(modes.into_iter().map(|mode| {
            let mode_there = rho_protocol::PermissionMode::from(mode);
            PickerItem {
                section: sessions.clone(),
                badge: selected(grant.sessions && grant.max_permission_mode == mode_there),
                ..row(mode.label(), allow(Change::UpTo(mode_there)), "allow")
            }
        }));
        let folders = Some("Folders".to_owned());
        items.push(PickerItem {
            section: folders.clone(),
            badge: selected(grant.folders.is_some()),
            preview: (grant.folders.is_some()).then(|| folder_words(grant, &reader)),
            detail: (grant.folders.is_some()).then(|| folder_words(grant, &reader).into()),
            detail_wraps: true,
            ..row(
                "Choose folders…",
                MachineRow::EnterFolders { id: id.clone() },
                "choose",
            )
        });
        items.push(PickerItem {
            section: folders,
            badge: selected(grant.folders.is_none()),
            ..row("Any folder", allow(Change::AnyFolder), "allow")
        });
        let title = format!(
            "{}: access to {}",
            shown(&machine.name),
            self.this_machine_name()
        );
        Some(picker(title, items))
    }

    pub(super) fn link_machine_picker(&self) -> Option<UiPicker> {
        let hosts =
            rho_other_agents::paths::home_dir().map_or_else(Vec::new, |home| ssh_hosts(&home));
        let mut items: Vec<_> = (hosts.into_iter())
            .map(|host| PickerItem {
                section: Some("SSH hosts".into()),
                ..row(shown(&host), MachineRow::Host { host }, "link")
            })
            .collect();
        let other = Some("Other".to_owned());
        items.push(PickerItem {
            section: other.clone(),
            ..row("Enter host or link code…", MachineRow::EnterTarget, "enter")
        });
        items.push(PickerItem {
            section: other,
            ..row("Show link code…", MachineRow::ShowCode, "show")
        });
        Some(picker("Link machine", items))
    }

    /// How linking goes: a row for each machine linked with. `Enter` on the
    /// first row must change nothing, as a refresh may select it.
    pub(super) fn linking_picker(&self) -> Option<UiPicker> {
        let linking = self.machines.linking.as_ref()?;
        let this = self.this_machine_name();
        let back = |of: &str| MachineRow::Close { of: of.to_owned() };
        let mut items = Vec::new();
        match &linking.stage {
            Stage::Linking => items.push(PickerItem {
                badge: badge("Linking…", PickerBadgeTone::Muted),
                ..row(with(&this), back(&this), "back")
            }),
            Stage::Failed(failure) => {
                // The row that was there stays, and stays selected: `Enter`,
                // pressed as the link fails, still goes back.
                let page = failure_page(&linking.name(), failure);
                let detail = if is_changed_key(failure) {
                    let blocks = vec![DetailBlock::Warning(page.title.clone())];
                    DetailSheet { blocks }.into()
                } else {
                    PickerDetail::from(page.title.as_str())
                };
                items.push(with_detail(
                    PickerItem {
                        badge: badge("Not linked", PickerBadgeTone::Warning),
                        preview: Some(page.title.clone()),
                        ..row(with(&this), back(&this), "back")
                    },
                    detail,
                ));
                if offered(failure).is_some() {
                    items.push(row("Review host key…", MachineRow::Review, "review"));
                } else if page.has_more() {
                    items.push(row("Review failure…", MachineRow::Review, "review"));
                }
            }
            Stage::Joined { machine, others } => {
                items.push(PickerItem {
                    badge: badge("Linked", PickerBadgeTone::Healthy),
                    ..row(with(&this), back(&this), "back")
                });
                self.push_others(&mut items, &machine.identity.id, others);
            }
        }
        Some(picker(format!("Link {}", linking.name()), items))
    }

    fn push_others(&self, items: &mut Vec<PickerItem>, id: &DaemonId, others: &OthersStage) {
        match others {
            OthersStage::NotWanted => {}
            OthersStage::Linking => {
                let listed = (self.machines.listed.iter()).flat_map(|listed| &listed.machines);
                items.extend(
                    listed
                        .filter(|machine| machine.identity.id != *id && links_others(machine))
                        .map(|machine| {
                            let name = shown(&machine.name);
                            PickerItem {
                                badge: badge("Linking…", PickerBadgeTone::Muted),
                                ..row(with(&name), MachineRow::Close { of: name.clone() }, "back")
                            }
                        }),
                );
            }
            OthersStage::Done(others) => {
                let this = self.this_machine_name();
                items.extend(others.iter().map(|other| {
                    let name = shown(&other.machine.name);
                    match &other.result {
                        OtherResult::Linked { .. } | OtherResult::AlreadyLinked { .. } => {
                            PickerItem {
                                badge: badge("Linked", PickerBadgeTone::Healthy),
                                ..row(with(&name), MachineRow::Close { of: name.clone() }, "back")
                            }
                        }
                        OtherResult::NotLinked { refusal, message } => {
                            let (why, may_help) = not_linked(&name, &this, refusal.as_ref());
                            // Two rows may both retry; the name tells them
                            // apart for the filter and the selection.
                            let item = if may_help {
                                row(
                                    with(&name),
                                    MachineRow::RetryOthers { of: name.clone() },
                                    "retry",
                                )
                            } else {
                                row(with(&name), MachineRow::Close { of: name.clone() }, "back")
                            };
                            with_detail(
                                PickerItem {
                                    badge: badge("Not linked", PickerBadgeTone::Warning),
                                    preview: Some(why),
                                    ..item
                                },
                                shown(message),
                            )
                        }
                    }
                }));
            }
            OthersStage::Failed(why) => items.push(with_detail(
                PickerItem {
                    badge: badge("Not linked", PickerBadgeTone::Warning),
                    preview: Some(why.clone()),
                    ..row(
                        "With your other machines",
                        MachineRow::RetryOthers { of: String::new() },
                        "retry",
                    )
                },
                why.clone(),
            )),
        }
    }
}

/// The row of the machine `name` on the page of the one being linked.
fn with(name: &str) -> String {
    format!("With {name}")
}

fn machine_row(machine: &LinkedMachine, reader: &Reader) -> PickerItem {
    let full = is_full(&machine.may_here) && machine.may_there.as_ref().is_none_or(is_full);
    let name = shown(&machine.name);
    let state = link_state(&machine.state, &name, &reader.clock);
    let item = PickerItem {
        badge: Some(state_badge(&machine.state)),
        preview: Some(
            if full {
                "Full access"
            } else {
                "Restricted link"
            }
            .into(),
        ),
        ..row(
            &name,
            MachineRow::Machine {
                id: machine.identity.id.clone(),
            },
            "open",
        )
    };
    match machine.state {
        LinkState::Online { .. } | LinkState::Connecting => item,
        _ => with_detail(item, shown(&state)),
    }
}

fn state_badge(state: &LinkState) -> PickerBadge {
    let (text, tone) = match state {
        LinkState::Online { .. } => ("Online", PickerBadgeTone::Healthy),
        LinkState::Connecting => ("Connecting…", PickerBadgeTone::Muted),
        LinkState::Asleep { .. } => ("Asleep", PickerBadgeTone::Muted),
        LinkState::Unreachable { .. } => ("Offline", PickerBadgeTone::Muted),
        LinkState::NeedsUpdate { version } if this_rho_is_older_than(version) => {
            ("Update Rho here", PickerBadgeTone::Warning)
        }
        LinkState::NeedsUpdate { .. } => ("Rho update required", PickerBadgeTone::Warning),
        LinkState::Unlinked { .. } => ("Unlinked there", PickerBadgeTone::Warning),
        _ => ("Unknown", PickerBadgeTone::Muted),
    };
    PickerBadge {
        text: text.into(),
        tone,
    }
}

fn access_word(grant: &LinkGrant) -> &'static str {
    if is_full(grant) {
        "Full access"
    } else {
        "Restricted"
    }
}

/// `Bypass, any folder`, or `No sessions`.
fn access_words(grant: &LinkGrant, reader: &Reader) -> String {
    if !grant.sessions {
        return "No sessions".into();
    }
    let mode = PermissionMode::try_from(grant.max_permission_mode)
        .map_or("a mode this rho does not know", |mode| mode.label());
    format!("{mode}, {}", folder_words(grant, reader))
}

fn folder_words(grant: &LinkGrant, reader: &Reader) -> String {
    match &grant.folders {
        None => "any folder".into(),
        Some(folders) if folders.is_empty() => "no folder".into(),
        Some(folders) => {
            let folders = (folders.iter())
                .map(|folder| shown_folder(folder, reader.home.as_deref()))
                .collect::<Vec<_>>();
            shown(&folders.join(", "))
        }
    }
}
