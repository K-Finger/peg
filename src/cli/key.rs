// `key.rs` parses task keys as typed on the command line: `PEG-14`, or `14` when
// `--project` or `PEG_PROJECT` sets a default project. Parsing is syntactic only;
// `TaskRepository::find_by_display_id` performs the lookup.

use std::str::FromStr;

use crate::error::Error;
use crate::validate;

/// `TaskKey` is a task reference as typed by the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKey {
    /// `PEG-14`: names its project explicitly.
    Full { prefix: String, sequence: i64 },
    /// `14`: belongs to the default project.
    Bare(i64),
}

impl FromStr for TaskKey {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("invalid task key '{s}': expected PREFIX-N or N");
        // Digits only: `i64::parse` alone would accept `+14`, giving one task two spellings.
        let seq = |n: &str| {
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            n.parse::<i64>().ok().filter(|n| *n > 0).ok_or_else(bad)
        };
        match s.rsplit_once('-') {
            Some((prefix, n)) => {
                validate::prefix(prefix).map_err(|_| bad())?;
                Ok(Self::Full {
                    prefix: prefix.to_string(),
                    sequence: seq(n)?,
                })
            }
            None => Ok(Self::Bare(seq(s)?)),
        }
    }
}

/// Validates `--project` and `PEG_PROJECT` with the project prefix rule.
pub fn parse_project(s: &str) -> Result<String, String> {
    validate::prefix(s).map_err(|e| e.to_string())?;
    Ok(s.to_string())
}

impl TaskKey {
    /// Resolves to `(prefix, sequence)`, using `default_project` for a bare number.
    /// Fails with `Error::InvalidInput` when a bare number has no default project.
    pub fn resolve(&self, default_project: Option<&str>) -> Result<(String, i64), Error> {
        match self {
            Self::Full { prefix, sequence } => Ok((prefix.clone(), *sequence)),
            Self::Bare(sequence) => default_project
                .map(|p| (p.to_string(), *sequence))
                .ok_or_else(|| {
                    Error::InvalidInput(format!(
                        "task '{sequence}' has no project prefix; use PREFIX-{sequence} \
                         or set --project / PEG_PROJECT"
                    ))
                }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_and_bare() {
        assert_eq!(
            "PEG-14".parse(),
            Ok(TaskKey::Full {
                prefix: "PEG".into(),
                sequence: 14
            })
        );
        assert_eq!("14".parse(), Ok(TaskKey::Bare(14)));
    }

    #[test]
    fn rejects_malformed() {
        for s in [
            "",
            "PEG-",
            "-3",
            "PEG-x",
            "0",
            "PEG-0",
            "-1",
            "+1",
            "PEG-+1",
            "PEG--3",
            "1abc-3",
            "!-3",
            "PEG-99999999999999999999",
        ] {
            assert!(s.parse::<TaskKey>().is_err(), "{s}");
        }
    }

    #[test]
    fn project_must_be_a_valid_prefix() {
        assert!(parse_project("PEG").is_ok());
        for s in ["", "1a", "PE-G"] {
            assert!(parse_project(s).is_err(), "{s}");
        }
    }

    #[test]
    fn bare_needs_default_project() {
        let k = TaskKey::Bare(3);
        assert_eq!(k.resolve(Some("PEG")).unwrap(), ("PEG".into(), 3));
        assert!(k.resolve(None).is_err());
        let full: TaskKey = "WEB-2".parse().unwrap();
        assert_eq!(full.resolve(Some("PEG")).unwrap(), ("WEB".into(), 2));
    }
}
