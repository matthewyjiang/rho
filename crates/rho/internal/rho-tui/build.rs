use std::env;
use std::path::PathBuf;

use syntect::parsing::SyntaxDefinition;

fn main() {
    build_syntax_set();
    read_app_version();
}

fn read_app_version() {
    // The terminal identifies the application, not this private package.
    let manifest = "../../Cargo.toml";
    println!("cargo::rerun-if-changed={manifest}");
    let source = std::fs::read_to_string(manifest).expect("read rho's Cargo.toml");
    let app: toml::Table = toml::from_str(&source).expect("parse rho's Cargo.toml");
    let version = app["package"]["version"]
        .as_str()
        .expect("rho package version");
    println!("cargo::rustc-env=RHO_APP_VERSION={version}");
}

/// Merge the bundled PowerShell grammar into two-face's dump once per compile
/// so runtime highlighting loads a single set.
fn build_syntax_set() {
    println!("cargo:rerun-if-changed=src/tui/powershell.sublime-syntax");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("syntaxes-newlines.bin");
    let mut builder = two_face::syntax::extra_newlines().into_builder();
    let powershell = SyntaxDefinition::load_from_str(
        include_str!("src/tui/powershell.sublime-syntax"),
        /*lines_include_newline*/ true,
        None,
    )
    .expect("bundled PowerShell syntax must be valid");
    builder.add(powershell);
    let set = builder.build();
    syntect::dumps::dump_to_uncompressed_file(&set, &out)
        .unwrap_or_else(|error| panic!("failed to dump syntax set: {error}"));
}
