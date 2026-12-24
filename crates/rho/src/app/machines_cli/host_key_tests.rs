use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt as _},
    path::Path,
};

use pretty_assertions::assert_eq;

use super::{HostKeys, KeyLine, Refused, Settings};

const SHOWN: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIEIcKQvIW7kHhQZ3xLwRz8nNh0Q1mJvYk1mXl8q0a5d";
const OTHER: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEm0dHJhbmdlcmtleXRoYXRpc25vdHRoZXNhbWVhdGFs";
const NAME: &str = "[box.example]:2222";

/// A home folder, with an `ssh` that does with files what the real one
/// was seen to do: it writes the key the host shows, [`SHOWN`], to the
/// first `known_hosts` file unless an entry in another refuses it.
struct Home(tempfile::TempDir);

impl Home {
    /// `settings` are lines `ssh -G` prints first, so they win.
    fn new(settings: &str, known_hosts: Option<&str>) -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        let path = home.0.path();
        fs::create_dir(path.join(".ssh")).unwrap();
        if let Some(known) = known_hosts {
            fs::write(home.known_hosts(), known).unwrap();
        }
        let ssh = format!(
            r#"#!/bin/sh
if [ "$1" = -G ]; then
  cat <<'END'
{settings}
stricthostkeychecking ask
globalknownhostsfile {home}/system
userknownhostsfile {home}/.ssh/known_hosts {home}/.ssh/known_hosts2
END
  exit 0
fi
global=
for option; do
  case "$option" in
    UserKnownHostsFile=*) files=${{option#*=}} ;;
    GlobalKnownHostsFile=*) global=yes ;;
  esac
done
new=${{files%%\" *}}; new=${{new#\"}}; new=${{new%\"}}
if [ -z "$global" ] && grep -qsE '^(\[box.example\]:2222|\|1\||@revoked .*{revoked})' {home}/.ssh/known_hosts; then exit 255; fi
echo '{NAME} {SHOWN}' > "$new"
exit 255
"#,
            home = path.display(),
            revoked = SHOWN.replace('+', "\\+"),
        );
        let program = path.join("ssh");
        fs::write(&program, ssh).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        home
    }

    fn known_hosts(&self) -> std::path::PathBuf {
        self.0.path().join(".ssh/known_hosts")
    }

    fn keys(&self) -> HostKeys {
        HostKeys {
            ssh: self.0.path().join("ssh").into(),
            ssh_keygen: "ssh-keygen".into(),
            home: self.0.path().to_owned(),
        }
    }
}

// Covers: a key is offered only for a host listed nowhere, in a setup
// where it would go to the person's own default file; a changed key, a
// revoked one, one for a host with only a certificate authority or with
// another key revoked, and whatever can't be checked never are, and no
// file is written before the person said yes.
// Owner: the ssh host key check.
#[tokio::test]
async fn only_a_key_of_a_host_listed_nowhere_is_offered() {
    let offered = "offered";
    let cases = [
        ("", None, offered),
        ("", Some(format!("elsewhere {OTHER}\n")), offered),
        ("", Some(format!("{NAME} {OTHER}\n")), "changed"),
        ("", Some(format!("@revoked * {SHOWN}\n")), "unverified"),
        ("", Some(format!("@revoked {NAME} {OTHER}\n")), "unverified"),
        (
            "",
            Some(format!("@cert-authority *:2222 {OTHER}\n")),
            "unverified",
        ),
        ("stricthostkeychecking true", None, "unverified"),
        ("knownhostscommand /bin/keys %H", None, "unverified"),
        (
            "userknownhostsfile /elsewhere/known_hosts",
            None,
            "unverified",
        ),
    ];
    for (settings, known, expected) in cases {
        let home = Home::new(settings, known.as_deref());
        let outcome = match home.keys().examine("box").await {
            Refused::New(key) => {
                assert_eq!(key.line, KeyLine::only(&format!("{NAME} {SHOWN}")).unwrap());
                offered
            }
            Refused::Changed => "changed",
            Refused::Unverified => "unverified",
        };
        assert_eq!(
            (outcome, fs::read_to_string(home.known_hosts()).ok()),
            (expected, known.clone()),
            "{settings:?} {known:?}"
        );
    }
    let mut keys = Home::new("", Some("elsewhere x y\n"));
    let without_keygen = HostKeys {
        ssh_keygen: "/no/ssh-keygen".into(),
        ..keys.keys()
    };
    assert_eq!(without_keygen.examine("box").await, Refused::Unverified);
    keys = Home::new("", None);
    fs::write(keys.0.path().join("system"), format!("*:2222 {OTHER}\n")).unwrap();
    // Listed for every machine: another key of this host's own.
    assert_eq!(keys.keys().examine("box").await, Refused::Changed);
}

async fn offer(home: &Home) -> super::OfferedKey {
    match home.keys().examine("box").await {
        Refused::New(key) => *key,
        other => panic!("a new key, not {other:?}"),
    }
}

// Covers: trusting a key adds exactly the line shown, once, and leaves
// every line that was there, one without an end included; a key listed
// meanwhile, or a file that is a link, is refused and left alone.
// Owner: the ssh host key check.
#[tokio::test]
async fn trusting_a_key_only_adds_the_line_that_was_shown() {
    let before = format!("elsewhere {OTHER}");
    let home = Home::new("", Some(&before));
    let key = offer(&home).await;
    key.trust().await.unwrap();
    key.trust().await.unwrap();
    let saved = fs::read_to_string(home.known_hosts()).unwrap();
    assert_eq!(saved, format!("{before}\n{NAME} {SHOWN}\n"));

    let home = Home::new("hashknownhosts yes", None);
    let key = offer(&home).await;
    key.trust().await.unwrap();
    let saved = fs::read_to_string(home.known_hosts()).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        (
            saved.contains("box.example"),
            saved.ends_with(&format!(" {SHOWN}\n")),
            mode(&home.known_hosts()),
            // Found again by its name, so ssh finds it too.
            key.trust().await,
            fs::read_to_string(home.known_hosts()).unwrap() == saved,
        ),
        (false, true, 0o600, Ok(()), true)
    );

    let home = Home::new("", None);
    let key = offer(&home).await;
    let meanwhile = format!("{NAME} {OTHER}\n");
    fs::write(home.known_hosts(), &meanwhile).unwrap();
    assert!(key.trust().await.is_err());
    assert_eq!(fs::read_to_string(home.known_hosts()).unwrap(), meanwhile);

    let home = Home::new("", None);
    let key = offer(&home).await;
    let target = home.0.path().join("shared");
    fs::write(&target, "").unwrap();
    symlink(&target, home.known_hosts()).unwrap();
    assert!(key.trust().await.is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "");
}

// Covers: a child process that still shares the open file, as one does
// between fork and exec, doesn't keep the next key from being saved.
// Owner: the ssh host key check.
#[test]
fn a_child_process_does_not_keep_the_lock() {
    let home = Home::new("", None);
    let known_hosts = super::open(&home.known_hosts()).unwrap();
    let _shared = known_hosts.0.try_clone().unwrap();
    assert!(super::open(&home.known_hosts()).is_err());
    drop(known_hosts);
    assert!(super::open(&home.known_hosts()).is_ok());
}

// Covers: a name that is a pattern, a list or a marker, or more than one
// key, is never taken for one host's key.
// Owner: the ssh host key check.
#[test]
fn only_one_plain_name_is_read() {
    for text in [
        "* t k",
        "a,b t k",
        "!a t k",
        "a? t k",
        "|1|a|b t k",
        "@revoked a t k",
        "-a t k",
        "a t",
        "a t k c",
        "a t k\nb t k",
        "",
    ] {
        assert!(KeyLine::only(text).is_err(), "{text:?}");
    }
    assert!(Settings::read("", Path::new("/home/me")).is_err());
}
