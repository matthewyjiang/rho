/// Whether `candidate` is a later version than `current`, by semantic
/// version precedence: a pre-release such as `3.0.0-alpha.dev` is older
/// than `3.0.0-beta.1` and `3.0.0`, and newer than every `2.x`. Build metadata is ignored, and a
/// version that does not parse is never newer or older.
pub fn version_is_newer(candidate: &str, current: &str) -> bool {
    let Some(candidate) = parse_version(candidate) else {
        return false;
    };
    let Some(current) = parse_version(current) else {
        return false;
    };
    candidate > current
}

/// Whether this rho is older than `version`, which a linked machine runs: of
/// two that can't keep a link, the older one needs the update
/// ([`rho_protocol::LinkState::NeedsUpdate`]).
pub fn this_rho_is_older_than(version: &str) -> bool {
    version_is_newer(version, env!("RHO_APP_VERSION"))
}

/// Whether `version` carries a pre-release tag, such as `3.0.0-alpha.dev`.
pub fn is_prerelease(version: &str) -> bool {
    parse_version(version).is_some_and(|version| matches!(version.stage, Stage::PreRelease(_)))
}

/// A parsed version. The derived order is semantic version precedence: the
/// numeric core first, then the stage.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    core: Vec<u64>,
    stage: Stage,
}

/// Variant order is precedence: every pre-release of a core precedes its
/// release.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    PreRelease(Vec<PreReleaseIdentifier>),
    Release,
}

/// One dot-separated part of a pre-release tag. Variant order is precedence:
/// numeric identifiers compare as numbers and precede text ones.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PreReleaseIdentifier {
    Numeric(u64),
    Text(String),
}

pub fn parse_version(version: &str) -> Option<Version> {
    let version = version.trim().trim_start_matches('v');
    let version = version
        .split_once('+')
        .map_or(version, |(version, _)| version);
    let (core, pre_release) = match version.split_once('-') {
        Some((core, pre_release)) => (core, Some(pre_release)),
        None => (version, None),
    };
    let core = core
        .split('.')
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let stage = match pre_release {
        Some(pre_release) => Stage::PreRelease(
            pre_release
                .split('.')
                .map(|identifier| match identifier.parse() {
                    Ok(number) => PreReleaseIdentifier::Numeric(number),
                    Err(_) => PreReleaseIdentifier::Text(identifier.to_owned()),
                })
                .collect(),
        ),
        None => Stage::Release,
    };
    Some(Version { core, stage })
}
