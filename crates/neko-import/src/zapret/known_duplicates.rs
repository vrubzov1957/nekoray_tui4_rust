//! The vendored registry of near-duplicate zapret strategies — **documentation only**.
//!
//! # What problem this solves
//!
//! The `zapretgui` supplier ships 140 nfqws1 rows and 2 nfqws2 rows, and the note that reached the
//! maintainer was that these are "different versions of Flowseal under different masks". A read of
//! the command lines does not support that: no zapretgui row is a strict near-duplicate of a Flowseal
//! row in the shipped catalog, while some pairs *are* the same family and one pair inside zapretgui
//! differs by sixteen lines out of 241. Without a written record, the next person to look at the
//! catalogue either re-derives all of it or deletes rows on the strength of a name.
//!
//! # What it is NOT
//!
//! It is **not a filter**. [`super::known_bad::KnownBad`] is a `SeedFilter` input and an entry in
//! that file removes a row; this module has no production caller at all. Nothing is skipped, hidden,
//! merged or renamed (`ADR-0198`). The list is embedded and parsed so that a malformed claim fails
//! the gates rather than rotting unnoticed — the same reason the strategy pack is embedded — but the
//! parsed value ends here.
//!
//! # Why a relationship is a closed set
//!
//! "Duplicate" is the word that would cause damage. `strict-near-duplicate` says the mechanisms are
//! the same and only parameters moved; `same-lineage` says the ancestry is shared but the command
//! lines differ functionally; `name-only` says the pair is **not** a duplicate and is recorded only
//! so a later sweep does not promote it on the strength of a shared token. A free-text relationship
//! would let an opinion slip in as a classification.

use neko_domain::EngineFamily;
use serde::{Deserialize, Serialize};

/// The committed file, read at build time so a packaged run does not need the repository beside it.
pub const EMBEDDED: &str = include_str!("../../../../packaging/zapret-pack/known-duplicates.toml");

/// The file's shape: a flat list of `[[duplicate]]` tables.
#[derive(Debug, Deserialize)]
struct File {
    #[serde(default)]
    duplicate: Vec<Row>,
}

/// One `[[duplicate]]` table, exactly as written.
#[derive(Debug, Deserialize)]
struct Row {
    source: String,
    engine: String,
    name: String,
    analogue_source: String,
    analogue_engine: String,
    analogue_name: String,
    relationship: String,
    differences: String,
    evidence: String,
}

/// How close a pair actually is, as a closed set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Relationship {
    /// The same mechanism, with only parameter or cosmetic edits.
    StrictNearDuplicate,
    /// Shared ancestry and family, but meaningful functional differences.
    SameLineage,
    /// **Not** a duplicate: only the name resembles the other strategy.
    NameOnly,
}

impl Relationship {
    /// The file's own spelling, so a report quotes it rather than paraphrasing it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StrictNearDuplicate => "strict-near-duplicate",
            Self::SameLineage => "same-lineage",
            Self::NameOnly => "name-only",
        }
    }
}

/// One documented pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub source: String,
    pub engine: EngineFamily,
    /// The upstream name, without the ` [source]` suffix a display name carries.
    pub name: String,
    pub analogue_source: String,
    pub analogue_engine: EngineFamily,
    pub analogue_name: String,
    pub relationship: Relationship,
    pub differences: String,
    pub evidence: String,
}

/// The whole file, parsed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownDuplicates {
    entries: Vec<Entry>,
}

impl KnownDuplicates {
    /// The committed list.
    ///
    /// # Panics
    ///
    /// Never in a correct build: the file is part of this crate's sources, and
    /// `the_committed_file_parses` fails the tests if it stops being valid.
    #[must_use]
    pub fn embedded() -> Self {
        Self::parse(EMBEDDED).expect("the committed known-duplicates.toml is valid")
    }

    /// Parse the list.
    ///
    /// # Errors
    ///
    /// A TOML error, an unknown engine or relationship, an empty required field, or two entries for
    /// the same pair — two relationships for one pair is a contradiction, and picking one silently
    /// would make the file's answer depend on its order.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|error| error.to_string())?;
        let mut entries: Vec<Entry> = Vec::with_capacity(file.duplicate.len());
        for row in file.duplicate {
            let engine = parse_engine(&row.engine)?;
            let analogue_engine = parse_engine(&row.analogue_engine)?;
            let relationship = match row.relationship.as_str() {
                "strict-near-duplicate" => Relationship::StrictNearDuplicate,
                "same-lineage" => Relationship::SameLineage,
                "name-only" => Relationship::NameOnly,
                other => {
                    return Err(format!(
                        "`{other}` is not a relationship: `strict-near-duplicate`, \
                         `same-lineage` or `name-only`"
                    ));
                }
            };
            for (field, value) in [
                ("source", &row.source),
                ("name", &row.name),
                ("analogue_source", &row.analogue_source),
                ("analogue_name", &row.analogue_name),
                ("differences", &row.differences),
                ("evidence", &row.evidence),
            ] {
                if value.trim().is_empty() {
                    return Err(format!("a duplicate has an empty `{field}`"));
                }
            }
            let entry = Entry {
                source: row.source.trim().to_owned(),
                engine,
                name: row.name.trim().to_owned(),
                analogue_source: row.analogue_source.trim().to_owned(),
                analogue_engine,
                analogue_name: row.analogue_name.trim().to_owned(),
                relationship,
                differences: row.differences.trim().to_owned(),
                evidence: row.evidence.trim().to_owned(),
            };
            if entries.iter().any(|seen| same_pair(seen, &entry)) {
                return Err(format!(
                    "{} [{}] is compared twice",
                    entry.name, entry.source
                ));
            }
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// Every documented pair, for a report that has to name what it compared.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether the list is empty, which is a legitimate state rather than an error.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

fn parse_engine(value: &str) -> Result<EngineFamily, String> {
    match value.trim() {
        "z1" => Ok(EngineFamily::Nfqws1),
        "z2" => Ok(EngineFamily::Nfqws2),
        other => Err(format!(
            "`{other}` is not an engine: a duplicate names `z1` or `z2`"
        )),
    }
}

fn same_pair(left: &Entry, right: &Entry) -> bool {
    left.engine == right.engine
        && left.source.eq_ignore_ascii_case(&right.source)
        && left.name == right.name
        && left.analogue_engine == right.analogue_engine
        && left
            .analogue_source
            .eq_ignore_ascii_case(&right.analogue_source)
        && left.analogue_name == right.analogue_name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one() -> &'static str {
        r#"
[[duplicate]]
source = "zapretgui"
engine = "z2"
name = "general ALT9 1.9.5"
analogue_source = "zapretgui"
analogue_engine = "z2"
analogue_name = "general ALT9 1.9.4"
relationship = "strict-near-duplicate"
differences = "one header and fifteen substitutions"
evidence = "diff of two 241-line presets"
"#
    }

    #[test]
    fn the_committed_file_parses() {
        // No count is pinned: the registry grows as pairs are measured, and a fixed count would make
        // a new, well-evidenced entry look like a regression. What has to stay true is the shape.
        let known = KnownDuplicates::embedded();
        assert!(
            !known.is_empty(),
            "an empty registry would make the guard below vacuous"
        );
        for entry in known.entries() {
            assert!(
                !entry.name.is_empty()
                    && !entry.analogue_name.is_empty()
                    && !entry.differences.is_empty()
                    && !entry.evidence.is_empty(),
                "a pair without differences or evidence is an opinion: {entry:?}"
            );
        }
    }

    #[test]
    fn the_registry_is_not_a_seed_filter() {
        // The decision this guards: a documented near-duplicate is still installed. `known-bad.toml`
        // is the only file that removes a row, and the two must stay separate (`ADR-0198`).
        use crate::zapret::known_bad::KnownBad;
        let known_bad = KnownBad::embedded();
        for entry in KnownDuplicates::embedded().entries() {
            assert!(
                known_bad
                    .find(&entry.source, entry.engine, &entry.name)
                    .is_none(),
                "{} [{}] is documented as a duplicate but is skipped at seeding",
                entry.name,
                entry.source
            );
        }
    }

    #[test]
    fn a_pair_matches_its_own_coordinates_and_nothing_else() {
        let known = KnownDuplicates::parse(one()).expect("valid");
        let entry = &known.entries()[0];
        assert_eq!(entry.relationship, Relationship::StrictNearDuplicate);
        assert_eq!(entry.relationship.as_str(), "strict-near-duplicate");
        assert_eq!(entry.engine, EngineFamily::Nfqws2);
        assert_eq!(entry.analogue_engine, EngineFamily::Nfqws2);
    }

    #[test]
    fn an_unknown_engine_or_relationship_is_refused() {
        let engine = one().replace("engine = \"z2\"", "engine = \"z3\"");
        assert!(KnownDuplicates::parse(&engine).is_err());
        let relationship = one().replace(
            "relationship = \"strict-near-duplicate\"",
            "relationship = \"basically-the-same\"",
        );
        assert!(KnownDuplicates::parse(&relationship).is_err());
    }

    #[test]
    fn an_entry_without_evidence_is_refused() {
        let bare = one().replace(
            "evidence = \"diff of two 241-line presets\"",
            "evidence = \"  \"",
        );
        assert!(KnownDuplicates::parse(&bare).is_err());
    }

    #[test]
    fn the_same_pair_twice_is_refused() {
        let twice = format!("{}{}", one(), one());
        let error = KnownDuplicates::parse(&twice).expect_err("two relationships for one pair");
        assert!(error.contains("compared twice"), "{error}");
    }

    #[test]
    fn an_empty_list_is_not_an_error() {
        assert!(
            KnownDuplicates::parse("# nothing compared\n")
                .expect("valid")
                .is_empty()
        );
    }
}
