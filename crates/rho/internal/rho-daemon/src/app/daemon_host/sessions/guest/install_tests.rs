use std::{collections::HashMap, io::Write as _, sync::Arc};

use pretty_assertions::assert_eq;
use sha2::{Digest as _, Sha256};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
    sync::{watch, Semaphore},
};

use super::{super::pack::FILES, *};

/// What the stand-in for GitHub serves, by path.
type Answers = Vec<(String, Answer)>;

/// How the stand-in for GitHub answers a request.
enum Answer {
    File(Vec<u8>),
    /// A file, once the test lets it go.
    Held(Vec<u8>, Arc<Semaphore>),
    /// The first half of a file, then nothing.
    Half(Vec<u8>),
    /// A file said to be larger than rho takes.
    Huge,
    Status(&'static str),
    Latest(&'static str),
    /// Nothing.
    Silence,
}

impl Answer {
    async fn write(&self, stream: &mut TcpStream) {
        let file = |length: u64| {
            format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n")
        };
        let (head, body) = match self {
            Self::File(body) | Self::Held(body, _) => (file(body.len() as u64), body.as_slice()),
            Self::Half(body) => (file(body.len() as u64), &body[..body.len() / 2]),
            Self::Huge => (file(MAX_PACK + 1), &[][..]),
            Self::Status(status) => (
                format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
                &[][..],
            ),
            Self::Latest(tag) => (
                format!(
                    "HTTP/1.1 302 Found\r\nConnection: close\r\nContent-Length: 0\r\nLocation: https://github.com/matthewyjiang/rho-ui/releases/tag/{tag}\r\n\r\n"
                ),
                &[][..],
            ),
            Self::Silence => (String::new(), &[][..]),
        };
        if let Self::Held(_, gate) = self {
            gate.acquire().await.unwrap().forget();
        }
        // A client that gave up is gone.
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(body).await;
        if matches!(self, Self::Half(_) | Self::Silence) {
            std::future::pending::<()>().await;
        }
    }
}

/// A stand-in for GitHub's releases, which notes each path it is asked for.
struct GitHub {
    address: String,
    asked: watch::Receiver<Vec<String>>,
}

impl GitHub {
    async fn serving(answers: Answers) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let answers = Arc::new(answers.into_iter().collect::<HashMap<_, _>>());
        let (seen, asked) = watch::channel(Vec::new());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (answers, seen) = (Arc::clone(&answers), seen.clone());
                tokio::spawn(async move {
                    let mut lines = BufReader::new(&mut stream).lines();
                    // A TLS handshake is no line, and gets no answer.
                    let Ok(Some(request)) = lines.next_line().await else {
                        return std::future::pending().await;
                    };
                    while lines
                        .next_line()
                        .await
                        .is_ok_and(|line| line.is_some_and(|line| !line.is_empty()))
                    {
                    }
                    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                    seen.send_modify(|asked| asked.push(path.clone()));
                    match answers.get(&path) {
                        Some(answer) => answer.write(&mut stream).await,
                        None => Answer::Status("404 Not Found").write(&mut stream).await,
                    }
                });
            }
        });
        Self { address, asked }
    }

    /// The releases of `versions`, each with a good pack.
    async fn with_releases(versions: &[&str]) -> Self {
        Self::serving(
            versions
                .iter()
                .flat_map(|version| release(version))
                .collect(),
        )
        .await
    }

    fn source(&self) -> Source {
        Source {
            releases: format!("http://{}", self.address),
            // A tripwire: the answers a test waits for all come.
            connect: Duration::from_secs(60),
            silence: Duration::from_secs(60),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.borrow().clone()
    }

    async fn is_asked_for(&self, path: &str) {
        let mut asked = self.asked.clone();
        asked
            .wait_for(|asked| asked.iter().any(|asked| asked == path))
            .await
            .unwrap();
    }
}

fn path(version: &str, file: &str) -> String {
    format!("/download/v{version}/{file}")
}

fn sums(pack: &[u8]) -> Vec<u8> {
    let sum = hex::encode(Sha256::digest(pack));
    format!(
        "{}  rho-ui-x86_64-linux.tar.gz\n{sum}  {NAME}\n",
        "0".repeat(64)
    )
    .into_bytes()
}

fn release(version: &str) -> [(String, Answer); 2] {
    let pack = pack(version);
    [
        (path(version, SUMS), Answer::File(sums(&pack))),
        (path(version, NAME), Answer::File(pack)),
    ]
}

/// A pack rho reads, whose files say `label`.
fn pack(label: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    for name in FILES {
        zip.start_file(
            format!("guest-v1/{name}"),
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored),
        )
        .unwrap();
        let mut gz = flate2::write::GzEncoder::new(&mut zip, flate2::Compression::fast());
        gz.write_all(label.as_bytes()).unwrap();
        gz.finish().unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A rho home, and what installs into it.
struct Home {
    dir: tempfile::TempDir,
    installs: Arc<GuestInstalls>,
    stop: CancellationToken,
}

impl Home {
    fn new(source: Source) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let stop = CancellationToken::new();
        let installs = GuestInstalls::from_source(source, dir.path(), Arc::default(), stop.clone());
        Self {
            dir,
            installs: Arc::new(installs),
            stop,
        }
    }

    fn guest(&self) -> PathBuf {
        self.dir.path().join("guest")
    }

    /// Puts `pack` there, with a record of `version` if there is one.
    fn holds(self, pack: &[u8], version: Option<&str>) -> Self {
        fs::create_dir_all(self.guest()).unwrap();
        fs::write(self.guest().join(NAME), pack).unwrap();
        if let Some(version) = version {
            fs::write(self.guest().join(RECORD), format!("{version}\n")).unwrap();
        }
        self
    }

    /// Every file and folder there, with what it holds.
    fn contents(&self) -> Vec<(String, Vec<u8>)> {
        let mut contents: Vec<_> = fs::read_dir(self.guest())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read(entry.path()).unwrap_or_default())
            })
            .collect();
        contents.sort();
        contents
    }

    /// Asks for `version`, as a connection does.
    fn ask(
        &self,
        version: Option<&'static str>,
    ) -> tokio::task::JoinHandle<Result<String, RpcError>> {
        let installs = Arc::clone(&self.installs);
        tokio::spawn(async move { installs.install(version).await })
    }
}

/// What a home holds once `version`'s good pack is installed.
fn installed(version: &str) -> Vec<(String, Vec<u8>)> {
    vec![
        (RECORD.to_owned(), format!("{version}\n").into_bytes()),
        (NAME.to_owned(), pack(version)),
    ]
}

fn code(error: &RpcError) -> Option<ErrorCode> {
    error.error_code()
}

// Covers: with no version, the newest release's pack replaces an older one,
// also while a link serves from the one it loaded, and a second call
// downloads nothing.
// Owner: guest pack installs.
#[tokio::test]
async fn the_newest_pack_replaces_an_older_one_under_an_active_link() {
    let mut answers = vec![("/latest".to_owned(), Answer::Latest("v0.31.0"))];
    answers.extend(release("0.31.0"));
    let github = GitHub::serving(answers).await;
    let home = Home::new(github.source()).holds(&pack("0.30.0"), Some("0.30.0"));
    let link = Pack::load(home.dir.path()).await.unwrap();
    let page = |pack: &Pack| pack.get("/guest").unwrap().1;
    let served = page(&link);

    let first = home.installs.install(/*version*/ None).await;
    let second = home.installs.install(Some("0.31.0")).await;

    assert_eq!((first, second), (Ok("0.31.0".into()), Ok("0.31.0".into())));
    assert_eq!(home.contents(), installed("0.31.0"));
    assert_eq!(
        github.asked(),
        ["/latest".into(), path("0.31.0", SUMS), path("0.31.0", NAME)]
    );
    assert_eq!(page(&link), served);
    assert!(page(&Pack::load(home.dir.path()).await.unwrap()) != served);
}

// Covers: `version` means "at least this": a newer pack rho can read stays,
// and anything it can't vouch for is replaced with what was asked for.
// Owner: guest pack installs.
#[tokio::test]
async fn a_pack_stays_only_if_it_is_new_enough_and_readable() {
    for (there, record, expected) in [
        (pack("0.32.0"), Some("0.32.0"), "0.32.0"),
        (pack("0.31.0"), Some("0.31.0"), "0.31.0"),
        // Numbers, not text.
        (pack("0.9.0"), Some("0.9.0"), "0.31.0"),
        (pack("by hand"), None, "0.31.0"),
        (pack("by hand"), Some("no version"), "0.31.0"),
        (b"broken".to_vec(), Some("0.32.0"), "0.31.0"),
    ] {
        let github = GitHub::with_releases(&["0.31.0"]).await;
        let home = Home::new(github.source()).holds(&there, record);

        let answer = home.installs.install(Some("0.31.0")).await;

        assert_eq!(answer, Ok(expected.to_owned()), "{record:?}");
        assert_eq!(home.contents(), installed(expected), "{record:?}");
    }
}

// Covers: a version that isn't one is refused before GitHub is asked, as it
// would go into an address.
// Owner: guest pack installs.
#[tokio::test]
async fn only_a_plain_version_is_asked_of_github() {
    let github = GitHub::with_releases(&["0.31.0"]).await;
    let home = Home::new(github.source());
    for version in [
        "",
        "latest",
        "v0.31.0",
        "0.31",
        "0.31.0.1",
        "0.31.+1",
        "0.31.0-rc.1",
        "../0.31.0",
    ] {
        let refused = home.installs.install(Some(version)).await.unwrap_err();
        assert_eq!(code(&refused), Some(ErrorCode::InvalidParams), "{version}");
    }
    assert_eq!(github.asked(), Vec::<String>::new());
}

// Covers: whatever goes wrong with a download is told apart, leaves the old
// pack as it was with nothing beside it, and doesn't hold up the next call.
// Owner: guest pack installs.
#[tokio::test]
async fn a_failed_download_leaves_the_old_pack() {
    type Is = fn(&InstallError) -> bool;
    let short = Duration::from_millis(100);
    let of = |sums: Answer, pack: Answer| {
        vec![(path("0.31.0", SUMS), sums), (path("0.31.0", NAME), pack)]
    };
    let good = || pack("0.31.0");
    let cases: Vec<(&str, Answers, Is)> = vec![
        ("no such release", vec![], |error| {
            matches!(error, InstallError::Unreleased(_))
        }),
        (
            "a release without a pack",
            of(
                Answer::File(b"00  other.zip\n".to_vec()),
                Answer::File(good()),
            ),
            |error| matches!(error, InstallError::Unreleased(_)),
        ),
        (
            "another checksum",
            of(Answer::File(sums(b"other")), Answer::File(good())),
            |error| matches!(error, InstallError::Mismatch { .. }),
        ),
        (
            "a pack rho can't read",
            of(
                Answer::File(sums(b"no pack")),
                Answer::File(b"no pack".to_vec()),
            ),
            |error| matches!(error, InstallError::Unusable { .. }),
        ),
        (
            "a pack that is too large",
            of(Answer::File(sums(&good())), Answer::Huge),
            |error| matches!(error, InstallError::TooLarge { .. }),
        ),
        (
            "a server error",
            of(
                Answer::Status("503 Service Unavailable"),
                Answer::File(good()),
            ),
            |error| matches!(error, InstallError::GitHub(LookupError::Answered(_))),
        ),
        (
            "no answer",
            of(Answer::Silence, Answer::File(good())),
            |error| matches!(error, InstallError::GitHub(LookupError::Unreachable(_))),
        ),
        (
            "a download that stands still",
            of(Answer::File(sums(&good())), Answer::Half(good())),
            |error| matches!(error, InstallError::GitHub(LookupError::Unreachable(_))),
        ),
    ];
    for (case, answers, is) in cases {
        let stalls = answers
            .iter()
            .any(|(_, answer)| matches!(answer, Answer::Silence | Answer::Half(_)));
        let github = GitHub::serving(answers).await;
        let mut source = github.source();
        if stalls {
            source.silence = short;
        }
        let home = Home::new(source).holds(&pack("0.30.0"), Some("0.30.0"));

        let error = home
            .installs
            .outcome(Some(Version([0, 31, 0])))
            .await
            .unwrap();

        assert!(is(&error.clone().unwrap_err()), "{case}: {error:?}");
        assert_eq!(home.contents(), installed("0.30.0"), "{case}");
        assert_eq!(home.installs.under_way(), 0, "{case}");
    }

    // Nothing listens there, and one that never ends its TLS handshake.
    let github = GitHub::serving(Vec::new()).await;
    let gone = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let refusing = gone.local_addr().unwrap();
    drop(gone);
    for releases in [
        format!("http://{refusing}"),
        format!("https://{}", github.address),
    ] {
        let source = Source {
            releases: releases.clone(),
            connect: short,
            ..github.source()
        };
        let home = Home::new(source).holds(&pack("0.30.0"), Some("0.30.0"));
        for version in [None, Some("0.31.0")] {
            let error = home.installs.install(version).await.unwrap_err();
            assert_eq!(code(&error), Some(ErrorCode::HostCallFailed), "{releases}");
        }
        assert_eq!(home.contents(), installed("0.30.0"), "{releases}");
    }
}

// Covers: a folder that can't be written is told of before anything is
// downloaded.
// Owner: guest pack installs.
#[tokio::test]
async fn a_folder_that_cannot_be_written_costs_no_download() {
    let github = GitHub::with_releases(&["0.31.0"]).await;
    let home = Home::new(github.source());
    fs::write(home.guest(), "a file").unwrap();

    let outcome = home
        .installs
        .outcome(Some(Version([0, 31, 0])))
        .await
        .unwrap();

    assert!(
        matches!(outcome, Err(InstallError::Folder { .. })),
        "{outcome:?}"
    );
    assert_eq!(github.asked(), Vec::<String>::new());
}

// Covers: an old pack that can't be replaced keeps its record, without which
// the next call would take it for one of no known release.
// Owner: guest pack installs.
#[tokio::test]
async fn a_pack_that_cannot_be_replaced_keeps_its_record() {
    let github = GitHub::with_releases(&["0.31.0"]).await;
    let home = Home::new(github.source());
    // No file can take the name of a folder with something in it.
    fs::create_dir_all(home.guest().join(NAME).join("in the way")).unwrap();
    fs::write(home.guest().join(RECORD), "0.30.0\n").unwrap();
    let before = home.contents();

    let outcome = home
        .installs
        .outcome(Some(Version([0, 31, 0])))
        .await
        .unwrap();

    assert!(
        matches!(outcome, Err(InstallError::Folder { .. })),
        "{outcome:?}"
    );
    assert_eq!(home.contents(), before);
}

// Covers: the install is the daemon's: it goes on when the connection that
// asked is gone, also while it still looks the newest release up, calls for
// the same version join it, and it counts as work an upgrade waits for.
// Owner: guest pack installs.
#[tokio::test]
async fn an_install_outlives_who_asked_and_later_calls_join_it() {
    let gate = Arc::new(Semaphore::new(0));
    let good = pack("0.31.0");
    let github = GitHub::serving(vec![
        ("/latest".to_owned(), Answer::Latest("v0.31.0")),
        (
            path("0.31.0", SUMS),
            Answer::Held(sums(&good), Arc::clone(&gate)),
        ),
        (path("0.31.0", NAME), Answer::File(good)),
    ])
    .await;
    let home = Home::new(github.source());
    let asked = home.ask(/*version*/ None);
    github.is_asked_for("/latest").await;
    asked.abort();
    let _ = asked.await;
    github.is_asked_for(&path("0.31.0", SUMS)).await;

    let during = home.installs.under_way();
    // Polled in order, so both joined before the download goes on.
    let (one, other, ()) = tokio::join!(
        home.installs.install(Some("0.31.0")),
        home.installs.install(Some("0.31.0")),
        async { gate.add_permits(1) },
    );

    assert_eq!((one, other), (Ok("0.31.0".into()), Ok("0.31.0".into())));
    assert_eq!((during > 0, home.installs.under_way()), (true, 0));
    assert_eq!(github.asked().len(), 3);
    assert_eq!(home.contents(), installed("0.31.0"));
}

// Covers: two apps of different versions asking at once end with the newer
// one's pack, whichever asked first, and an older one waiting downloads
// nothing.
// Owner: guest pack installs.
#[tokio::test]
async fn two_versions_at_once_end_with_the_newer_one() {
    for (first, second, answers, downloads) in [
        ("0.30.0", "0.31.0", ["0.30.0", "0.31.0"], 4),
        ("0.31.0", "0.30.0", ["0.31.0", "0.31.0"], 2),
    ] {
        let gate = Arc::new(Semaphore::new(0));
        let good = pack(first);
        let mut served = vec![
            (
                path(first, SUMS),
                Answer::Held(sums(&good), Arc::clone(&gate)),
            ),
            (path(first, NAME), Answer::File(good)),
        ];
        served.extend(release(second));
        let github = GitHub::serving(served).await;
        let home = Home::new(github.source());
        let one = home.ask(Some(first));
        github.is_asked_for(&path(first, SUMS)).await;

        let (other, during) = tokio::join!(home.installs.install(Some(second)), async {
            let during = home.installs.under_way();
            gate.add_permits(1);
            during
        });

        let ended = [one.await.unwrap().unwrap(), other.unwrap()];
        assert_eq!(ended, answers.map(str::to_owned), "{first} first");
        assert_eq!(
            (during, github.asked().len()),
            (2, downloads),
            "{first} first"
        );
        assert_eq!(home.contents(), installed("0.31.0"), "{first} first");
    }
}

// Covers: a newer pack that Rho UI's own script installs while rho downloads
// an older one stays, as it does when it was there before.
// Owner: guest pack installs.
#[tokio::test]
async fn a_newer_pack_put_there_during_the_download_stays() {
    let gate = Arc::new(Semaphore::new(0));
    let good = pack("0.30.0");
    let github = GitHub::serving(vec![
        (
            path("0.30.0", SUMS),
            Answer::Held(sums(&good), Arc::clone(&gate)),
        ),
        (path("0.30.0", NAME), Answer::File(good)),
    ])
    .await;
    let home = Home::new(github.source());
    let asked = home.ask(Some("0.30.0"));
    github.is_asked_for(&path("0.30.0", SUMS)).await;

    let home = home.holds(&pack("0.31.0"), Some("0.31.0"));
    gate.add_permits(1);

    assert_eq!(asked.await.unwrap(), Ok("0.31.0".to_owned()));
    assert_eq!(home.contents(), installed("0.31.0"));
}

// Covers: a daemon that stops, or restarts, mid-download waits for no
// download, tells who asked, leaves the old pack alone, and installs nothing
// after.
// Owner: guest pack installs.
#[tokio::test]
async fn a_stopping_daemon_cuts_the_download_short() {
    let github = GitHub::serving(vec![(path("0.31.0", SUMS), Answer::Silence)]).await;
    let home = Home::new(github.source()).holds(&pack("0.30.0"), Some("0.30.0"));
    let asked = home.ask(Some("0.31.0"));
    github.is_asked_for(&path("0.31.0", SUMS)).await;

    home.stop.cancel();
    home.installs.stopped().await;

    let after = home.installs.install(Some("0.31.0")).await;
    for refused in [asked.await.unwrap(), after] {
        assert_eq!(code(&refused.unwrap_err()), Some(ErrorCode::HostCallFailed));
    }
    assert_eq!(home.contents(), installed("0.30.0"));
}

// Covers: what a killed daemon left goes at the daemon's start and with the
// next install, but not a folder Rho UI's own script may be writing to now,
// nor anything else there.
// Owner: guest pack installs.
#[cfg(unix)]
#[tokio::test]
async fn only_what_killed_installs_left_is_removed() {
    let github = GitHub::with_releases(&["0.31.0"]).await;
    let home = Home::new(github.source()).holds(b"broken", /*version*/ None);
    let folder = |name: &str, file_age: Duration| {
        let folder = home.guest().join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(NAME), "part").unwrap();
        let age = |path: &Path, age| {
            let written = SystemTime::now() - age;
            fs::File::open(path).unwrap().set_modified(written).unwrap();
        };
        age(&folder.join(NAME), file_age);
        age(&folder, LEFT_BEHIND * 2);
    };
    let names = || -> Vec<String> { home.contents().into_iter().map(|(name, _)| name).collect() };
    folder(".rho-ui-left", LEFT_BEHIND * 2);
    folder(".rho-ui-under-way", Duration::ZERO);
    folder("someone's", LEFT_BEHIND * 2);

    home.installs.sweep().await;
    assert_eq!(names(), [".rho-ui-under-way", NAME, "someone's"]);

    folder(".rho-ui-left", LEFT_BEHIND * 2);
    home.installs.install(Some("0.31.0")).await.unwrap();
    assert_eq!(names(), [".rho-ui-under-way", RECORD, NAME, "someone's"]);
}
