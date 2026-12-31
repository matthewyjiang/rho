use pretty_assertions::assert_eq;

use super::*;

// Covers: a scheduled task's definition, which `schtasks /create /xml`
// reads as UTF-16 with a byte order mark, reads back as the text setup
// wrote, so setup finds an unchanged one unchanged; a file in another
// encoding reads as damaged, not as some other definition.
// Owner: daemon service files (task definition encoding).
#[test]
fn a_task_definition_reads_back_as_written() {
    let home = tempfile::TempDir::new().unwrap();
    let task = ServiceFiles::daemon_http(ServiceManager::TaskScheduler, home.path(), None);
    fs::create_dir_all(task.definition.parent().unwrap()).unwrap();
    let text = "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<Task>Zoë 🦀</Task>\n";

    fs::write(&task.definition, utf16_bytes(text)).unwrap();
    let written = task.read().unwrap();
    fs::write(&task.definition, text).unwrap();
    let other = task.read().unwrap_err().kind();

    assert_eq!(
        (written.as_str(), other),
        (text, io::ErrorKind::InvalidData)
    );
}
