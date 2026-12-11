use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use pretty_assertions::assert_eq;

use super::{
    names_rho, read::parse, verdict, warning, Action, Firewall, OnProfile, Ports, Profile, Remote,
    Rule, Verdict,
};

// What `READ_SCRIPT` printed on GitHub's Windows Server 2025 runner, as
// admin, after adding the rules the warning prints and a few others, cut to
// one rule of each kind: a block rule for a rho, an allow rule limited to a
// local address and an interface type, one limited to a service, the
// printed port rule, a Store app's rule (any port, no program, limited by
// its owner), Hyper-V's `RPC,` ports as printed, Remote Desktop's, one from
// the local subnet, and a rule with every kind of port and address entry,
// whose ports and addresses an earlier run printed, before the script read
// what narrows a rule. A standard user's read printed the same.
const READING: &str = r#"{"profiles":[{"default_inbound":0,"block_all":false,"type":1,"enabled":true},{"default_inbound":0,"block_all":false,"type":2,"enabled":true},{"default_inbound":0,"block_all":false,"type":4,"enabled":true}],"rules":[
{"action":0,"protocol":6,"local_ports":"*","remote_addresses":"*","profiles":4,"program":"C:\\Users\\me\\scoop\\apps\\rho\\current\\rho.exe","service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"48766","remote_addresses":"*","profiles":2147483647,"program":null,"service":null,"package":null,"local_addresses":"10.1.2.3-10.1.2.3","interface_types":"Wireless","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"48766","remote_addresses":"*","profiles":2147483647,"program":null,"service":"Spooler","package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"48766","remote_addresses":"100.64.0.0/255.192.0.0","profiles":2147483647,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":256,"local_ports":null,"remote_addresses":"*","profiles":3,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":"S-1-5-21-3844424287-2097225502-1594716964-500","local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"RPC,","remote_addresses":"*","profiles":2147483647,"program":"System","service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"3389","remote_addresses":"*","profiles":7,"program":"C:\\Windows\\system32\\svchost.exe","service":"termservice","package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":17,"local_ports":"7235","remote_addresses":"LocalSubnet","profiles":2147483647,"program":"C:\\Windows\\system32\\svchost.exe","service":"WlanSvc","package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null},
{"action":1,"protocol":6,"local_ports":"RPC,8000-9000,48767","remote_addresses":"LocalSubnet,10.0.0.0/255.0.0.0,100.75.0.0/255.255.0.0,192.168.1.1-192.168.1.20,172.16.5.4-172.16.5.4,fd7a:115c:a1e0::/48","profiles":6,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null}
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
        remote: Remote::Any,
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
// profile, ports and addresses in every form Windows printed (a subnet
// with its mask, a range, a lone address as a range, IPv6 with a prefix,
// `LocalSubnet`), keywords such as `RPC` left out, no ports as any, and a
// rule limited to a service, an owner, a local address or an interface
// type as narrowed.
// Owner: Windows Firewall parser (pure).
#[test]
fn the_runners_reading_parses_as_printed() {
    let all: Vec<_> = on_everywhere();
    let only = |ranges| Ports::Only(ranges);
    let expected = Firewall {
        on: all,
        rules: vec![
            Rule {
                action: Action::Block,
                profiles: 4,
                program: Some(PathBuf::from(r"C:\Users\me\scoop\apps\rho\current\rho.exe")),
                ..open_rule()
            },
            Rule {
                ports: port(48766),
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
                remote: Remote::Only {
                    local_subnet: false,
                    ranges: vec![addresses("100.64.0.0", "100.127.255.255")],
                },
                ..open_rule()
            },
            Rule {
                profiles: 3,
                narrowed: true,
                ..open_rule()
            },
            Rule {
                ports: only(Vec::new()),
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
                remote: Remote::Only {
                    local_subnet: true,
                    ranges: Vec::new(),
                },
                program: Some(PathBuf::from(r"C:\Windows\system32\svchost.exe")),
                narrowed: true,
                ..open_rule()
            },
            Rule {
                profiles: 6,
                ports: only(vec![8000..=9000, 48767..=48767]),
                remote: Remote::Only {
                    local_subnet: true,
                    ranges: vec![
                        addresses("10.0.0.0", "10.255.255.255"),
                        addresses("100.75.0.0", "100.75.255.255"),
                        addresses("192.168.1.1", "192.168.1.20"),
                        addresses("172.16.5.4", "172.16.5.4"),
                        addresses(
                            "fd7a:115c:a1e0::",
                            "fd7a:115c:a1e0:ffff:ffff:ffff:ffff:ffff",
                        ),
                    ],
                },
                ..open_rule()
            },
        ],
    };
    assert_eq!(parse(READING), Some(expected));
}

// Covers: the profile settings the runner printed after turning on "block
// all" for Domain, a default of allow for Private and the firewall off for
// Public read as such, and a value never measured reads as unrecognized
// rather than as letting connections in.
// Owner: Windows Firewall parser (pure).
#[test]
fn profiles_read_as_printed_and_unknown_values_as_none() {
    let reading =
        |profiles: &str, rules: &str| format!(r#"{{"profiles":{profiles},"rules":{rules}}}"#);
    let toggled = r#"[{"default_inbound":0,"block_all":true,"type":1,"enabled":true},{"default_inbound":1,"block_all":false,"type":2,"enabled":true},{"default_inbound":0,"block_all":false,"type":4,"enabled":false}]"#;
    let block_rule = r#"[{"action":0,"protocol":6,"local_ports":"*","remote_addresses":"*","profiles":4,"program":null,"service":null,"package":null,"local_addresses":"*","interface_types":"All","interfaces":false,"user_owner":null,"local_users":null,"remote_users":null,"remote_machines":null}]"#;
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
            parse("Get-NetFirewallProfile : Access is denied."),
        ],
        [
            Some(Firewall {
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
            }),
            None,
            None,
            None,
            None,
        ]
    );
}

// Covers: the verdict follows Windows' rules: off lets everything in; on,
// a connection needs an allow rule covering TCP to the bridge's port from
// its network, for every program or the bridge's own, unless the profile
// lets in what no rule names; a block rule for a rho beats any allow;
// "block all" drops even allowed connections; a narrowed allow rule, such
// as a Store app's, never counts; and a bridge on loopback, which no
// firewall filters, is let in.
// Owner: Windows Firewall verdict (pure).
#[test]
fn the_verdict_follows_windows_rules() {
    let overlay = SocketAddr::from(([100, 75, 1, 2], 8766));
    let rho = Path::new(r"C:\Users\me\scoop\apps\rho\current\rho.exe");
    let svchost = || Some(PathBuf::from(r"C:\Windows\system32\svchost.exe"));
    let from = |ranges| Remote::Only {
        local_subnet: false,
        ranges,
    };
    let port_rule = Rule {
        ports: port(8766),
        remote: from(vec![addresses("100.64.0.0", "100.127.255.255")]),
        ..open_rule()
    };
    let rho_block = Rule {
        action: Action::Block,
        program: Some(PathBuf::from(
            r"C:\Users\me\.rho\daemon\bridge-bin\rho-48211968-1765440000000000000.exe",
        )),
        ..open_rule()
    };
    let only_in = |profile, blocks_unlisted, blocks_all| {
        vec![OnProfile {
            profile,
            blocks_unlisted,
            blocks_all,
        }]
    };
    let check =
        |on: Vec<OnProfile>, rules: Vec<Rule>, listen| verdict(&Firewall { on, rules }, listen);
    // The firewall on everywhere, as on the runners, and the bridge on an
    // overlay address.
    let on = |rules| check(on_everywhere(), rules, overlay);
    let unallowed = |profiles: &[Profile]| Verdict {
        unallowed: profiles.to_vec(),
        ..Verdict::default()
    };
    let all = [Profile::Domain, Profile::Private, Profile::Public];
    let cases = [
        (
            "off",
            check(Vec::new(), vec![rho_block.clone()], overlay),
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
                remote: from(vec![addresses("100.75.0.0", "100.75.255.255")]),
                ..port_rule.clone()
            }]),
            Verdict::default(),
        ),
        (
            "a range without this machine",
            on(vec![Rule {
                remote: from(vec![addresses("100.76.0.0", "100.76.255.255")]),
                ..port_rule.clone()
            }]),
            unallowed(&all),
        ),
        (
            "the local subnet",
            on(vec![Rule {
                remote: Remote::Only {
                    local_subnet: true,
                    ranges: Vec::new(),
                },
                ..port_rule.clone()
            }]),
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
            "an allow rule for a rho",
            on(vec![Rule {
                program: Some(rho.to_path_buf()),
                ..open_rule()
            }]),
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
            "a rho block rule beats the port rule",
            on(vec![
                port_rule.clone(),
                Rule {
                    profiles: 6,
                    ..rho_block.clone()
                },
            ]),
            Verdict {
                rho_blocked: vec![Profile::Private, Profile::Public],
                ..Verdict::default()
            },
        ),
        (
            "a block rule for another program",
            on(vec![
                port_rule.clone(),
                Rule {
                    program: svchost(),
                    ..rho_block.clone()
                },
            ]),
            Verdict::default(),
        ),
        (
            "a default of allow, with a rho block rule",
            check(
                only_in(Profile::Private, false, false),
                vec![rho_block.clone()],
                overlay,
            ),
            Verdict {
                rho_blocked: vec![Profile::Private],
                ..Verdict::default()
            },
        ),
        (
            "block all, with the port rule",
            check(
                only_in(Profile::Public, true, true),
                vec![port_rule.clone()],
                overlay,
            ),
            Verdict {
                blocks_all: vec![Profile::Public],
                ..Verdict::default()
            },
        ),
        (
            "loopback",
            check(
                on_everywhere(),
                vec![rho_block.clone()],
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
// command's `-like '*\rho.exe'` or `-like '*\rho-*-*.exe'` matches it: any
// case, any folder, the bridge's copies, and, as `*` spans folders, a
// folder named so; not a program merely containing "rho", nor
// `install.ps1`'s renamed old rho.
// Owner: Windows Firewall verdict (pure).
#[test]
fn rho_programs_are_those_the_removal_command_matches() {
    let named: Vec<_> = [
        r"C:\Users\me\scoop\apps\rho\current\rho.exe",
        r"C:\Users\me\.rho\daemon\bridge-bin\rho-48211968-1765440000000000000.exe",
        r"C:\Users\me\AppData\Local\Programs\Rho\RHO.EXE",
        r"C:\rho-tools\some-tool.exe",
        r"C:\tools\rhombus.exe",
        r"C:\Users\me\.local\bin\rho.old-1.exe",
        r"C:\Users\me\scoop\apps\rho\current\rho.exe.old",
        r"C:\tools\pyrho.exe",
        r"C:\tools\rho-1.exe",
        "System",
    ]
    .into_iter()
    .map(|program| names_rho(Path::new(program)))
    .collect();
    assert_eq!(
        named,
        [true, true, true, true, false, false, false, false, false, false]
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
// rule from the overlay's range (from the local subnet for a bridge on
// another private address), the removal of rho's block rules, and turning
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
    let remove = r"Get-NetFirewallApplicationFilter | Where-Object { $_.Program -like '*\rho.exe' -or $_.Program -like '*\rho-*-*.exe' } | Get-NetFirewallRule | Where-Object Action -eq Block | Remove-NetFirewallRule".to_owned();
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
            Some(vec![allow(8766, "LocalSubnet")]),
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

// Covers: this Windows' firewall reads, as the user the tests run as, with
// what `READ_SCRIPT` prints parsing as the firewall on for some profile, so
// the check works on the Windows the tests run on, not only on the
// captured text.
// Owner: Windows Firewall probe (Windows CI).
#[cfg(windows)]
#[tokio::test]
async fn this_windows_firewall_reads() {
    let firewall = super::probe::read(PROBE_TEST_TIMEOUT)
        .await
        .expect("the firewall reads");
    assert!(!firewall.on.is_empty(), "{firewall:?}");
}

/// How long a test's read may take, longer than the product's tripwire:
/// these run beside a shard's other tests, which slow PowerShell's start.
#[cfg(windows)]
const PROBE_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

// Covers: on a runner whose firewall is on with no rule for the bridge's
// port, the warning says so, and running the port rule it prints, exactly
// as printed, clears it. The rule is the test's own setup, which needs the
// admin a CI runner is, and is removed when the test ends; elsewhere the
// test only reads.
// Owner: Windows Firewall probe (Windows CI).
#[cfg(windows)]
#[tokio::test]
async fn the_printed_port_rule_clears_the_warning() {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        eprintln!("skipped: adds a firewall rule, which only a CI runner's admin may");
        return;
    }
    // A port no runner rule covers, on an overlay address: the decision
    // reads the rules, so the address need not be this runner's.
    let listen = SocketAddr::from(([100, 101, 102, 103], 48766));
    let check = || async {
        let firewall = super::probe::read(PROBE_TEST_TIMEOUT)
            .await
            .expect("the firewall reads");
        warning(&verdict(&firewall, listen), listen)
    };
    let before = check()
        .await
        .expect("the runner's firewall blocks the port");
    let [allow] = commands(&before)
        .try_into()
        .expect("only the port rule is printed");
    let _rule = PortRule(listen.port());
    powershell(&allow);
    assert_eq!(check().await, None);
}

/// Removes the `rho bridge` rule for its port when dropped.
#[cfg(windows)]
struct PortRule(u16);

#[cfg(windows)]
impl Drop for PortRule {
    fn drop(&mut self) {
        powershell(&format!(
            "Get-NetFirewallRule -DisplayName 'rho bridge' | Where-Object {{ ($_ | Get-NetFirewallPortFilter).LocalPort -eq '{}' }} | Remove-NetFirewallRule",
            self.0
        ));
    }
}

#[cfg(windows)]
fn powershell(command: &str) {
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", command])
        .env_remove("PSModulePath")
        .status()
        .expect("powershell.exe runs");
    assert!(status.success(), "{command}: {status}");
}
