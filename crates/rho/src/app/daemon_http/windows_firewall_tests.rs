use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;

use super::{
    names_rho, read::parse, verdict, warning, Action, Addresses, Firewall, Network, OnProfile,
    Ports, Profile, Reading, Rule, Verdict,
};

// What `READ_SCRIPT` printed on GitHub's Windows Server 2025 runner, as
// admin, after adding the rules the warning prints and a few others, cut to
// one rule of each kind: a block rule for a rho, an allow rule limited to a
// local address and an interface type, one limited to a service, the
// printed port rule, a Store app's rule (any port, no program, limited by
// its owner), Hyper-V's `RPC,` ports as printed, Remote Desktop's, one from
// the local subnet, and a rule with every kind of port and address entry,
// whose ports and addresses an earlier run printed, before the script read
// what narrows a rule, with a whole-width IPv6 prefix added. Its network
// and the program of the process it named, a `ping`, are as later runs
// printed them. A standard user's reads printed the same.
const READING: &str = r#"{"modify_state":0,"networks":[{"category":0,"addresses":["fe80::1ec3:ad82:4acb:ea27%14","10.1.1.211"]}],"bridge_program":"C:\\Windows\\system32\\PING.EXE","profiles":[{"default_inbound":0,"block_all":false,"type":1,"enabled":true},{"default_inbound":0,"block_all":false,"type":2,"enabled":true},{"default_inbound":0,"block_all":false,"type":4,"enabled":true}],"rules":[
{"action":0,"protocol":6,"local_ports":"*","remote_addresses":"*","profiles":4,"program":"C:\\Users\\me\\scoop\\apps\\rho\\current\\rho.exe","service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"48766","remote_addresses":"*","profiles":2147483647,"program":null,"service":null,"package":null,"local_addresses":"10.1.2.3-10.1.2.3","interface_types":"Wireless","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"48766","remote_addresses":"*","profiles":2147483647,"program":null,"service":"Spooler","package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"48766","remote_addresses":"100.64.0.0/255.192.0.0","profiles":2147483647,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":256,"local_ports":null,"remote_addresses":"*","profiles":3,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":"S-1-5-21-3844424287-2097225502-1594716964-500","local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"RPC,","remote_addresses":"*","profiles":2147483647,"program":"System","service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"3389","remote_addresses":"*","profiles":7,"program":"C:\\Windows\\system32\\svchost.exe","service":"termservice","package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":17,"local_ports":"7235","remote_addresses":"LocalSubnet","profiles":2147483647,"program":"C:\\Windows\\system32\\svchost.exe","service":"WlanSvc","package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"RPC,8000-9000,48767","remote_addresses":"LocalSubnet,10.0.0.0/255.0.0.0,100.75.0.0/255.255.0.0,192.168.1.1-192.168.1.20,172.16.5.4-172.16.5.4,fd7a:115c:a1e0::/48,fd7a:115c:a1e0::1/128","profiles":6,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null}
]}"#;

const ANY_PROFILE: u32 = 0x7FFF_FFFF;

/// An allow rule for every program, profile, port and address, which a test
/// narrows.
fn open_rule() -> Rule {
    Rule {
        action: Action::Allow,
        profiles: ANY_PROFILE,
        tcp: true,
        ports: Ports::Any,
        remote: Addresses::Any,
        local: Addresses::Any,
        program: None,
        narrowed: false,
    }
}

/// Ports covering only `port`.
fn port(port: u16) -> Ports {
    Ports::Only(std::iter::once(port..=port).collect())
}

fn addresses(low: &str, high: &str) -> std::ops::RangeInclusive<IpAddr> {
    low.parse().unwrap()..=high.parse().unwrap()
}

/// The firewall on for every profile, blocking what no rule allows, as on
/// the runners.
fn on_everywhere() -> Vec<OnProfile> {
    [Profile::Domain, Profile::Private, Profile::Public]
        .map(|profile| OnProfile {
            profile,
            blocks_unlisted: true,
            blocks_all: false,
        })
        .to_vec()
}

// Covers: what the runners printed reads as the typed firewall: each
// profile, each network with its addresses (a link-local one with its zone
// left out), the bridge's program, ports and addresses in every form
// Windows printed (a subnet with its mask, a range, a lone address as a
// range, IPv6 with a prefix, a whole-width one included), a port keyword
// such as `RPC` left out and an address one such as `LocalSubnet` noted as
// unknown, no ports as any, a rule's local addresses as its remote ones
// read, and a rule limited to a service, an owner or an interface type as
// narrowed.
// Owner: Windows Firewall parser (pure).
#[test]
fn the_runners_reading_parses_as_printed() {
    let expected = Firewall {
        on: on_everywhere(),
        networks: vec![Network {
            profile: Profile::Public,
            addresses: vec!["10.1.1.211".parse().unwrap()],
        }],
        bridge_program: Some(PathBuf::from(r"C:\Windows\system32\PING.EXE")),
        rules: vec![
            Rule {
                action: Action::Block,
                profiles: 4,
                program: Some(PathBuf::from(r"C:\Users\me\scoop\apps\rho\current\rho.exe")),
                ..open_rule()
            },
            Rule {
                ports: port(48766),
                local: Addresses::Only {
                    ranges: vec![addresses("10.1.2.3", "10.1.2.3")],
                    unknown: false,
                },
                narrowed: true,
                ..open_rule()
            },
            Rule {
                ports: port(48766),
                narrowed: true,
                ..open_rule()
            },
            Rule {
                ports: port(48766),
                remote: Addresses::Only {
                    ranges: vec![addresses("100.64.0.0", "100.127.255.255")],
                    unknown: false,
                },
                ..open_rule()
            },
            Rule {
                profiles: 3,
                narrowed: true,
                ..open_rule()
            },
            Rule {
                ports: Ports::Only(Vec::new()),
                program: Some(PathBuf::from("System")),
                ..open_rule()
            },
            Rule {
                profiles: 7,
                ports: port(3389),
                program: Some(PathBuf::from(r"C:\Windows\system32\svchost.exe")),
                narrowed: true,
                ..open_rule()
            },
            Rule {
                tcp: false,
                ports: port(7235),
                remote: Addresses::Only {
                    ranges: Vec::new(),
                    unknown: true,
                },
                program: Some(PathBuf::from(r"C:\Windows\system32\svchost.exe")),
                narrowed: true,
                ..open_rule()
            },
            Rule {
                profiles: 6,
                ports: Ports::Only(vec![8000..=9000, 48767..=48767]),
                remote: Addresses::Only {
                    unknown: true,
                    ranges: vec![
                        addresses("10.0.0.0", "10.255.255.255"),
                        addresses("100.75.0.0", "100.75.255.255"),
                        addresses("192.168.1.1", "192.168.1.20"),
                        addresses("172.16.5.4", "172.16.5.4"),
                        addresses(
                            "fd7a:115c:a1e0::",
                            "fd7a:115c:a1e0:ffff:ffff:ffff:ffff:ffff",
                        ),
                        addresses("fd7a:115c:a1e0::1", "fd7a:115c:a1e0::1"),
                    ],
                },
                ..open_rule()
            },
        ],
    };
    assert_eq!(parse(READING).ok(), Some(Reading::Local(expected)));
}

// Covers: the profile settings the runner printed after turning on "block
// all" for Domain, a default of allow for Private and the firewall off for
// Public read as such; a value never measured reads as unrecognized rather
// than as letting connections in; Group Policy overriding local rules,
// under which the printed rule would not apply, reads as such; and "block
// all" on for a current profile, which Windows also reports in the modify
// state, reads as local rules.
// Owner: Windows Firewall parser (pure).
#[test]
fn profiles_and_policy_read_as_printed_and_unknown_values_as_errors() {
    let reading = |profiles: &str, rules: &str| {
        format!(
            r#"{{"modify_state":0,"networks":[{{"category":1,"addresses":["100.75.1.2"]}}],"bridge_program":null,"profiles":{profiles},"rules":{rules}}}"#
        )
    };
    let toggled = r#"[{"default_inbound":0,"block_all":true,"type":1,"enabled":true},{"default_inbound":1,"block_all":false,"type":2,"enabled":true},{"default_inbound":0,"block_all":false,"type":4,"enabled":false}]"#;
    let block_rule = r#"[{"action":0,"protocol":6,"local_ports":"*","remote_addresses":"*","profiles":4,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null}]"#;
    let toggled_firewall = Firewall {
        on: vec![
            OnProfile {
                profile: Profile::Domain,
                blocks_unlisted: true,
                blocks_all: true,
            },
            OnProfile {
                profile: Profile::Private,
                blocks_unlisted: false,
                blocks_all: false,
            },
        ],
        rules: Vec::new(),
        networks: vec![Network {
            profile: Profile::Private,
            addresses: vec!["100.75.1.2".parse().unwrap()],
        }],
        bridge_program: None,
    };
    assert_eq!(
        [
            parse(&reading(toggled, "[]")),
            parse(&reading(
                &toggled.replace(r#""default_inbound":1"#, r#""default_inbound":2"#),
                "[]"
            )),
            parse(&reading(
                toggled,
                &block_rule.replace(r#""action":0"#, r#""action":2"#)
            )),
            parse(&reading(
                &toggled.replace(r#""type":4"#, r#""type":8"#),
                "[]"
            )),
            parse(&reading(toggled, "[]").replace(r#""category":1"#, r#""category":3"#)),
            parse("Get-NetFirewallProfile : Access is denied."),
        ]
        .map(Result::ok),
        [
            Some(Reading::Local(toggled_firewall.clone())),
            None,
            None,
            None,
            None,
            None,
        ]
    );
    let modify_state =
        |state| parse(&reading(toggled, "[]").replace(r#""modify_state":0"#, state)).ok();
    assert_eq!(
        [
            r#""modify_state":1"#,
            r#""modify_state":2"#,
            r#""modify_state":3"#
        ]
        .map(modify_state),
        [
            Some(Reading::ManagedByPolicy),
            Some(Reading::Local(toggled_firewall)),
            None,
        ]
    );
}

// Covers: the verdict follows Windows' rules: off lets everything in; on, a
// connection needs an allow rule covering TCP to the bridge's port from its
// network, for every program or the bridge's own, unless the profile lets
// in what no rule names; a block rule for the bridge's program beats any
// allow; "block all" drops even allowed connections; a narrowed allow rule,
// such as a Store app's, never counts; a rule limited to local addresses
// applies when they hold the bridge's, as NetBird's and Tailscale's own
// rules for their address do, and not when they don't, a block rule
// included; only the profile of the bridge's network counts, as with rules
// Windows' prompt leaves, or every profile when no network holds its
// address; an address keyword such as `LocalSubnet`, whose reach is not
// known, never allows and always blocks, among remote or local addresses;
// and a bridge on loopback, which no firewall filters, is let in.
// Owner: Windows Firewall verdict (pure).
#[test]
fn the_verdict_follows_windows_rules() {
    let overlay = SocketAddr::from(([100, 75, 1, 2], 8766));
    let lan = SocketAddr::from(([192, 168, 1, 20], 8766));
    let copy = |name: &str| PathBuf::from(format!(r"C:\Users\me\.rho\daemon\bridge-bin\{name}"));
    let bridge = copy("rho-48211968-1765440000000000000.exe");
    let earlier = copy("rho-48100352-1764000000000000000.exe");
    let svchost = || Some(PathBuf::from(r"C:\Windows\system32\svchost.exe"));
    let only = |ranges| Addresses::Only {
        ranges,
        unknown: false,
    };
    let local_subnet = Addresses::Only {
        ranges: Vec::new(),
        unknown: true,
    };
    let port_rule = Rule {
        ports: port(8766),
        remote: only(vec![addresses("100.64.0.0", "100.127.255.255")]),
        ..open_rule()
    };
    let for_program = |action, profiles, program: &PathBuf| Rule {
        action,
        profiles,
        program: Some(program.clone()),
        ..open_rule()
    };
    let bridge_block = for_program(Action::Block, ANY_PROFILE, &bridge);
    let network = |profile, address: SocketAddr| Network {
        profile,
        addresses: vec![address.ip()],
    };
    let only_in = |profile, blocks_unlisted, blocks_all| {
        vec![OnProfile {
            profile,
            blocks_unlisted,
            blocks_all,
        }]
    };
    let firewall = |on, rules, networks| Firewall {
        on,
        rules,
        networks,
        bridge_program: Some(bridge.clone()),
    };
    // The firewall on everywhere, as on the runners, the bridge on an
    // overlay address no network this machine is on reports, and its
    // program known.
    let on = |rules| verdict(&firewall(on_everywhere(), rules, Vec::new()), overlay);
    let unallowed = |profiles: &[Profile]| Verdict {
        unallowed: profiles.to_vec(),
        ..Verdict::default()
    };
    let all = [Profile::Domain, Profile::Private, Profile::Public];
    // An allow rule for Private and a block rule for Public, as answers to
    // Windows' prompt on networks of each kind can leave.
    let prompted = vec![
        for_program(Action::Allow, 2, &bridge),
        for_program(Action::Block, 4, &bridge),
    ];
    let cases = [
        (
            "off",
            verdict(
                &firewall(Vec::new(), vec![bridge_block.clone()], Vec::new()),
                overlay,
            ),
            Verdict::default(),
        ),
        ("no rule", on(Vec::new()), unallowed(&all)),
        (
            "the printed port rule",
            on(vec![port_rule.clone()]),
            Verdict::default(),
        ),
        (
            "a rule for Public only",
            on(vec![Rule {
                profiles: 4,
                ..port_rule.clone()
            }]),
            unallowed(&[Profile::Domain, Profile::Private]),
        ),
        (
            "other ports",
            on(vec![Rule {
                ports: Ports::Only(vec![8000..=8765, 8767..=9000]),
                ..port_rule.clone()
            }]),
            unallowed(&all),
        ),
        (
            "UDP only",
            on(vec![Rule {
                tcp: false,
                ..port_rule.clone()
            }]),
            unallowed(&all),
        ),
        (
            "a NetBird network's range",
            on(vec![Rule {
                remote: only(vec![addresses("100.75.0.0", "100.75.255.255")]),
                ..port_rule.clone()
            }]),
            Verdict::default(),
        ),
        (
            "a range without this machine",
            on(vec![Rule {
                remote: only(vec![addresses("100.76.0.0", "100.76.255.255")]),
                ..port_rule.clone()
            }]),
            unallowed(&all),
        ),
        (
            "an allow rule from only the local subnet",
            on(vec![Rule {
                remote: local_subnet.clone(),
                ..port_rule.clone()
            }]),
            unallowed(&all),
        ),
        (
            "a block rule for the bridge's program from only the local subnet",
            on(vec![
                port_rule.clone(),
                Rule {
                    remote: local_subnet.clone(),
                    ..bridge_block.clone()
                },
            ]),
            Verdict {
                rho_blocked: all.to_vec(),
                ..Verdict::default()
            },
        ),
        (
            "the printed rule for a LAN",
            verdict(
                &firewall(
                    on_everywhere(),
                    vec![Rule {
                        ports: port(8766),
                        remote: only(vec![addresses("192.168.0.0", "192.168.255.255")]),
                        ..open_rule()
                    }],
                    Vec::new(),
                ),
                lan,
            ),
            Verdict::default(),
        ),
        (
            "a narrowed allow-all, as a Store app's",
            on(vec![Rule {
                narrowed: true,
                ..open_rule()
            }]),
            unallowed(&all),
        ),
        (
            "NetBird's rule: any program and port, local address the bridge's",
            on(vec![Rule {
                local: only(vec![addresses("100.75.1.2", "100.75.1.2")]),
                ..open_rule()
            }]),
            Verdict::default(),
        ),
        (
            "an allow rule on a local subnet holding the bridge's address",
            on(vec![Rule {
                local: only(vec![addresses("100.75.0.0", "100.75.255.255")]),
                ..open_rule()
            }]),
            Verdict::default(),
        ),
        (
            "an allow rule on another local address",
            on(vec![Rule {
                local: only(vec![addresses("100.75.1.3", "100.75.1.3")]),
                ..open_rule()
            }]),
            unallowed(&all),
        ),
        (
            "an allow rule on a local address keyword",
            on(vec![Rule {
                local: local_subnet.clone(),
                ..open_rule()
            }]),
            unallowed(&all),
        ),
        (
            "Tailscale's rule: local address the bridge's, Private and Domain, its network Private",
            verdict(
                &firewall(
                    on_everywhere(),
                    vec![Rule {
                        profiles: 3,
                        local: only(vec![addresses("100.75.1.2", "100.75.1.2")]),
                        ..open_rule()
                    }],
                    vec![network(Profile::Private, overlay)],
                ),
                overlay,
            ),
            Verdict::default(),
        ),
        (
            "a block rule for the bridge's program on another local address",
            on(vec![
                port_rule.clone(),
                Rule {
                    local: only(vec![addresses("10.1.2.3", "10.1.2.3")]),
                    ..bridge_block.clone()
                },
            ]),
            Verdict::default(),
        ),
        (
            "a block rule for the bridge's program on a local address keyword",
            on(vec![
                port_rule.clone(),
                Rule {
                    local: local_subnet.clone(),
                    ..bridge_block.clone()
                },
            ]),
            Verdict {
                rho_blocked: all.to_vec(),
                ..Verdict::default()
            },
        ),
        (
            "an allow rule for the bridge's program",
            on(vec![for_program(Action::Allow, ANY_PROFILE, &bridge)]),
            Verdict::default(),
        ),
        (
            "an allow rule for an earlier copy",
            on(vec![for_program(Action::Allow, ANY_PROFILE, &earlier)]),
            unallowed(&all),
        ),
        (
            "an allow rule for a rho, the bridge's program unknown",
            verdict(
                &Firewall {
                    bridge_program: None,
                    ..firewall(
                        on_everywhere(),
                        vec![for_program(Action::Allow, ANY_PROFILE, &earlier)],
                        Vec::new(),
                    )
                },
                overlay,
            ),
            Verdict::default(),
        ),
        (
            "an allow rule for another program",
            on(vec![Rule {
                program: svchost(),
                ..open_rule()
            }]),
            unallowed(&all),
        ),
        (
            "a block rule for the bridge's program beats the port rule",
            on(vec![
                port_rule.clone(),
                Rule {
                    profiles: 6,
                    ..bridge_block.clone()
                },
            ]),
            Verdict {
                rho_blocked: vec![Profile::Private, Profile::Public],
                ..Verdict::default()
            },
        ),
        (
            "a block rule for an earlier copy",
            on(vec![
                port_rule.clone(),
                for_program(Action::Block, ANY_PROFILE, &earlier),
            ]),
            Verdict::default(),
        ),
        (
            "Private allowed and Public blocked, the bridge's network Private",
            verdict(
                &firewall(
                    on_everywhere(),
                    prompted.clone(),
                    vec![
                        network(Profile::Private, overlay),
                        network(Profile::Public, lan),
                    ],
                ),
                overlay,
            ),
            Verdict::default(),
        ),
        (
            "Private allowed and Public blocked, the bridge's network Public",
            verdict(
                &firewall(
                    on_everywhere(),
                    prompted.clone(),
                    vec![network(Profile::Public, overlay)],
                ),
                overlay,
            ),
            Verdict {
                unallowed: vec![Profile::Public],
                rho_blocked: vec![Profile::Public],
                ..Verdict::default()
            },
        ),
        (
            "a default of allow, with a block rule for the bridge's program",
            verdict(
                &firewall(
                    only_in(Profile::Private, false, false),
                    vec![bridge_block.clone()],
                    Vec::new(),
                ),
                overlay,
            ),
            Verdict {
                rho_blocked: vec![Profile::Private],
                ..Verdict::default()
            },
        ),
        (
            "block all, with the port rule",
            verdict(
                &firewall(
                    only_in(Profile::Public, true, true),
                    vec![port_rule.clone()],
                    Vec::new(),
                ),
                overlay,
            ),
            Verdict {
                blocks_all: vec![Profile::Public],
                ..Verdict::default()
            },
        ),
        (
            "loopback",
            verdict(
                &firewall(on_everywhere(), vec![bridge_block.clone()], Vec::new()),
                SocketAddr::from(([127, 0, 0, 1], 8766)),
            ),
            Verdict::default(),
        ),
    ];
    for (name, verdict, expected) in cases {
        assert_eq!(verdict, expected, "{name}");
    }
}

// Covers: a program is named as a rho exactly when the printed removal
// command's `-match '\\rho(-\d+--?\d+)?\.exe$'` matches it: any case, any
// folder, the bridge's copies, one with a negative time included; not a
// program in a folder named so, one merely containing "rho", nor
// `install.ps1`'s renamed old rho.
// Owner: Windows Firewall verdict (pure).
#[test]
fn rho_programs_are_those_the_removal_command_matches() {
    let named: Vec<_> = [
        r"C:\Users\me\scoop\apps\rho\current\rho.exe",
        r"C:\Users\me\.rho\daemon\bridge-bin\rho-48211968-1765440000000000000.exe",
        r"C:\Users\me\AppData\Local\Programs\Rho\RHO.EXE",
        r"C:\Users\me\.rho\daemon\bridge-bin\rho-48211968--12.exe",
        r"C:\rho-tools\some-tool.exe",
        r"C:\rho-1-2\tool.exe",
        r"C:\tools\rhombus.exe",
        r"C:\Users\me\.local\bin\rho.old-1.exe",
        r"C:\Users\me\scoop\apps\rho\current\rho.exe.old",
        r"C:\tools\pyrho.exe",
        r"C:\tools\rho-1.exe",
        r"C:\tools\rho-nightly-1.exe",
        "rho.exe",
        "System",
    ]
    .into_iter()
    .map(|program| names_rho(Path::new(program)))
    .collect();
    assert_eq!(
        named,
        [
            true, true, true, true, false, false, false, false, false, false, false, false, false,
            false
        ]
    );
}

/// The commands a warning holds, as the backticked spans in it.
fn commands(warning: &str) -> Vec<String> {
    warning
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

// Covers: each blocking verdict's warning holds the commands that fix it,
// in order, as a person pastes them into an elevated PowerShell: the port
// rule from the overlay's range (from the private range a bridge on
// another address is in), the removal of rho's block rules, and turning
// "block all" off for the profiles it is on in; a firewall that lets
// connections in says nothing.
// Owner: Windows Firewall warning (pure).
#[test]
fn each_warning_names_the_commands_that_fix_it() {
    let overlay = SocketAddr::from(([100, 75, 1, 2], 8767));
    let lan = SocketAddr::from(([192, 168, 1, 20], 8766));
    let allow = |port: u16, remote: &str| {
        format!("New-NetFirewallRule -DisplayName \"rho bridge\" -Direction Inbound -Protocol TCP -LocalPort {port} -RemoteAddress {remote} -Action Allow -Profile Any")
    };
    let remove = r"Get-NetFirewallApplicationFilter | Where-Object Program -match '\\rho(-\d+--?\d+)?\.exe$' | Get-NetFirewallRule | Where-Object { $_.Action -eq 'Block' -and $_.Direction -eq 'Inbound' } | Remove-NetFirewallRule".to_owned();
    let everything = Verdict {
        unallowed: vec![Profile::Public],
        rho_blocked: vec![Profile::Private, Profile::Public],
        blocks_all: vec![Profile::Domain, Profile::Public],
    };
    let cases = [
        (Verdict::default(), overlay, None),
        (
            Verdict {
                unallowed: vec![Profile::Public],
                ..Verdict::default()
            },
            overlay,
            Some(vec![allow(8767, "100.64.0.0/10")]),
        ),
        (
            Verdict {
                unallowed: vec![Profile::Private],
                ..Verdict::default()
            },
            lan,
            Some(vec![allow(8766, "192.168.0.0/16")]),
        ),
        (
            everything,
            overlay,
            Some(vec![
                allow(8767, "100.64.0.0/10"),
                remove,
                "Set-NetFirewallProfile -Profile Domain,Public -AllowInboundRules True".to_owned(),
            ]),
        ),
    ];
    for (verdict, listen, expected) in cases {
        assert_eq!(
            warning(&verdict, listen).as_deref().map(commands),
            expected,
            "{verdict:?}"
        );
    }
}

// Covers: this Windows' firewall and networks read, as the user the tests
// run as, with the program of the process named (this test's), so the check
// works on the Windows the tests run on, not only on the captured text.
// Then, on a GitHub-hosted runner, whose firewall is on with no rule for
// the bridge's port, the warning says so; a rule as NetBird adds for its
// own address (any program, port and profile, limited to the local address
// the bridge listens on), added as NetBird does, reads as such and clears
// it, and removed, leaves it as before; and running the port rule it
// prints, exactly as printed, clears it; with a block rule for a rho added,
// it says so, and running the removal it prints clears that; and with
// "block all" turned on for Public, it says so (the modify state Windows
// reports then reading as local rules, not Group Policy), and running the
// command it prints clears that. The changes are the test's own setup,
// which needs the admin such a runner is, and are undone when the test
// ends; elsewhere the test only reads.
// Owner: Windows Firewall probe (Windows CI).
#[cfg(windows)]
#[tokio::test]
async fn this_windows_firewall_reads_and_each_printed_command_clears_its_warning() {
    let read = |bridge_pid| async move {
        match super::probe::read(bridge_pid, PROBE_TEST_TIMEOUT)
            .await
            .expect("the firewall reads")
        {
            Reading::Local(firewall) => firewall,
            Reading::ManagedByPolicy => panic!("no Group Policy manages the firewall here"),
        }
    };
    let firewall = read(Some(std::process::id())).await;
    let this_test = std::env::current_exe().expect("this test's path");
    assert!(
        firewall
            .bridge_program
            .as_deref()
            .is_some_and(|program| program
                .to_string_lossy()
                .eq_ignore_ascii_case(&this_test.to_string_lossy())),
        "{:?} is not {this_test:?}",
        firewall.bridge_program
    );
    assert!(!firewall.networks.is_empty(), "{firewall:?}");
    if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
        eprintln!("not adding a firewall rule: only a GitHub-hosted runner is the admin of a machine thrown away after");
        return;
    }
    // A port no runner rule covers, on an overlay address no network here
    // has, so every profile counts.
    let listen = SocketAddr::from(([100, 101, 102, 103], 48766));
    let before = warning(&verdict(&firewall, listen), listen)
        .expect("the runner's firewall blocks the port");

    // NetBird's `WindowsInterfaceAllower` (client/firewall/uspfilter/
    // interface_allower_windows.go) adds this rule for its address.
    let netbird = Undo("netsh advfirewall firewall delete rule name=rho-test-netbird".to_owned());
    powershell(&format!(
        "netsh advfirewall firewall add rule name=rho-test-netbird dir=in action=allow profile=any localip={}",
        listen.ip()
    ))
    .expect("the NetBird-style rule is added");
    let with_netbird = read(None).await;
    let netbird_rule = Rule {
        local: Addresses::Only {
            ranges: vec![listen.ip()..=listen.ip()],
            unknown: false,
        },
        ..open_rule()
    };
    assert!(
        with_netbird.rules.contains(&netbird_rule),
        "{netbird_rule:?} is not among {:?}",
        with_netbird.rules
    );
    assert_eq!(warning(&verdict(&with_netbird, listen), listen), None);
    drop(netbird);
    // Gone again, so it can't make what follows pass.
    assert_eq!(
        warning(&verdict(&read(None).await, listen), listen),
        Some(before.clone())
    );

    let [allow] = commands(&before)
        .try_into()
        .expect("only the port rule is printed");
    let _rule = Undo(format!(
        "Get-NetFirewallRule -DisplayName 'rho bridge' | Where-Object {{ ($_ | Get-NetFirewallPortFilter).LocalPort -eq '{}' }} | Remove-NetFirewallRule",
        listen.port()
    ));
    powershell(&allow).expect("the printed rule is added");
    assert_eq!(warning(&verdict(&read(None).await, listen), listen), None);

    // As Windows writes at a first unallowed listen, for a copy of rho;
    // with the bridge's program unknown, as for any rho.
    let block = r"C:\rho-test\rho-1-2.exe";
    let _block = Undo(format!(
        "Get-NetFirewallApplicationFilter | Where-Object Program -eq '{block}' | Get-NetFirewallRule | Remove-NetFirewallRule"
    ));
    powershell(&format!(
        "New-NetFirewallRule -DisplayName 'rho test block' -Direction Inbound -Program '{block}' -Action Block | Out-Null"
    ))
    .expect("the test's block rule is added");
    let blocked = warning(&verdict(&read(None).await, listen), listen)
        .expect("the block rule beats the port rule");
    let [remove] = commands(&blocked)
        .try_into()
        .expect("only the removal is printed");
    powershell(&remove).expect("the printed removal runs");
    assert_eq!(warning(&verdict(&read(None).await, listen), listen), None);

    // Fresh Windows leaves it not configured, which lets allowed
    // connections in.
    let _block_all =
        Undo("Set-NetFirewallProfile -Profile Public -AllowInboundRules NotConfigured".to_owned());
    powershell("Set-NetFirewallProfile -Profile Public -AllowInboundRules False")
        .expect("block all is turned on");
    let blocks_all = warning(&verdict(&read(None).await, listen), listen)
        .expect("block all beats the port rule");
    let [allow_rules] = commands(&blocks_all)
        .try_into()
        .expect("only turning block all off is printed");
    powershell(&allow_rules).expect("the printed command runs");
    assert_eq!(warning(&verdict(&read(None).await, listen), listen), None);
}

/// How long a test's read may take, longer than the product's tripwire:
/// it runs beside a shard's other tests, which slow PowerShell's start.
#[cfg(windows)]
const PROBE_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Runs its PowerShell command, which undoes a change the test made to
/// the firewall, when dropped.
#[cfg(windows)]
struct Undo(String);

#[cfg(windows)]
impl Drop for Undo {
    fn drop(&mut self) {
        // No panic here: one while a failed assertion unwinds aborts the
        // whole test binary.
        if let Err(error) = powershell(&self.0) {
            eprintln!("could not undo the test's firewall change: {error}");
        }
    }
}

/// Runs `command` in Windows PowerShell.
#[cfg(windows)]
fn powershell(command: &str) -> Result<(), String> {
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        .env_remove("PSModulePath")
        .status()
        .map_err(|error| format!("{command}: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("{command}: {status}"))
}
