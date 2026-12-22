//! How many files the daemon may have open.

/// Does nothing: Windows sets no such limit on a process's handles.
pub(crate) fn raise_open_file_limit() -> std::io::Result<()> {
    Ok(())
}
