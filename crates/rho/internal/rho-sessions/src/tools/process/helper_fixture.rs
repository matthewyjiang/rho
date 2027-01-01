use super::*;
use std::process::Stdio;

pub struct Run {
    pub(super) home: tempfile::TempDir,
    pub(super) socket: PathBuf,
    #[cfg(test)]
    pub(super) id: String,
    pub(super) helper: tokio::task::JoinHandle<io::Result<()>>,
}

impl Run {
    pub(super) fn spawn(
        script: &str,
        limits: ProcessLimits,
        deadline: Option<Duration>,
        runs_for: fn(&Path) -> bool,
    ) -> (Self, UnixStream) {
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let id = Uuid::new_v4();
        let owner = Owner::bind(
            home.path(),
            "session".into(),
            id,
            /*service*/ true,
            /*command*/ "fixture".into(),
            /*title*/ None,
        )
        .unwrap();
        let socket = owner.socket.clone();
        let mut command = Command::new("/bin/sh");
        command
            .env_clear()
            .env("HOME", home.path())
            .env("RHO_HOME", home.path())
            .env("XDG_RUNTIME_DIR", home.path())
            .current_dir(home.path())
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        rho_tools::process_session::start_in_own_session(command.as_std_mut());
        let (daemon, initial) = UnixStream::pair().unwrap();
        let helper = tokio::spawn(owner.run(command, deadline, limits, initial, runs_for));
        (
            Self {
                home,
                socket,
                #[cfg(test)]
                id: id.to_string(),
                helper,
            },
            daemon,
        )
    }

    #[cfg(feature = "test-support")]
    pub fn offline(runs_for: fn(&Path) -> bool) -> (Self, UnixStream) {
        let limits = ProcessLimits {
            retention: Duration::from_millis(100),
            ..ProcessLimits::default()
        };
        Self::spawn(
            "while [ ! -e go ]; do sleep 0.01; done",
            limits,
            None,
            runs_for,
        )
    }

    #[cfg(feature = "test-support")]
    pub fn home(&self) -> PathBuf {
        self.home.path().canonicalize().unwrap()
    }

    #[cfg(feature = "test-support")]
    pub async fn finish_offline(self) -> State {
        fs::write(self.home.path().join("go"), []).unwrap();
        self.helper.await.unwrap().unwrap();
        let saved = fs::read(self.socket.with_extension("json")).unwrap();
        serde_json::from_slice::<Receipt>(&saved)
            .unwrap()
            .end
            .unwrap()
            .state
    }
}
