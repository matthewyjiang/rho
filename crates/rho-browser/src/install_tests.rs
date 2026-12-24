//! Installs from a local HTTP server, with archives built here.

use super::*;
use pretty_assertions::assert_eq;
use sha2::{Digest, Sha256};
use std::io::Write;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zip::write::SimpleFileOptions;

/// One entry of a test archive.
enum Entry {
    File {
        name: &'static str,
        mode: u32,
    },
    Symlink {
        name: &'static str,
        target: &'static str,
    },
}

fn zip_of(entries: &[Entry]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for entry in entries {
        match entry {
            Entry::File { name, mode } => {
                writer
                    .start_file(*name, stored.unix_permissions(*mode))
                    .unwrap();
                writer.write_all(name.as_bytes()).unwrap();
            }
            Entry::Symlink { name, target } => writer.add_symlink(*name, *target, stored).unwrap(),
        }
    }
    writer.finish().unwrap().into_inner()
}

fn archive_for(url: String, body: &[u8]) -> Archive {
    Archive {
        url,
        sha256: hex::encode(Sha256::digest(body)),
        size: body.len() as u64,
    }
}

/// Serves one request with `status` and `body`, and returns its URL.
async fn serve(status: &'static str, body: Vec<u8>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).await.unwrap();
            request.push(byte[0]);
        }
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
    });
    format!("http://{address}/archive.zip")
}

fn client() -> reqwest::Client {
    #[allow(deprecated, reason = "tests use the provider rho ships")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::Client::builder().no_proxy().build().unwrap()
}

/// The names in a directory, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Which refusal an install error is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    Checksum,
    TooLarge,
    Size,
    Download,
}

impl Refusal {
    fn of(error: &InstallError) -> Option<Self> {
        match error {
            InstallError::ChecksumMismatch { .. } => Some(Self::Checksum),
            InstallError::TooLarge { .. } => Some(Self::TooLarge),
            InstallError::SizeMismatch { .. } => Some(Self::Size),
            InstallError::Download { .. } => Some(Self::Download),
            InstallError::Io { .. }
            | InstallError::Unpack(_)
            | InstallError::UnsafeEntry { .. }
            | InstallError::MissingExecutable { .. } => None,
        }
    }
}

const EXECUTABLE: &str = "chrome-headless-shell-linux64/chrome-headless-shell";

fn good_archive() -> Vec<u8> {
    zip_of(&[
        Entry::File {
            name: "chrome-headless-shell-linux64/ABOUT",
            mode: 0o644,
        },
        Entry::File {
            name: EXECUTABLE,
            mode: 0o755,
        },
    ])
}

// Covers: a verified archive lands whole, executable, with nothing left
// beside it; it replaces a build that lost its executable, removes builds of
// older pins and any left half removed, but not newer ones, which a newer rho
// sharing the root uses; and once installed, nothing is downloaded again,
// while an older build that could not go before is removed then.
// Owner: install
#[tokio::test]
async fn installs_the_pinned_build_whole() {
    let root = tempfile::tempdir().unwrap();
    let versions = root.path().join("chrome-headless-shell");
    let build_dir = versions.join(VERSION).join("linux64");
    std::fs::create_dir_all(versions.join("150.0.0.1/linux64")).unwrap();
    std::fs::create_dir_all(versions.join("999.0.0.1/linux64")).unwrap();
    std::fs::create_dir_all(versions.join(".removing-140.0.0.1/linux64")).unwrap();
    std::fs::create_dir_all(&build_dir).unwrap();
    std::fs::write(build_dir.join("leftover"), "").unwrap();
    let body = good_archive();
    let archive = archive_for(serve("200 OK", body.clone()).await, &body);
    let install = Install::new(root.path());
    let mut last = None;

    let executable = install
        .ensure_archive(Platform::Linux64, &archive, &client(), |progress| {
            last = Some(progress)
        })
        .await
        .unwrap();

    assert_eq!(executable, build_dir.join(EXECUTABLE));
    assert_eq!(
        last,
        Some(Progress {
            downloaded: archive.size,
            total: archive.size
        })
    );
    assert_eq!(names(&versions), [VERSION, "999.0.0.1"]);
    assert_eq!(names(&versions.join(VERSION)), ["linux64"]);
    assert_eq!(names(&build_dir), ["chrome-headless-shell-linux64"]);
    assert_eq!(std::fs::read_to_string(&executable).unwrap(), EXECUTABLE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&executable).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }
    // Installed: a URL nothing serves is never asked, and an older build left
    // behind, such as one an older daemon kept open, goes now.
    std::fs::create_dir_all(versions.join("157.0.0.1/linux64")).unwrap();
    let unserved = Archive {
        url: "http://127.0.0.1:9/never".to_owned(),
        ..archive
    };
    let again = install
        .ensure_archive(Platform::Linux64, &unserved, &client(), |_| {})
        .await
        .unwrap();
    assert_eq!(again, executable);
    assert_eq!(names(&versions), [VERSION, "999.0.0.1"]);
}

// Covers: a download that is not the pinned archive is refused, and leaves
// neither a build nor a partial download behind.
// Owner: install
#[tokio::test]
async fn refuses_a_download_that_is_not_the_pinned_archive() {
    let body = good_archive();
    let pinned = archive_for(String::new(), &body);
    let mut tampered = body.clone();
    *tampered.last_mut().unwrap() ^= 1;
    let mut longer = body.clone();
    longer.push(0);
    let cases = [
        ("tampered", "200 OK", tampered, Refusal::Checksum),
        ("longer", "200 OK", longer, Refusal::TooLarge),
        (
            "shorter",
            "200 OK",
            body[..body.len() - 1].to_vec(),
            Refusal::Size,
        ),
        ("missing", "404 Not Found", Vec::new(), Refusal::Download),
    ];
    for (case, status, served, expected) in cases {
        let root = tempfile::tempdir().unwrap();
        let archive = Archive {
            url: serve(status, served).await,
            ..pinned.clone()
        };
        let install = Install::new(root.path());

        let error = install
            .ensure_archive(Platform::Linux64, &archive, &client(), |_| {})
            .await
            .unwrap_err();

        assert_eq!(Refusal::of(&error), Some(expected), "{case}: {error:?}");
        assert_eq!(install.installed(Platform::Linux64), None, "{case}");
        let version_dir = root.path().join("chrome-headless-shell").join(VERSION);
        assert_eq!(names(&version_dir), Vec::<String>::new(), "{case}");
    }
}

// Covers: an entry that would land outside the build, or a symlink that
// could point anywhere, is refused even from a verified archive.
// Owner: install
#[test]
fn refuses_entries_that_could_escape_the_build() {
    let cases = [
        (
            Entry::File {
                name: "../escaped",
                mode: 0o644,
            },
            UnsafeEntry::Escapes,
        ),
        (
            Entry::Symlink {
                name: "chrome-headless-shell-linux64/link",
                target: "/etc/passwd",
            },
            UnsafeEntry::Symlink,
        ),
    ];
    for (entry, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("archive.zip");
        std::fs::write(&zip_path, zip_of(&[entry])).unwrap();

        let error = unpack::unpack(&zip_path, &dir.path().join("unpacked")).unwrap_err();

        let reason = match error {
            InstallError::UnsafeEntry { reason, .. } => Some(reason),
            _ => None,
        };
        assert_eq!(reason, Some(expected));
        assert_eq!(names(dir.path()), ["archive.zip"]);
    }
}
