//! Which references an adapter claims: links on its `link_hosts`, and bare
//! ids its `reference_pattern` matches whole. rho asks its `resolve` about
//! those, and never reads them as another forge's.

use regex::{Regex, RegexBuilder};
use rho_protocol::forge_adapter::{LinkHost, PATTERN_MAX_CHARS};

/// The most bytes a compiled `reference_pattern` takes, so that a pattern
/// can't make every reference costly to read.
const PATTERN_MAX_BYTES: usize = 1 << 20;

/// The references an adapter claims.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Links {
    pub(crate) hosts: Vec<LinkHost>,
    pub(crate) pattern: Option<Pattern>,
}

/// A `reference_pattern`, anchored at both ends.
#[derive(Clone, Debug)]
pub(crate) struct Pattern(Regex);

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for Pattern {}

impl Links {
    /// What `describe` gave, or why its pattern is wrong, for the person who
    /// wrote the adapter.
    pub(crate) fn read(hosts: Vec<LinkHost>, pattern: Option<&str>) -> Result<Self, String> {
        let pattern = match pattern {
            None => None,
            Some(pattern) if pattern.chars().count() > PATTERN_MAX_CHARS => {
                return Err(format!(
                    "`reference_pattern`: longer than {PATTERN_MAX_CHARS} characters"
                ))
            }
            Some(pattern) => {
                let anchored = format!("^(?:{pattern})$");
                let compiled = RegexBuilder::new(&anchored)
                    .size_limit(PATTERN_MAX_BYTES)
                    .dfa_size_limit(PATTERN_MAX_BYTES)
                    .build()
                    .map_err(|error| format!("`reference_pattern`: {error}"))?;
                Some(Pattern(compiled))
            }
        };
        Ok(Self { hosts, pattern })
    }

    /// Whether `reference`, trimmed, is one of these: an `http` or `https`
    /// URL on one of `hosts`, or text `pattern` matches whole.
    pub(crate) fn claims(&self, reference: &str) -> bool {
        let reference = reference.trim();
        let web = ["https://", "http://"].iter().any(|scheme| {
            reference
                .get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        });
        if web {
            let host = url::Url::parse(reference)
                .ok()
                .and_then(|url| url.host_str().map(str::to_ascii_lowercase));
            return host.is_some_and(|host| self.hosts.iter().any(|link| link.matches(&host)));
        }
        self.pattern
            .as_ref()
            .is_some_and(|pattern| pattern.0.is_match(reference))
    }
}
