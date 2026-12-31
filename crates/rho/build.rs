use std::env;

fn main() {
    // Without this, a change to any file of the package, such as a test, reruns
    // this script and rebuilds the program.
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // `#[tokio::main]` polls the whole program on the main thread, which
    // Windows starts with 1 MiB of stack where Linux and macOS give 8 MiB.
    // Measured on Linux: an unoptimized `rho run` needs 1000-1004 KiB of it,
    // nearly all the poll frames of opening a session, and Windows frames
    // are no smaller, so its debug builds overflow. Give rho.exe the 8 MiB
    // the other systems do.
    match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => println!("cargo:rustc-link-arg-bin=rho=/STACK:8388608"),
        Ok("gnu") => println!("cargo:rustc-link-arg-bin=rho=-Wl,--stack,8388608"),
        _ => {}
    }

    let mut resource = winresource::WindowsResource::new();
    resource.set("FileDescription", "Rho Coding Agent");
    resource.set("ProductName", "Rho");
    resource.set("OriginalFilename", "rho.exe");
    resource.set("CompanyName", "Rho contributors");
    resource.set("LegalCopyright", "Copyright (c) Rho contributors");
    resource.set_manifest(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>"#,
    );

    if let Err(err) = resource.compile() {
        panic!("failed to compile Windows resources: {err}");
    }
}
