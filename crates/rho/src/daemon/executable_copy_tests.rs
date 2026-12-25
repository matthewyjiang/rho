use std::{fs, path::Path};

use pretty_assertions::assert_eq;

use super::{is_copy, runs_rho, stage};

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

// Covers: a daemon started from the same install reuses its copy, and one
// started after an update runs the updated file, with the earlier copy
// removed instead of piling up per version.
// Owner: daemon executable staging.
#[test]
fn an_updated_executable_gets_a_fresh_copy_and_the_old_one_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let executable = temp.path().join("install").join("rho.exe");
    fs::create_dir_all(executable.parent().unwrap()).unwrap();
    let dir = temp.path().join("copies");
    fs::write(&executable, "rho 1").unwrap();

    let first = stage(&executable, &dir).unwrap();
    assert_eq!(stage(&executable, &dir).unwrap(), first);
    assert_eq!(first.extension(), executable.extension());

    fs::write(&executable, "rho 1.1").unwrap();
    let second = stage(&executable, &dir).unwrap();

    assert_eq!(fs::read_to_string(&second).unwrap(), "rho 1.1");
    assert_eq!(
        files_in(&dir),
        vec![second.file_name().unwrap().to_string_lossy().into_owned()]
    );
}

// Covers: the daemon tells it runs from its own copy of rho, as for a
// Scoop install, only when its file is in the copies directory, through a
// symlink too, so it names the Scoop command rather than updating the copy
// as if the install script had put it there.
// Owner: executable copies.
#[test]
fn only_a_file_in_the_copies_directory_is_a_copy() {
    let (state, elsewhere) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let copies = state.path().join("bin");
    std::fs::create_dir(&copies).unwrap();
    let copy = copies.join("rho-3.10.0");
    std::fs::write(&copy, "").unwrap();
    let installed = elsewhere.path().join("rho");
    std::fs::write(&installed, "").unwrap();

    let found = [
        is_copy(&copy, &copies),
        is_copy(&installed, &copies),
        is_copy(&copy, &state.path().join("missing")),
    ];

    assert_eq!(found, [true, false, false]);
}

// Covers: a process is ended as rho's only when it runs one: the installed
// file, one an update moved aside while it ran, or a copy; never another
// program that has the pid by now.
// Owner: executable copies.
#[test]
fn only_a_rho_runs_rho() {
    let state = tempfile::tempdir().unwrap();
    let copies = state.path().join("bin");
    fs::create_dir(&copies).unwrap();
    let bin = Path::new("elsewhere");
    let images = [
        (bin.join("rho"), true),
        (bin.join("Rho.exe"), true),
        (bin.join("rho.old-1798214002-4242.exe"), true),
        (copies.join("rho-236329984-1798214002.exe"), true),
        (bin.join("rho-ui.exe"), false),
        (bin.join("rhombus.exe"), false),
    ];

    let found = images
        .clone()
        .map(|(image, _)| (image.clone(), runs_rho(&image, &copies)));

    assert_eq!(found, images);
}
