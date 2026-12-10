//! `key.rs` parses project prefixes and task keys as typed on the command line: `PEG-14`, or
//! `14` when `--project` or `PEG_PROJECT` sets a default project. Parsing is syntactic only;
//! `TaskRepository::find_by_display_id` performs the lookup.

use std::fmt;
use std::str::FromStr;

use crate::error::Error;
use crate::validate;

/// [`Prefix`] is a project prefix as typed, uppercased so `peg-14` and `PEG-14` name the same
/// task and `peg project create peg` makes the `PEG` project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix(String);

impl Prefix {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

impl FromStr for Prefix {
    type Err = String;

    /// Accepts an ASCII letter followed by ASCII letters or digits, in any case.
    fn from_str(s: &str) -> Result<Self, String> {
        validate::prefix(s).map_err(|e| e.to_string())?;
        Ok(Self(s.to_ascii_uppercase()))
    }
}

impl fmt::Display for Prefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `TaskKey` is a task reference as typed by the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKey {
    /// `PEG-14`: names its project explicitly.
    Full { prefix: Prefix, sequence: i64 },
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
            Some((prefix, n)) => Ok(Self::Full {
                prefix: prefix.parse().map_err(|_| bad())?,
                sequence: seq(n)?,
            }),
            None => Ok(Self::Bare(seq(s)?)),
        }
    }
}

impl TaskKey {
    /// Resolves to `(prefix, sequence)`, using `default_project` for a bare number.
    /// Fails with [`Error::InvalidInput`] when a bare number has no default project.
    pub fn resolve(&self, default_project: Option<&Prefix>) -> Result<(Prefix, i64), Error> {
        match self {
            Self::Full { prefix, sequence } => Ok((prefix.clone(), *sequence)),
            Self::Bare(sequence) => {
                default_project
                    .map(|p| (p.clone(), *sequence))
                    .ok_or_else(|| {
                        Error::InvalidInput(
                            format!(
                                "task '{sequence}' has no project prefix; use PREFIX-{sequence} \
                         or set --project / PEG_PROJECT"
                            )
                            .into(),
                        )
                    })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefix(s: &str) -> Prefix {
        s.parse().unwrap()
    }

    #[test]
    fn parses_full_and_bare() {
        assert_eq!(
            "PEG-14".parse(),
            Ok(TaskKey::Full {
                prefix: prefix("PEG"),
                sequence: 14
            })
        );
        assert_eq!("14".parse(), Ok(TaskKey::Bare(14)));
    }

    #[test]
    fn prefixes_are_uppercased() {
        assert_eq!(prefix("peg"), prefix("PEG"));
        assert_eq!("peg-3".parse::<TaskKey>(), "PEG-3".parse());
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
        assert!("PEG".parse::<Prefix>().is_ok());
        for s in ["", "1a", "PE-G"] {
            assert!(s.parse::<Prefix>().is_err(), "{s}");
        }
    }

    #[test]
    fn bare_needs_default_project() {
        let k = TaskKey::Bare(3);
        assert_eq!(k.resolve(Some(&prefix("PEG"))).unwrap(), (prefix("PEG"), 3));
        assert!(k.resolve(None).is_err());
        let full: TaskKey = "WEB-2".parse().unwrap();
        assert_eq!(
            full.resolve(Some(&prefix("PEG"))).unwrap(),
            (prefix("WEB"), 2)
        );
    }
}
