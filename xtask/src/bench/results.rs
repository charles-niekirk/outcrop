//! Result files: what a run wrote, and those that were saved to compare with.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail, ensure};

use super::format::{FORMAT, Record};

/// Far more than any result needs, so that a wrong file cannot use up the memory.
const LARGEST: u64 = 1 << 20;

/// The file of a saved result. Names cannot leave the folder.
pub fn saved(folder: &Path, name: &str) -> Result<PathBuf> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    ensure!(
        !name.is_empty() && name.len() <= 64 && name.chars().all(plain),
        "{name:?} is no name for a result: use at most 64 letters, digits, - and _"
    );
    Ok(folder.join(name).with_extension("ron"))
}

/// What CI compares with, which only `bench counters --update` writes.
pub const EXPECTED_COUNTS: &str = "counters-small";

/// Like [`saved`], for writing.
pub fn to_save(folder: &Path, name: &str) -> Result<PathBuf> {
    // Also in other letters: some systems do not tell them apart.
    ensure!(
        !name.eq_ignore_ascii_case(EXPECTED_COUNTS),
        "{name:?} is taken by the counts that CI expects"
    );
    saved(folder, name)
}

pub fn load(path: &Path) -> Result<Record> {
    let shown = path.display();
    let size = std::fs::metadata(path)
        .with_context(|| format!("there is no result {shown}"))?
        .len();
    ensure!(size <= LARGEST, "{shown} is too large to be a result");
    let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {shown}"))?;
    let record: Record = ron::from_str(&text)
        .with_context(|| format!("{shown} is damaged, or from another version of the benchmark"))?;
    if record.format != FORMAT {
        bail!(
            "{shown} has format {}, and this version reads {FORMAT}",
            record.format
        );
    }
    Ok(record)
}

pub fn write(path: &Path, record: &Record) -> Result<()> {
    let text = ron::ser::to_string_pretty(record, ron::ser::PrettyConfig::default())?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text + "\n").with_context(|| format!("cannot write {}", path.display()))
}

/// The counts that are not the same in both, one line each.
pub fn differing_counters(old: &Record, new: &Record) -> Vec<String> {
    let mut names: Vec<&String> = old.counters.keys().chain(new.counters.keys()).collect();
    names.sort_unstable();
    names.dedup();
    let show = |value: Option<&u64>| value.map_or("-".to_owned(), u64::to_string);
    (names.into_iter())
        .filter(|name| old.counters.get(*name) != new.counters.get(*name))
        .map(|name| {
            let (old, new) = (old.counters.get(name), new.counters.get(name));
            format!("{name}: {} before, {} now", show(old), show(new))
        })
        .collect()
}

/// How a result differs from an earlier one.
pub fn compare(old: &Record, new: &Record) -> Result<String> {
    ensure!(
        old.bench == new.bench,
        "that result is of the benchmark {:?}, not {:?}",
        old.bench,
        new.bench
    );
    let mut text = String::new();
    // Writing to a string cannot fail.
    for key in ["cpu", "gpu", "system", "commit"] {
        let (before, now) = (old.info.get(key), new.info.get(key));
        if before != now {
            let _ = writeln!(text, "{key} differs: {before:?} before, {now:?} now");
        }
    }
    for (name, now) in &new.values {
        let Some(before) = old.values.get(name) else {
            let _ = writeln!(text, "{name:<32} {:>12} -> {now:>12.3}", "-");
            continue;
        };
        let change = if *before == 0.0 {
            String::new()
        } else {
            format!("{:+.1} %", (now - before) / before * 100.0)
        };
        let _ = writeln!(text, "{name:<32} {before:>12.3} -> {now:>12.3}  {change}");
    }
    for (name, before) in &old.values {
        if !new.values.contains_key(name) {
            let _ = writeln!(text, "{name:<32} {before:>12.3} -> {:>12}", "gone");
        }
    }
    let counters = differing_counters(old, new);
    if counters.is_empty() {
        let _ = writeln!(text, "all {} counters are the same", new.counters.len());
    }
    for line in counters {
        let _ = writeln!(text, "{line}");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            format: FORMAT,
            bench: "tick".into(),
            values: [("a".to_owned(), 2.0)].into(),
            counters: [("c".to_owned(), 7)].into(),
            ..Record::default()
        }
    }

    #[test]
    fn names_stay_in_their_folder() {
        let folder = Path::new("results");
        assert_eq!(
            saved(folder, "phase-1_b").unwrap(),
            folder.join("phase-1_b.ron")
        );
        for bad in [
            "",
            "..",
            "../a",
            "a/b",
            "a\\b",
            "/a",
            "a.ron",
            &"a".repeat(65),
        ] {
            assert!(saved(folder, bad).is_err(), "{bad:?}");
            assert!(to_save(folder, bad).is_err(), "{bad:?}");
        }
        assert!(to_save(folder, "phase-1").is_ok());
        assert!(saved(folder, EXPECTED_COUNTS).is_ok());
        assert!(to_save(folder, EXPECTED_COUNTS).is_err());
        assert!(to_save(folder, "Counters-Small").is_err());
    }

    #[test]
    fn a_saved_result_comes_back_and_a_bad_file_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("results/a.ron");
        write(&path, &record()).unwrap();
        assert_eq!(load(&path).unwrap(), record());

        let old = Record {
            format: 0,
            ..record()
        };
        write(&path, &old).unwrap();
        let error = load(&path).unwrap_err().to_string();
        assert!(error.contains("format 0"), "{error}");

        for damaged in ["", "(format: 1, bench: \"tick\"", "(speed: 3)", "\u{0}"] {
            std::fs::write(&path, damaged).unwrap();
            let error = load(&path).unwrap_err().to_string();
            assert!(error.contains("damaged"), "{damaged:?}: {error}");
        }
        std::fs::write(&path, vec![b' '; LARGEST as usize + 1]).unwrap();
        assert!(load(&path).unwrap_err().to_string().contains("too large"));
        assert!(load(&folder.path().join("none.ron")).is_err());
    }

    #[test]
    fn comparing_names_what_changed() {
        let mut new = record();
        new.values.insert("a".into(), 3.0);
        let same = compare(&record(), &new).unwrap();
        assert!(
            same.contains("+50.0 %") && same.contains("all 1 counters"),
            "{same}"
        );
        new.counters.insert("c".into(), 8);
        new.counters.insert("d".into(), 1);
        let text = compare(&record(), &new).unwrap();
        assert!(text.contains("c: 7 before, 8 now"), "{text}");
        assert!(text.contains("d: - before, 1 now"), "{text}");
        new.values.clear();
        let text = compare(&record(), &new).unwrap();
        assert!(text.contains("gone"), "{text}");
        new.bench = "flythrough".into();
        assert!(compare(&record(), &new).is_err());
    }
}
