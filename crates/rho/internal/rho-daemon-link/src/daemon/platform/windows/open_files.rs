//! How many files the daemon may have open.

/// Does nothing: Windows sets no such limit on a process's handles.
pub fn raise_open_file_limit() {}
