use pretty_assertions::assert_eq;

use super::AddDirError;
use crate::{app::session_runtime::test_support::idle_runtime, config::Config};

// Covers: a directory added between turns is granted to the runtime the
// session's tools run on, not only recorded; one the session already
// reaches through it is refused and changes nothing. Removed, it is granted
// no more, and one gone from the disk can be removed while another is gone.
// Owner: session runtime added directories
#[tokio::test]
async fn an_added_directory_is_granted_to_the_sessions_tools_until_removed() {
    let (home, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let config = Config::with_model("test", "model", "none");
    let mut runtime = idle_runtime(home.path(), &config).await;
    let dir = outside.path().canonicalize().unwrap();
    let nested = dir.join("nested");
    std::fs::create_dir(&nested).unwrap();

    let added = runtime
        .add_dir(dir.clone(), &config)
        .await
        .map_err(|error| error.to_string());
    let covered = match runtime.add_dir(nested, &config).await {
        Err(AddDirError::Covered { root, .. }) => Some(root),
        Ok(()) | Err(AddDirError::Change(_)) => None,
    };

    assert_eq!(
        (
            added,
            covered,
            runtime
                .built
                .runtime
                .diagnostics()
                .granted_workspace_roots()
                .to_vec(),
            runtime.added_dirs().as_slice().to_vec(),
        ),
        (
            Ok(()),
            Some(dir.clone()),
            vec![dir.clone()],
            vec![dir.clone()]
        )
    );

    let gone = tempfile::tempdir().unwrap();
    let [first, second] = ["first", "second"].map(|name| {
        let path = gone.path().canonicalize().unwrap().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    });
    for path in [&first, &second] {
        runtime.add_dir(path.clone(), &config).await.unwrap();
    }
    // As typed relative to a directory still there.
    let typed = dir
        .join("..")
        .join(gone.path().file_name().unwrap())
        .join("first");
    drop(gone);
    for (path, removed) in [(&dir, &dir), (&typed, &first)] {
        assert_eq!(&runtime.remove_dir(path, &config).await.unwrap(), removed);
    }
    assert!(runtime.remove_dir(&dir, &config).await.is_err());
    assert_eq!(
        (
            runtime
                .built
                .runtime
                .diagnostics()
                .granted_workspace_roots(),
            runtime.added_dirs().as_slice(),
        ),
        (&[][..], &[second][..])
    );
    runtime.shutdown().await;
}
