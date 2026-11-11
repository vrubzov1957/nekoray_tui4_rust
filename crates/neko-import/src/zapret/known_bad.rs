//! The vendored list of strategies a seed must **not** install, and why.
//!
//! # What problem this solves
//!
//! A strategy the engine refuses, or one that answers nothing while the same machine answers without
//! it, is not a strategy with a low score — it is a row that costs the user a test run to learn what
//! the project already measured. A full sweep of the catalog (2026-11-10, 18:54–19:33) produced 20
//! `unusable` and 6 `harmful` rows out of 192, and a user reading the list has no way to tell them
//! from the 166 that work: `unusable` rows carry no degree at all (ADR-0092) and `harmful` ones are
//! suppressed the same way, so both look like "not measured yet".
//!
//! # What it is not
//!
//! It is a **seeding filter, not a corpus edit.** No file under `fixtures/zapret/corpus/` or
//! `fixtures/zapret2/presets/` is touched, and no `curated*.toml` entry is removed: the row is simply
//! not written. `--include-skipped` puts it back, and deleting an entry from this file does the same
//! thing with less ceremony — which is the point, because the measurement that produced a verdict can
//! be superseded by a better one without anyone re-deriving what the corpus should contain.
//!
//! # Why the key is a triple
//!
//! `(source, engine, upstream name)`. The slug is not a key: it changes when the supplier or the name
//! changes (ADR-0081), and it is derived from both. The engine is part of the key because the same
//! name genuinely exists twice — `general ALT11 [flowseal]` is one row per engine (ADR-0086), and it is
//! exactly the pair this file needs to separate: the z2 row was measured `harmful` while the z1 row was
//! not.
//!
//! # Why a verdict has to carry evidence
//!
//! An entry without a measurement is an opinion, and an opinion must not decide what a user can see.
//! The file originally held seven measured entries; iteration 70 found that six of them were defects
//! in **our** compiler and importer rather than properties of the strategies (`ADR-0191`…`ADR-0193`)
//! and that the seventh was a `harmful` measurement of one network on one day, not a strategy that
//! cannot run. The list is therefore **empty now**, and that emptiness is the result: each entry needs
//! the engine's own refusal plus the measurement that produced it, and today there is none. The
//! nineteen same-family candidates that were never re-measured stayed comments, not entries — one of
//! the twenty `unusable` rows turned out to be `broken-by-conversion` only when re-measured, which is
//! the concrete reason "same family, same verdict" is not a measurement.

use neko_domain::{EngineFamily, TestOutcome};
use serde::{Deserialize, Serialize};

/// The committed file, read at build time.
///
/// Embedded rather than read from disk for the same reason the strategy pack is
/// (`neko-control/src/zapret.rs`): a packaged run has no repository beside it, and a filter that
/// silently does nothing when the file is absent would be worse than no filter — the user would see a
/// catalogue that looks filtered and is not.
pub const EMBEDDED: &str = include_str!("../../../../packaging/zapret-pack/known-bad.toml");

/// The file's shape: a flat list of `[[skip]]` tables.
#[derive(Debug, Deserialize)]
struct File {
    #[serde(default)]
    skip: Vec<Row>,
}

/// One `[[skip]]` table, exactly as written.
///
/// `verdict` is a `String` rather than [`TestOutcome`] because the file carries one value that the
/// outcome vocabulary does not: `broken-by-conversion`. It is not a fourth kind of failure — it is
/// `unusable` whose cause is ours — so it maps onto [`TestOutcome::Unusable`] with the reason saying
/// which half is at fault, and a *typo* in the field is refused rather than silently mapped.
#[derive(Debug, Deserialize)]
struct Row {
    source: String,
    engine: String,
    name: String,
    verdict: String,
    reason: String,
    #[serde(default)]
    evidence: String,
}

/// What the file's `verdict` field may say, as a closed set.
///
/// Three spellings, and the third is the reason this is an enum rather than a [`TestOutcome`]: the
/// outcome vocabulary has no way to say *whose fault it is*. `broken-by-conversion` is `unusable`
/// whose cause is our own importer, and the file requires it to be **temporary** — the day the defect
/// is fixed, the entry has to be found and deleted, not quietly re-read as "unusable forever".
///
/// Keeping the verdict distinct from the outcome means the report can say which of the three it was,
/// instead of printing `unusable` over a strategy that is perfectly good on a machine that can read
/// its blob. That distinction is the whole point: a row that reads "bad" when the truth is "we broke
/// it" is the same class of mistake as a `9/9` read off the wrong engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The engine refused to start it on the machine that measured it.
    Unusable,
    /// It answered nothing while both controls answered on their own path.
    Harmful,
    /// It is sound; **we** broke it. Temporary by construction.
    BrokenByConversion,
}

impl Verdict {
    /// The verdict the outcome vocabulary can express.
    #[must_use]
    pub const fn outcome(self) -> TestOutcome {
        match self {
            Self::Unusable | Self::BrokenByConversion => TestOutcome::Unusable,
            Self::Harmful => TestOutcome::Harmful,
        }
    }

    /// The file's own spelling, so a report quotes it rather than paraphrasing it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unusable => "unusable",
            Self::Harmful => "harmful",
            Self::BrokenByConversion => "broken-by-conversion",
        }
    }
}

/// One strategy a seed must not install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Who wrote the strategy — the first token of its display name, not the repository it came from.
    pub source: String,
    pub engine: EngineFamily,
    /// The **upstream** name, without the ` [source]` suffix a display name carries.
    pub name: String,
    /// The verdict as the file spells it, which is one value more than [`TestOutcome`] has.
    pub verdict: Verdict,
    /// The engine's own words, so a reader can see what was measured rather than that something was.
    pub reason: String,
    /// When and how it was measured.
    pub evidence: String,
}

impl Entry {
    /// The verdict in the vocabulary the rest of the product speaks.
    #[must_use]
    pub const fn outcome(&self) -> TestOutcome {
        self.verdict.outcome()
    }
}

/// The whole file, parsed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KnownBad {
    entries: Vec<Entry>,
}

impl KnownBad {
    /// The committed list.
    ///
    /// # Panics
    ///
    /// Never in a correct build: the file is part of this crate's sources, and
    /// `the_committed_file_parses` fails the build's tests if it stops being valid. A missing or
    /// malformed list is a build error, not a runtime one — the alternative is a seed that silently
    /// installs what the project measured as harmful.
    #[must_use]
    pub fn embedded() -> Self {
        Self::parse(EMBEDDED).expect("the committed known-bad.toml is valid")
    }

    /// Parse the list.
    ///
    /// # Errors
    ///
    /// A TOML error, an unknown `engine` (`z1`/`z2` are the only two), an unknown `verdict`, an empty
    /// `source`/`name`/`reason`, or two entries for the same `(source, engine, name)` — two verdicts
    /// for one strategy is a contradiction, and picking one of them silently would make the file's
    /// answer depend on its order.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|error| error.to_string())?;
        let mut entries: Vec<Entry> = Vec::with_capacity(file.skip.len());
        for row in file.skip {
            let engine = match row.engine.as_str() {
                "z1" => EngineFamily::Nfqws1,
                "z2" => EngineFamily::Nfqws2,
                other => {
                    return Err(format!(
                        "`{other}` is not an engine: a skip names `z1` or `z2`"
                    ));
                }
            };
            let verdict = match row.verdict.as_str() {
                "unusable" => Verdict::Unusable,
                "harmful" => Verdict::Harmful,
                // Not a fourth vocabulary item: `unusable` whose cause is our own conversion, which
                // the reason states. Kept as its own spelling in the file because the day the defect
                // is fixed, every one of these entries has to be found and deleted.
                "broken-by-conversion" => Verdict::BrokenByConversion,
                other => {
                    return Err(format!(
                        "`{other}` is not a verdict: `unusable`, `harmful` or `broken-by-conversion`"
                    ));
                }
            };
            for (field, value) in [
                ("source", &row.source),
                ("name", &row.name),
                ("reason", &row.reason),
            ] {
                if value.trim().is_empty() {
                    return Err(format!("a skip has an empty `{field}`"));
                }
            }
            let entry = Entry {
                source: row.source.trim().to_owned(),
                engine,
                name: row.name.trim().to_owned(),
                verdict,
                reason: row.reason.trim().to_owned(),
                evidence: row.evidence.trim().to_owned(),
            };
            if entries.iter().any(|seen| {
                seen.engine == entry.engine
                    && seen.source.eq_ignore_ascii_case(&entry.source)
                    && seen.name == entry.name
            }) {
                return Err(format!(
                    "{} [{}] on {:?} is listed twice",
                    entry.name, entry.source, entry.engine
                ));
            }
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// The entry that matches `source`/`engine`/`name`, if the file lists one.
    ///
    /// `name` is the **upstream** name: the file is written in the vocabulary of the corpus, not of
    /// the display name, because a display name carries the source it was imported from and would
    /// have to be rewritten if the source changed.
    #[must_use]
    pub fn find(&self, source: &str, engine: EngineFamily, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| {
            entry.engine == engine
                && entry.source.eq_ignore_ascii_case(source)
                && entry.name == name.trim()
        })
    }

    /// Every entry, for a report that has to name what it skipped.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// `true` when the file lists nothing, which is a legitimate state rather than an error.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one() -> &'static str {
        r#"
[[skip]]
source = "flowseal"
engine = "z2"
name = "general ALT11"
verdict = "harmful"
reason = "0/9 answered, both controls answered"
evidence = "2026-11-11 13:54 MSK"
"#
    }

    #[test]
    fn the_committed_file_parses() {
        // The file is `include_str!`d, so a malformed one is a build that compiles and a seed that
        // refuses at the first run. This test is where that becomes a test failure instead.
        //
        // It does **not** assert a count. It used to assert seven, which made "how many strategies
        // cannot be launched" a constant in a test — so emptying the file after iteration 70 fixed
        // the last six would have looked like a regression rather than like the result. What has to
        // stay true is the shape: the file parses, and every entry it does carry is complete enough
        // to act on.
        let known = KnownBad::embedded();
        for entry in known.entries() {
            assert!(
                !entry.name.is_empty() && !entry.reason.is_empty() && !entry.evidence.is_empty(),
                "an entry without a name, a reason or evidence is an opinion: {entry:?}"
            );
        }
    }

    #[test]
    fn an_entry_matches_its_own_triple_and_nothing_else() {
        let known = KnownBad::parse(one()).expect("valid");
        assert!(
            known
                .find("flowseal", EngineFamily::Nfqws2, "general ALT11")
                .is_some()
        );
        // The engine is part of the key: the z1 row of that name was never measured.
        assert!(
            known
                .find("flowseal", EngineFamily::Nfqws1, "general ALT11")
                .is_none()
        );
        // And so is the source: `general ALT11` exists under more than one supplier.
        assert!(
            known
                .find("zapretgui", EngineFamily::Nfqws2, "general ALT11")
                .is_none()
        );
        assert!(
            known
                .find("flowseal", EngineFamily::Nfqws2, "general ALT")
                .is_none()
        );
    }

    #[test]
    fn the_file_carries_the_reason_and_the_measurement() {
        let known = KnownBad::parse(one()).expect("valid");
        let entry = known
            .find("flowseal", EngineFamily::Nfqws2, "general ALT11")
            .expect("the entry");
        assert_eq!(entry.outcome(), TestOutcome::Harmful);
        assert_eq!(entry.verdict, Verdict::Harmful);
        assert_eq!(entry.reason, "0/9 answered, both controls answered");
        assert!(entry.evidence.contains("2026-11-11"));
    }

    #[test]
    fn an_unknown_engine_or_verdict_is_refused() {
        // A typo must not silently skip nothing (a gate that never fires) or skip everything.
        let engine = one().replace("engine = \"z2\"", "engine = \"z3\"");
        assert!(KnownBad::parse(&engine).is_err());
        let verdict = one().replace("verdict = \"harmful\"", "verdict = \"bad\"");
        assert!(KnownBad::parse(&verdict).is_err());
    }

    #[test]
    fn the_same_strategy_twice_is_refused() {
        let twice = format!("{}{}", one(), one());
        let error = KnownBad::parse(&twice).expect_err("two verdicts for one strategy");
        assert!(error.contains("listed twice"), "{error}");
    }

    #[test]
    fn broken_by_conversion_is_unusable_and_says_so() {
        // The vocabulary has three outcomes and the file has three verdicts; the third is not a
        // fourth outcome but a cause, and the reason has to be what distinguishes it.
        let text = one().replace(
            "verdict = \"harmful\"",
            "verdict = \"broken-by-conversion\"",
        );
        let known = KnownBad::parse(&text).expect("valid");
        let entry = known
            .find("flowseal", EngineFamily::Nfqws2, "general ALT11")
            .expect("the entry");
        assert_eq!(entry.outcome(), TestOutcome::Unusable);
        // The distinction the outcome vocabulary cannot carry: it is `unusable`, and it is *ours*.
        assert_eq!(entry.verdict, Verdict::BrokenByConversion);
        assert_eq!(entry.verdict.as_str(), "broken-by-conversion");
    }

    #[test]
    fn an_empty_list_is_not_an_error() {
        let known = KnownBad::parse("# nothing measured\n").expect("valid");
        assert!(known.is_empty());
        assert!(
            known
                .find("flowseal", EngineFamily::Nfqws1, "general ALT")
                .is_none()
        );
    }
}
