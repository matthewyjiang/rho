fn main() {
    // The daemon and its clients identify the application, not this private package.
    let manifest = "../../Cargo.toml";
    println!("cargo::rerun-if-changed={manifest}");
    let source = std::fs::read_to_string(manifest).expect("read rho's Cargo.toml");
    let app: toml::Table = toml::from_str(&source).expect("parse rho's Cargo.toml");
    let version = app["package"]["version"]
        .as_str()
        .expect("rho package version");
    println!("cargo::rustc-env=RHO_APP_VERSION={version}");
}
