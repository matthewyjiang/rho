//! `rho daemon serve --http` on Windows moving onto a replaced executable:
//! once an update renames the running `rho.exe` aside and puts a new one at
//! its path, the server starts the new one with its arguments and exits,
//! and the new one listens on the same address.

use std::{fs, path::PathBuf, process::Stdio};

use pretty_assertions::assert_eq;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::{
    serve_http::{free_port, next_line, status_without_token, took_over, write_newer_rho},
    sessions::{Sandbox, DEADLINE},
};

/// `rho.exe` copied where the test can replace it, as an install is.
struct Install {
    dir: tempfile::TempDir,
}

impl Install {
    fn new() -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        fs::copy(env!("CARGO_BIN_EXE_rho"), dir.path().join("rho.exe")).unwrap();
        Self { dir }
    }

    fn rho(&self) -> PathBuf {
        self.dir.path().join("rho.exe")
    }

    /// Replaces the running `rho.exe` as `rho update` does on Windows: the
    /// running file moves aside, and a new one takes its name. The new one
    /// is stamped now, as a newer build's file differs from the old.
    fn replace(&self) {
        let staged = self.dir.path().join("rho.new.exe");
        write_newer_rho(&staged);
        fs::rename(self.rho(), self.dir.path().join("rho.old.exe")).unwrap();
        fs::rename(&staged, self.rho()).unwrap();
    }
}

/// Ends the server that took over once the test is done with it, passed or
/// not, and waits until its executable, `exe`, can be removed: then it has
/// exited, freed the port, and its install can go.
struct Successor {
    pid: u32,
    exe: PathBuf,
}

impl Drop for Successor {
    fn drop(&mut self) {
        super::kill(self.pid);
        let started = std::time::Instant::now();
        while fs::remove_file(&self.exe).is_err() && started.elapsed() < DEADLINE {
            // timing-ok: poll interval of a DEADLINE tripwire loop in Drop cleanup
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

// Covers: on Windows a server whose executable an update replaced starts
// the new one with its arguments and its stderr, then exits, and the new
// one waits for it and listens on the same address.
// Owner: rho daemon serve upgrade in place (Windows relaunch).
#[tokio::test]
async fn a_replaced_server_hands_its_address_to_the_new_rho() {
    let sandbox = Sandbox::new();
    let install = Install::new();
    let address = format!("127.0.0.1:{}", free_port());
    let mut command = tokio::process::Command::from(sandbox.rho_at(&install.rho(), "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut server = command.spawn().unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    assert_eq!(next_line(&mut stderr).await, listening);

    install.replace();
    let pid = loop {
        if let Some(pid) = took_over(&next_line(&mut stderr).await) {
            break pid;
        }
    };
    let _successor = Successor {
        pid,
        exe: install.rho(),
    };
    let exited = tokio::time::timeout(DEADLINE, server.wait())
        .await
        .expect("the server exits once its successor runs")
        .unwrap();
    assert!(exited.success(), "{exited:?}");
    assert_eq!(next_line(&mut stderr).await, listening);
    assert_eq!(status_without_token(&address).await, 401);
}

use std::{
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    time::Instant,
};
use windows_sys::{
    Wdk::Storage::FileSystem::{FileProcessIdsUsingFileInformation, NtQueryInformationFile},
    Win32::{
        Foundation::CloseHandle,
        System::{
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
            IO::IO_STATUS_BLOCK,
        },
    },
};

fn holders(file: &fs::File) -> Vec<u32> {
    let mut info = IO_STATUS_BLOCK::default();
    let mut data = [0usize; 128];
    // Count (ULONG) followed by an aligned array of ULONG_PTRs.
    let status = unsafe {
        NtQueryInformationFile(
            file.as_raw_handle(),
            &mut info,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32,
            FileProcessIdsUsingFileInformation,
        )
    };
    if status != 0 {
        return vec![status as u32];
    }
    data.iter()
        .skip(1)
        .take(data[0] as u32 as usize)
        .map(|&pid| pid as u32)
        .collect()
}

fn name(pid: u32) -> String {
    let mut buf = [0u16; 1024];
    let mut n = buf.len() as u32;
    let ok = unsafe {
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return format!("{pid}:unavailable");
        }
        let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(proc);
        ok
    };
    if ok == 0 {
        return format!("{pid}:unknown");
    }
    let path = String::from_utf16_lossy(&buf[..n as usize]);
    format!("{pid}:{}", path.rsplit('\\').next().unwrap())
}

fn delete_error(path: &Path) -> Option<i32> {
    fs::File::options()
        .access_mode(0x10000)
        .open(path)
        .err()
        .and_then(|e| e.raw_os_error())
}

async fn sample(case: &str) {
    let sandbox = Sandbox::new();
    let install = Install::new();
    let path = install.rho();
    let aside = install.dir.path().join("rho.old.exe");
    let staged = install.dir.path().join("rho.new.exe");
    let address = format!("127.0.0.1:{}", free_port());
    let mut command = tokio::process::Command::from(sandbox.rho_at(&path, "fixed"));
    command
        .args(["daemon", "serve", "--http", &address])
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if case == "installed" {
        let mut probe = sandbox.rho_at(&path, "fixed");
        assert!(probe.arg("--version").status().unwrap().success());
    }
    let observer = fs::File::options().access_mode(0x80).open(&path).unwrap();
    let image = path.clone();
    let (started, check) = std::sync::mpsc::channel::<Instant>();
    let (done, stop) = std::sync::mpsc::channel::<()>();
    let observer = std::thread::spawn(move || {
        let origin: Instant = check.recv().unwrap();
        let mut trace = vec![];
        let mut checks = 0;
        while let Err(std::sync::mpsc::TryRecvError::Empty) = stop.try_recv() {
            checks += 1;
            if delete_error(&image) == Some(32) {
                let hit = origin.elapsed();
                let ids = holders(&observer);
                let still_denied = delete_error(&image) == Some(32);
                trace.push((hit, origin.elapsed(), ids, still_denied));
            }
        }
        (checks, trace)
    });
    let mut server = command.spawn().unwrap();
    let origin = Instant::now();
    started.send(origin).unwrap();
    let mut stderr = BufReader::new(server.stderr.take().unwrap()).lines();
    let listening = format!("rho daemon serve listening on ws://{address}/ws");
    assert_eq!(next_line(&mut stderr).await, listening);
    let ready = origin.elapsed();
    write_newer_rho(&staged);
    let written = origin.elapsed();
    if case == "verify" {
        let mut probe = sandbox.rho_at(&staged, "fixed");
        assert!(probe.arg("--version").status().unwrap().success());
    }
    let at = origin.elapsed();
    let moved = fs::rename(&path, &aside);
    done.send(()).unwrap();
    let image = if moved.is_ok() { &aside } else { &path };
    let file = fs::File::options().access_mode(0x80).open(image).unwrap();
    let after = holders(&file);
    let (checks, trace) = observer.join().unwrap();
    let names: Vec<_> = after.into_iter().map(name).collect();
    eprintln!("WPROBE {case} server={} ready={ready:?} staged={written:?} rename@{at:?}={moved:?} after={names:?} checks={checks}", server.id().unwrap());
    for (begin, end, pids, denied) in trace {
        let names: Vec<_> = pids.into_iter().map(name).collect();
        eprintln!(
            "WPROBE 32 at {} us, query until {} us, ids={names:?} still_denied={denied}",
            begin.as_micros(),
            end.as_micros()
        );
    }
    server.kill().await.unwrap();
}

#[tokio::test]
async fn isolate_image_sharing() {
    eprintln!("WPROBE test={}", std::process::id());
    for _ in 0..8 {
        for case in ["original", "installed", "verify"] {
            sample(case).await;
        }
    }
    panic!("Diagnostic only: print file-scoped observations; do not merge");
}
