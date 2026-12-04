use super::*;
use pretty_assertions::assert_eq;

// Covers: shared detection must distinguish package ownership from unrelated
// Cargo receipts, preserve custom roots, and route pacman- and RPM-owned
// binaries to their package manager, but not an unrelated owning package.
// Owner: installation evidence, with injected package-manager probes.
#[test]
fn detects_package_evidence() {
    let owner = |manager, package: &str| {
        Some(SystemPackageOwner {
            manager,
            package: package.into(),
        })
    };
    for (path, cargo_owns, system_owner, expected) in [
        (
            "/opt/rho/bin/rho",
            true,
            None,
            Some(ManagedInstallation::Cargo {
                root: Some("/opt/rho".into()),
            }),
        ),
        ("/home/me/.local/bin/rho", false, None, None),
        (
            "/usr/bin/rho",
            false,
            owner(SystemPackageManager::Pacman, "rho-coding-agent"),
            Some(ManagedInstallation::Pacman),
        ),
        (
            "/usr/bin/rho",
            false,
            owner(SystemPackageManager::Rpm, "rho-coding-agent"),
            Some(ManagedInstallation::Dnf),
        ),
        (
            "/usr/bin/rho",
            false,
            owner(SystemPackageManager::Rpm, "coreutils"),
            None,
        ),
        (
            "/usr/bin/rho",
            false,
            owner(SystemPackageManager::Rpm, "rhodes-tools"),
            None,
        ),
        (
            "/home/me/.cargo/bin/rho",
            false,
            None,
            Some(ManagedInstallation::Cargo {
                root: Some("/home/me/.cargo".into()),
            }),
        ),
    ] {
        assert_eq!(
            detect_with(
                Path::new(path),
                &[],
                &ScoopRoots::default(),
                |_| cargo_owns,
                |_| system_owner,
            ),
            expected,
            "{path}",
        );
    }
    for (output, expected) in [
        (
            "ripgrep v14.1.1:\n    rg\nrho-coding-agent v0.12.3:\n    rho\n",
            true,
        ),
        ("rho-helper v0.1.0:\n    rho-helper\n", false),
        ("", false),
    ] {
        assert_eq!(cargo_install_list_contains_crate(output), expected);
    }
    // Default Cargo installs still use Cargo's default root when updating.
    assert_eq!(
        cargo_update_root_for_exe(Path::new("/home/me/.cargo/bin/rho"), |_| true),
        None
    );
    assert_eq!(
        cargo_update_root_for_exe(Path::new("/opt/rho/bin/rho"), |_| true),
        Some("/opt/rho".into())
    );
}

// Covers: a mise-managed binary must update and uninstall through mise, not the
// install script or a Cargo receipt inside mise's version directory.
// Owner: installation evidence used by update and uninstall.
#[test]
fn detects_mise_installs() {
    for (path, roots, expected) in [
        (
            "/home/me/.local/share/mise/installs/github-matthewyjiang-rho/2.31.0/rho",
            &[][..],
            Some("/home/me/.local/share/mise/installs/github-matthewyjiang-rho/2.31.0"),
        ),
        // Cargo backend: a Cargo layout and receipt, but mise owns it.
        (
            "/home/me/.local/share/mise/installs/cargo-rho-coding-agent/2.31.0/bin/rho",
            &[][..],
            Some("/home/me/.local/share/mise/installs/cargo-rho-coding-agent/2.31.0"),
        ),
        (
            "/data/tools/rho/2.31.0/rho",
            &["/data/tools".into()][..],
            Some("/data/tools/rho/2.31.0"),
        ),
        ("/home/me/.local/share/mise/installs/rho", &[][..], None),
        ("/home/me/.local/share/mise/shims/rho", &[][..], None),
        ("/data/tools/rho/2.31.0/rho", &[][..], None),
    ] {
        assert_eq!(
            detect_with(
                Path::new(path),
                roots,
                &ScoopRoots::default(),
                |_| true,
                |_| None,
            ),
            expected.map(|install_path| ManagedInstallation::Mise {
                install_path: install_path.into(),
            }),
            "{path}",
        );
    }
}

// Covers: custom Scoop roots must retain package-manager updates and global
// scope, without classifying unrelated files or prefix collisions as installs.
// Owner: installation evidence used by update and uninstall.
#[test]
fn detects_scoop_scope() {
    for (path, user, global, expected) in [
        (
            r"C:\Users\me\scoop\apps\rho\current\rho.exe",
            None,
            None,
            Some(ScoopInstallScope::User),
        ),
        (
            r"C:\Users\me\scoop\apps\rho\0.26.0\rho.exe",
            None,
            None,
            Some(ScoopInstallScope::User),
        ),
        (
            r"C:\Users\me\scoop\shims\rho.exe",
            None,
            None,
            Some(ScoopInstallScope::User),
        ),
        (
            r"C:\ProgramData\scoop\apps\rho\current\rho.exe",
            None,
            None,
            Some(ScoopInstallScope::Global),
        ),
        (
            r"C:\ProgramData\scoop\shims\rho.exe",
            None,
            None,
            Some(ScoopInstallScope::Global),
        ),
        (
            r"D:\tools\apps\rho\current\rho.exe",
            None,
            Some(r"D:\tools"),
            Some(ScoopInstallScope::Global),
        ),
        (
            r"D:\tools\scoop\apps\rho\current\rho.exe",
            None,
            Some(r"D:\tools\scoop"),
            Some(ScoopInstallScope::Global),
        ),
        (
            r"D:\tools\scoop\apps\rho\current\rho.exe",
            None,
            Some(r"D:\tool"),
            Some(ScoopInstallScope::User),
        ),
        (
            r"C:\Users\me\AppData\Local\Programs\rho\bin\rho.exe",
            None,
            None,
            None,
        ),
        (
            r"C:\Users\me\scoop\apps\git\current\bin\git.exe",
            None,
            None,
            None,
        ),
        (
            r"D:\tools\apps\rho\current\rho.exe",
            Some(r"D:\tools"),
            None,
            Some(ScoopInstallScope::User),
        ),
        (
            r"\\?\D:\tools\apps\rho\current\rho.exe",
            Some(r"D:\tools"),
            None,
            Some(ScoopInstallScope::User),
        ),
        (
            r"\\?\UNC\server\tools\apps\rho\current\rho.exe",
            None,
            Some(r"\\server\tools"),
            Some(ScoopInstallScope::Global),
        ),
        (
            r"D:\tools\shims\rho.exe",
            None,
            Some("d:/TOOLS/"),
            Some(ScoopInstallScope::Global),
        ),
        (
            r"D:\tools\apps\rho\2.11.0\rho.exe",
            Some(r"D:\tools"),
            Some(r"D:\tools"),
            Some(ScoopInstallScope::Global),
        ),
        (
            r"D:\tools-other\apps\rho\current\rho.exe",
            Some(r"D:\tools"),
            Some(r"D:\tools"),
            None,
        ),
        (
            r"D:\tools\apps\git\current\git.exe",
            Some(r"D:\tools"),
            Some(r"D:\tools"),
            None,
        ),
        (
            r"D:\tools\apps\rho\current\unrelated.exe",
            Some(r"D:\tools"),
            Some(r"D:\tools"),
            None,
        ),
        (
            r"D:\scoop\apps\rho\current\bin\unrelated.exe",
            None,
            None,
            None,
        ),
    ] {
        assert_eq!(
            detect_with(
                Path::new(path),
                &[],
                &ScoopRoots {
                    user: user.map(str::to_owned),
                    global: global.map(str::to_owned),
                },
                |_| false,
                |_| None,
            ),
            expected.map(ManagedInstallation::Scoop),
            "{path}",
        );
    }
}

// Covers: a daemon running from its own copy of a Scoop rho names the
// global Scoop command only when rho is installed globally and not for the
// user, so it never sends a person to an administrator's command for a
// user install.
// Owner: installation evidence, with injected Scoop roots.
#[test]
fn a_copied_scoop_rho_is_the_users_unless_only_global_has_it() {
    let install = |root: &Path| std::fs::create_dir_all(root.join("apps/rho/current")).unwrap();
    let (user, global) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let scope = || installed_scoop_scope_in(Some(user.path()), Some(global.path()));

    let neither = scope();
    install(global.path());
    let global_only = scope();
    install(user.path());
    let both = scope();

    assert_eq!(
        (neither, global_only, both),
        (
            ScoopInstallScope::User,
            ScoopInstallScope::Global,
            ScoopInstallScope::User
        )
    );
}
