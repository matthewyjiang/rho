//! The account's current search path, not the rest of its login environment.

use std::{env, ffi::OsString};

/// Keep relative and working-directory entries out of the retry and its
/// children, including interpreters started by shims and `env` shebangs.
pub fn absolute_directories(path: OsString) -> Option<OsString> {
    let cwd = env::current_dir().ok()?.canonicalize().ok()?;
    let directories = env::split_paths(&path).filter(|dir| {
        dir.is_absolute() && dir.canonicalize().is_ok_and(|resolved| resolved != cwd)
    });
    env::join_paths(directories).ok().filter(|p| !p.is_empty())
}

pub async fn current() -> Option<OsString> {
    #[cfg(debug_assertions)]
    if std::env::var_os(crate::test_owner::VARIABLE).is_some() {
        return None;
    }
    #[cfg(unix)]
    let path = {
        use crate::user_login::{Origin, UserLogin};
        let login = tokio::task::spawn_blocking(|| UserLogin::of_this_account(&[]))
            .await
            .ok()?;
        login.account()?;
        let (environment, origin) = login.environment_and_origin().await;
        if origin != Origin::LoginShell {
            return None;
        }
        environment
            .into_iter()
            .find(|(name, _)| name == "PATH")?
            .1
            .into()
    };
    #[cfg(windows)]
    let path = windows_path()?;
    tokio::task::spawn_blocking(move || absolute_directories(path))
        .await
        .ok()?
}

#[cfg(windows)]
fn windows_path() -> Option<OsString> {
    use std::{os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::ERROR_SUCCESS,
        System::Registry::{
            RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
        },
    };

    fn read(root: HKEY, key: &str) -> Option<OsString> {
        let key: Vec<_> = key.encode_utf16().chain([0]).collect();
        let mut bytes = 0;
        // RegGetValue expands REG_EXPAND_SZ (but not literal REG_SZ) unless
        // RRF_NOEXPAND is set. Its size includes the terminating NUL.
        let get = |data, size| {
            // SAFETY: both names are terminated. The first call only queries
            // size; the second supplies that many writable bytes.
            unsafe {
                RegGetValueW(
                    root,
                    key.as_ptr(),
                    windows_sys::w!("Path"),
                    RRF_RT_REG_SZ,
                    null_mut(),
                    data,
                    size,
                )
            }
        };
        if get(null_mut(), &mut bytes) != ERROR_SUCCESS {
            return None;
        }
        let mut value = vec![0u16; (bytes as usize).div_ceil(size_of::<u16>())];
        if get(value.as_mut_ptr().cast(), &mut bytes) != ERROR_SUCCESS {
            return None;
        }
        let end = value.iter().position(|c| *c == 0)?;
        Some(OsString::from_wide(&value[..end]))
    }
    let mut path = read(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
    )
    .unwrap_or_default();
    if let Some(user) = read(HKEY_CURRENT_USER, "Environment") {
        path.push(";");
        path.push(user);
    }
    Some(path)
}

#[cfg(test)]
#[path = "system_path_tests.rs"]
mod tests;
