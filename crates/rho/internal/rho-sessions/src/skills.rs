//! Agent Skills discovery and SKILL.md parsing.
//!
//! Frontmatter follows the Agent Skills specification (name, description,
//! license, compatibility, metadata, allowed-tools) and is parsed with a real
//! YAML parser. `disable-model-invocation` is a Rho extension outside the
//! Agent Skills field set; it stays opt-in per skill and is enforced only by
//! prompt metadata injection.
//!
//! Precedence, highest first; the first source for a name wins and conflicts
//! are reported instead of hidden:
//!
//! 1. built-in skills
//! 2. loose user skills: `~/.rho/skills`, then `~/.agents/skills`
//! 3. loose project skills: nearest `.agents/skills` ancestor first
//! 4. project Agent Plugins skills: nearest `.agents/plugins` ancestor first
//! 5. user Agent Plugins skills: `~/.agents/plugins`

use std::path::{Path, PathBuf};

use crate::workspace::ProjectTrusts;

mod found;
pub mod mention;

pub use found::{
    entry_names, Candidate, Found, Origin, Standing, Unusable, UserFolder, SKILL_FILE,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillSource {
    BuiltIn,
    Filesystem {
        skill_file: PathBuf,
        owner: Option<String>,
    },
}

impl SkillSource {
    fn file(skill_file: PathBuf) -> Self {
        Self::Filesystem {
            skill_file,
            owner: None,
        }
    }

    pub(crate) fn plugin(skill_file: PathBuf, plugin: String) -> Self {
        Self::Filesystem {
            skill_file,
            owner: Some(plugin),
        }
    }
}

impl std::fmt::Display for SkillSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BuiltIn => formatter.write_str("built in to rho"),
            Self::Filesystem {
                skill_file,
                owner: None,
            } => formatter.write_str(&rho_other_agents::paths::display(skill_file)),
            Self::Filesystem {
                skill_file,
                owner: Some(owner),
            } => write!(
                formatter,
                "plugin {owner} ({})",
                rho_other_agents::paths::display(skill_file.parent().unwrap_or(skill_file))
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub disable_model_invocation: bool,
    pub source: SkillSource,
    pub contents: String,
}

const BUILTIN_SKILLS: &[&str] = &[
    include_str!("builtin_skills/rho-config/SKILL.md"),
    include_str!("builtin_skills/rho-extension-authoring/SKILL.md"),
    include_str!("builtin_skills/rho-agent-creator/SKILL.md"),
    include_str!("builtin_skills/rho-init/SKILL.md"),
    include_str!("builtin_skills/rho-workflow-authoring/SKILL.md"),
];

/// The skills of `cwd`'s workspace and the user's. Project plugins' are
/// included only under `trust`'s plugin trust.
pub fn discover(cwd: &Path, trust: ProjectTrusts) -> Vec<Skill> {
    let home = rho_other_agents::paths::home_dir();
    discover_with_home(cwd, home.as_deref(), trust)
}

pub(crate) fn find_builtin(name: &str) -> Option<Skill> {
    builtin_skills()
        .into_iter()
        .find(|skill| skill.name == name)
}

pub fn discover_with_home(cwd: &Path, home: Option<&Path>, trust: ProjectTrusts) -> Vec<Skill> {
    Found::find(cwd, home, trust).into_used()
}

pub(crate) fn discover_with_plugin_skills(
    cwd: &Path,
    home: Option<&Path>,
    plugin_skills: Vec<Candidate>,
) -> Vec<Skill> {
    Found::with_plugin_skills(cwd, home, plugin_skills).into_used()
}

fn builtin_skills() -> Vec<Skill> {
    BUILTIN_SKILLS
        .iter()
        .map(|contents| read_builtin_skill(contents).expect("embedded skills must be valid"))
        .collect()
}

fn read_builtin_skill(contents: &str) -> anyhow::Result<Skill> {
    let mut skill = parse_skill(contents, SkillSource::BuiltIn, None)?;
    if skill.name == "rho-extension-authoring" {
        let (_, reference) = include_str!("../../../../../docs/integrations/extensions.md")
            .split_once("<!-- extension-authoring -->")
            .expect("extension authoring reference in docs");
        skill.contents.push_str(reference);
    }
    Ok(skill)
}

/// The SKILL.md instructions the model sees: the document after its YAML
/// frontmatter. Name and description already appear in the skill listing,
/// and the remaining fields are client metadata, so loading omits them.
/// Documents without valid frontmatter are returned unchanged.
pub(crate) fn instructions(contents: &str) -> &str {
    crate::frontmatter::split(contents).map_or(contents, |split| {
        split.body.trim_start_matches(['\n', '\r'])
    })
}

/// Parse and validate one SKILL.md document.
///
/// `skill_path` enables the Agent Skills rule that `name` must match the
/// containing directory; built-in skills have no directory and skip it.
pub fn parse_skill(
    contents: &str,
    source: SkillSource,
    skill_path: Option<&Path>,
) -> anyhow::Result<Skill> {
    let frontmatter: SkillFrontmatter = serde_yaml_ng::from_str(frontmatter_yaml(contents)?)
        .map_err(|error| anyhow::anyhow!("invalid SKILL.md frontmatter: {error}"))?;
    validate_frontmatter(&frontmatter)?;
    if let Some(path) = skill_path {
        let directory_name = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow::anyhow!("missing skill directory name"))?;
        if frontmatter.name != directory_name {
            anyhow::bail!("skill name must match directory name");
        }
    }

    Ok(Skill {
        name: frontmatter.name,
        description: frontmatter.description,
        disable_model_invocation: frontmatter
            .disable_model_invocation
            .map(|flag| flag.0)
            .unwrap_or(false),
        source,
        contents: contents.into(),
    })
}

/// The YAML between the frontmatter fences, without the final line
/// terminator so a trailing block scalar (`description: >`) does not gain a
/// newline that would leak into listings and the 1024-character limit.
fn frontmatter_yaml(contents: &str) -> anyhow::Result<&str> {
    use crate::frontmatter::FrontmatterError;
    match crate::frontmatter::split(contents) {
        Ok(split) => Ok(split
            .yaml
            .strip_suffix('\n')
            .map_or(split.yaml, |yaml| yaml.strip_suffix('\r').unwrap_or(yaml))),
        Err(FrontmatterError::MissingOpening) => {
            anyhow::bail!("SKILL.md must start with YAML frontmatter")
        }
        Err(FrontmatterError::MissingClosing) => anyhow::bail!("unterminated YAML frontmatter"),
    }
}

/// Typed Agent Skills frontmatter plus Rho's `disable-model-invocation`
/// extension. Unknown fields are ignored, matching prior behavior and the
/// ecosystem convention that clients may add their own frontmatter fields.
#[derive(serde::Deserialize)]
struct SkillFrontmatter {
    name: String,
    description: String,
    #[expect(dead_code, reason = "type-validated only")]
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    compatibility: Option<String>,
    #[expect(dead_code, reason = "type-validated only")]
    #[serde(rename = "allowed-tools", default)]
    allowed_tools: Option<String>,
    #[serde(rename = "disable-model-invocation", default)]
    disable_model_invocation: Option<TolerantBool>,
}

/// Accepts YAML booleans plus the legacy string forms `"true"`/`"false"`
/// (case-insensitive) that the earlier hand-written parser tolerated.
#[derive(Clone, Copy)]
struct TolerantBool(bool);

impl<'de> serde::Deserialize<'de> for TolerantBool {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = TolerantBool;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a boolean or the string \"true\"/\"false\"")
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<TolerantBool, E> {
                Ok(TolerantBool(value))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<TolerantBool, E> {
                match value.to_ascii_lowercase().as_str() {
                    "true" => Ok(TolerantBool(true)),
                    "false" => Ok(TolerantBool(false)),
                    _ => Err(serde::de::Error::custom(
                        "disable-model-invocation must be true or false",
                    )),
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// Agent Skills field constraints, separate from YAML syntax parsing.
fn validate_frontmatter(frontmatter: &SkillFrontmatter) -> anyhow::Result<()> {
    validate_name(&frontmatter.name)?;
    let description_chars = frontmatter.description.chars().count();
    if description_chars == 0 || description_chars > 1024 {
        anyhow::bail!("skill description must be 1-1024 characters");
    }
    if let Some(compatibility) = &frontmatter.compatibility {
        let compatibility_chars = compatibility.chars().count();
        if compatibility_chars == 0 || compatibility_chars > 500 {
            anyhow::bail!("skill compatibility must be 1-500 characters");
        }
    }
    // `license` and `allowed-tools` (space-separated tool list) are constrained
    // by their deserialized types. `metadata` and other client fields are ignored.
    Ok(())
}

/// Whether `name` can be a skill's, and so its folder's.
pub fn validate_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty() || name.len() > 64 {
        anyhow::bail!("skill name must be 1-64 characters");
    }
    let bytes = name.as_bytes();
    if bytes.first() == Some(&b'-') || bytes.last() == Some(&b'-') || name.contains("--") {
        anyhow::bail!("skill name must use single hyphen separators");
    }
    if !bytes
        .iter()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
    {
        anyhow::bail!("skill name must be lowercase alphanumeric with hyphen separators");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    // Covers: every embedded skill is discoverable with no user skill dirs,
    // with its model-invocation gate intact.
    // Owner: skill discovery.
    #[test]
    fn discovers_embedded_skills() {
        let root = TempDir::new().unwrap();
        let skills = discover_with_home(root.path(), None, ProjectTrusts::UNTRUSTED);

        for (name, disable_model_invocation) in [
            ("rho-config", false),
            ("rho-agent-creator", true),
            ("rho-extension-authoring", false),
            ("rho-init", true),
            ("rho-workflow-authoring", false),
        ] {
            let skill = skills
                .iter()
                .find(|skill| skill.name == name)
                .unwrap_or_else(|| panic!("{name} not discovered"));
            assert_eq!(skill.source, SkillSource::BuiltIn, "{name}");
            assert_eq!(
                skill.disable_model_invocation, disable_model_invocation,
                "{name}"
            );
        }
    }

    #[test]
    fn discovers_valid_skills_in_order() {
        let home = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        write_skill(
            home.path(),
            ".rho/skills/rho-skill",
            "rho-skill",
            "rho desc",
        );
        write_skill(
            home.path(),
            ".agents/skills/agent-skill",
            "agent-skill",
            "agent desc",
        );
        write_skill(
            project.path(),
            ".agents/skills/project-skill",
            "project-skill",
            "project desc",
        );

        let skills =
            discover_with_home(project.path(), Some(home.path()), ProjectTrusts::UNTRUSTED);

        let names: Vec<_> = skills.iter().map(|skill| skill.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "agent-skill",
                "project-skill",
                "rho-agent-creator",
                "rho-config",
                "rho-extension-authoring",
                "rho-init",
                "rho-skill",
                "rho-workflow-authoring",
            ]
        );
    }

    // Covers: project skills are discovered from every ancestor of the working
    // directory, and the nearest wins when names collide.
    // Owner: skill discovery
    #[test]
    fn discovers_ancestor_skills_and_prefers_the_nearest_duplicate() {
        let home = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        let child = project.path().join("src/nested");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir(project.path().join(".git")).unwrap();
        write_skill(
            project.path(),
            ".agents/skills/dup-skill",
            "dup-skill",
            "parent desc",
        );
        write_skill(
            project.path(),
            ".agents/skills/project-skill",
            "project-skill",
            "project desc",
        );
        write_skill(
            &child,
            ".agents/skills/dup-skill",
            "dup-skill",
            "child desc",
        );

        let skills = discover_with_home(&child, Some(home.path()), ProjectTrusts::UNTRUSTED);

        assert!(
            skills.iter().any(|skill| skill.name == "project-skill"),
            "ancestor project skills are discovered"
        );

        let skill = skills
            .iter()
            .find(|skill| skill.name == "dup-skill")
            .unwrap();
        assert_eq!(skill.description, "child desc");
    }

    #[test]
    fn rejects_invalid_discovered_skills() {
        let cases = [
            ("bad-skill", "# bad", "bad-skill"),
            (
                "dir-name",
                "---\nname: other-name\ndescription: desc\n---\n",
                "other-name",
            ),
            (
                "bad--skill",
                "---\nname: bad--skill\ndescription: desc\n---\n",
                "bad--skill",
            ),
            (
                "bad-skill",
                "---\nname: bad-skill\ndescription: \n---\n",
                "bad-skill",
            ),
        ];

        for (directory, contents, rejected) in cases {
            let root = TempDir::new().unwrap();
            let skill_dir = root.path().join(".rho/skills").join(directory);
            std::fs::create_dir_all(&skill_dir).unwrap();
            std::fs::write(skill_dir.join("SKILL.md"), contents).unwrap();

            let skills =
                discover_with_home(root.path(), Some(root.path()), ProjectTrusts::UNTRUSTED);
            assert_only_builtins_excluding(&skills, rejected);
        }
    }

    #[test]
    fn skips_duplicate_skill_names_after_first_match() {
        let home = TempDir::new().unwrap();
        let project = TempDir::new().unwrap();
        write_skill(
            home.path(),
            ".rho/skills/dup-skill",
            "dup-skill",
            "first desc",
        );
        write_skill(
            home.path(),
            ".agents/skills/dup-skill",
            "dup-skill",
            "second desc",
        );

        let skills =
            discover_with_home(project.path(), Some(home.path()), ProjectTrusts::UNTRUSTED);

        let duplicates: Vec<_> = skills
            .iter()
            .filter(|skill| skill.name == "dup-skill")
            .collect();
        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0].description, "first desc");
    }

    /// Table-driven frontmatter coverage for the YAML parser and the Agent
    /// Skills validation pass.
    #[test]
    fn parses_frontmatter_variants() {
        #[derive(Debug)]
        struct Case {
            name: &'static str,
            frontmatter: &'static str,
            expected: Result<Expected, &'static str>,
        }

        #[derive(Debug)]
        struct Expected {
            name: &'static str,
            description: &'static str,
            disable_model_invocation: bool,
        }

        let cases = [
            Case {
                name: "double quoted with escapes",
                frontmatter: r#"name: quote-skill
description: "a \"quoted\" description"
"#,
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "a \"quoted\" description",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "single quoted",
                frontmatter: "name: 'quote-skill'\ndescription: 'plain'\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "plain",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "trailing comments",
                frontmatter: "name: quote-skill # the name\ndescription: desc # the desc\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "desc",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "folded multiline description",
                frontmatter: "name: quote-skill\ndescription: >-\n  first\n  second\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "first second",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "literal multiline description",
                frontmatter: "name: quote-skill\ndescription: |-\n  first\n  second\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "first\nsecond",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "clip-chomped description as last key",
                frontmatter: "name: quote-skill\ndescription: >\n  folded\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "folded",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "nested metadata and optional fields",
                frontmatter: "name: quote-skill\ndescription: desc\nlicense: MIT\ncompatibility: needs git\nmetadata:\n  author: example-org\n  version: 1.0\n  requires:\n    bins: [\"bitbucket-cli\"]\nallowed-tools: Bash(git:*) Read\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "desc",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "disable-model-invocation bool",
                frontmatter: "name: quote-skill\ndescription: desc\ndisable-model-invocation: true\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "desc",
                    disable_model_invocation: true,
                }),
            },
            Case {
                name: "disable-model-invocation string legacy form",
                frontmatter: "name: quote-skill\ndescription: desc\ndisable-model-invocation: \"True\"\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "desc",
                    disable_model_invocation: true,
                }),
            },
            Case {
                name: "unknown fields ignored",
                frontmatter: "name: quote-skill\ndescription: desc\nsome-client-field: 1\n",
                expected: Ok(Expected {
                    name: "quote-skill",
                    description: "desc",
                    disable_model_invocation: false,
                }),
            },
            Case {
                name: "missing description",
                frontmatter: "name: quote-skill\n",
                expected: Err("description"),
            },
            Case {
                name: "invalid disable-model-invocation type",
                frontmatter: "name: quote-skill\ndescription: desc\ndisable-model-invocation: 3\n",
                expected: Err("invalid type"),
            },
            Case {
                name: "invalid compatibility type",
                frontmatter: "name: quote-skill\ndescription: desc\ncompatibility: [git]\n",
                expected: Err("invalid type"),
            },
        ];
        for case in cases {
            let contents = format!("---\n{}---\n# body\n", case.frontmatter);
            let result = parse_skill(&contents, SkillSource::BuiltIn, None);
            match &case.expected {
                Ok(expected) => {
                    let skill = result.unwrap_or_else(|error| {
                        panic!("{}: expected success, got {error}", case.name)
                    });
                    assert_eq!(skill.name, expected.name, "{}", case.name);
                    assert_eq!(skill.description, expected.description, "{}", case.name);

                    assert_eq!(
                        skill.disable_model_invocation, expected.disable_model_invocation,
                        "{}",
                        case.name
                    );
                }
                Err(fragment) => {
                    let error = result
                        .err()
                        .unwrap_or_else(|| panic!("{}: expected failure", case.name));
                    assert!(
                        error.to_string().contains(fragment),
                        "{}: error `{error}` should mention `{fragment}`",
                        case.name
                    );
                }
            }
        }
    }

    #[test]
    fn rejects_overlong_compatibility() {
        let compatibility = "aaaaaaaaaa ".repeat(60);
        assert!(compatibility.chars().count() > 500);
        let contents = format!(
            "---\nname: quote-skill\ndescription: desc\ncompatibility: {compatibility}\n---\n"
        );
        let error = parse_skill(&contents, SkillSource::BuiltIn, None).unwrap_err();
        assert!(error.to_string().contains("compatibility"));
    }

    // Covers: loaded skill instructions omit frontmatter and leading blank
    // lines, and leave documents without complete frontmatter untouched.
    // Owner: skill loading.
    #[test]
    fn instructions_strip_frontmatter() {
        for (contents, expected) in [
            (
                "---\nname: a\ndescription: d\n---\n\n# Body\nrules\n",
                "# Body\nrules\n",
            ),
            ("# No frontmatter\n", "# No frontmatter\n"),
            (
                "---\nname: a\n# unterminated\n",
                "---\nname: a\n# unterminated\n",
            ),
        ] {
            assert_eq!(instructions(contents), expected, "{contents:?}");
        }
    }

    // Covers: every docs URL linked from built-in skills and `file_only`
    // settings metadata resolves to an existing markdown page under `docs/`.
    // Owner: embedded skill and settings doc links.
    #[test]
    fn builtin_skill_and_settings_doc_links_exist() {
        const DOCS_PREFIX: &str = "https://matthewyjiang.github.io/rho/";
        let docs_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../docs");
        assert!(
            docs_root.is_dir(),
            "expected docs directory at {}",
            docs_root.display()
        );

        let mut routes: Vec<(String, String)> = Vec::new();
        for skill in builtin_skills() {
            let mut rest = skill.contents.as_str();
            while let Some(index) = rest.find(DOCS_PREFIX) {
                let after = &rest[index + DOCS_PREFIX.len()..];
                let end = after
                    .find(|ch: char| {
                        ch.is_whitespace() || matches!(ch, '`' | ')' | ']' | '"' | '\'' | ',' | ';')
                    })
                    .unwrap_or(after.len());
                let raw = after[..end].trim_end_matches('.');
                routes.push((format!("skill {}", skill.name), raw.to_owned()));
                rest = &after[end..];
            }
        }
        assert!(
            !routes.is_empty(),
            "expected at least one docs URL in embedded built-in skills"
        );

        for table in crate::config::agent_schema().schema.file_only {
            let route = table
                .docs
                .strip_prefix(DOCS_PREFIX)
                .or_else(|| table.docs.strip_prefix('/'))
                .unwrap_or(&table.docs);
            routes.push((format!("file_only {}", table.key), route.to_owned()));
        }

        for (source, raw_route) in routes {
            let page = raw_route.split('#').next().unwrap_or("").trim_matches('/');
            assert!(!page.is_empty(), "{source} links to empty docs route");
            let md = docs_root.join(format!("{page}.md"));
            let index_md = docs_root.join(page).join("index.md");
            assert!(
                md.is_file() || index_md.is_file(),
                "{source} links to `{raw_route}`, but neither {} nor {} exists",
                md.display(),
                index_md.display()
            );
        }
    }

    /// Asserts the discovered skills are exactly the built-ins, minus the one
    /// rejected skill. Derived from `builtin_skills()` so this stays correct
    /// as built-ins are added or removed without editing every rejection test.
    fn assert_only_builtins_excluding(skills: &[Skill], rejected: &str) {
        let mut expected: Vec<_> = builtin_skills()
            .into_iter()
            .filter(|skill| skill.name != rejected)
            .map(|skill| skill.name)
            .collect();
        expected.sort_by_key(|a| a.to_ascii_lowercase());

        let mut actual: Vec<_> = skills.iter().map(|skill| skill.name.as_str()).collect();
        actual.sort_by_key(|a| a.to_ascii_lowercase());

        assert_eq!(actual, expected);
    }

    fn write_skill(root: &Path, relative_dir: &str, name: &str, description: &str) {
        let skill_dir = root.join(relative_dir);
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\n# {name}\n"),
        )
        .unwrap();
    }
}
