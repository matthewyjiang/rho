use std::{fs, path::Path};

use pretty_assertions::assert_eq;

use super::*;

// Covers: a built-in provider file that can't be read, or isn't built in
// Owner: provider files
#[test]
fn every_provider_file_is_built_in_and_read() {
    for (name, source) in FILES {
        let providers = read(name, source).unwrap_or_else(|error| panic!("{name}: {error:#}"));
        assert!(!providers.is_empty(), "{name} declares no provider");
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("providers");
    let mut files = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    files.sort();
    let built_in: Vec<_> = FILES.iter().map(|(name, _)| *name).collect();
    assert_eq!(files, built_in);
}
