use pretty_assertions::assert_eq;

use super::ssh_hosts;

// Covers: the page offers each host named literally, once, in the config
// and the files it includes, and never a pattern, an option or a name that could
// draw more than itself.
// Owner: the ssh config reader.
#[test]
fn hosts_are_the_literal_names_of_the_config_and_its_includes() {
    let home = tempfile::tempdir().unwrap();
    let ssh = home.path().join(".ssh");
    std::fs::create_dir_all(ssh.join("conf.d")).unwrap();
    std::fs::write(
        ssh.join("config"),
        "Include conf.d/*.conf\nHost node0 nas *.lan !bad\n  HostName 10.0.0.1\nhost=nas\nHost -oProxyCommand=x\n Host \"lab gpu\" \"node0\u{b}SHA256:x\" \"node0\u{1b}[E\"\nMatch host other\n",
    )
    .unwrap();
    // Including the config itself must end.
    std::fs::write(ssh.join("conf.d/a.conf"), "Host work\nInclude config\n").unwrap();
    std::fs::write(ssh.join("conf.d/b.txt"), "Host unread\n").unwrap();
    assert_eq!(
        ssh_hosts(home.path()),
        ["work", "node0", "nas"].map(str::to_owned)
    );
}
