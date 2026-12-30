//! The budgets of the roadmap, and whether a result stays within them.

use std::fmt::Write as _;

use anyhow::{Context as _, Result};
use serde::Deserialize;

use super::format::Record;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub id: String,
    pub measure: String,
    pub says: String,
    pub limit: f64,
    pub unit: String,
    pub bench: String,
    #[serde(default)]
    pub not_yet: Option<String>,
    #[serde(default)]
    pub preliminary: Option<String>,
}

pub fn parse(text: &str) -> Result<Vec<Budget>> {
    ron::from_str(text).context("benches/budgets.ron is damaged")
}

/// What became of one budget.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Met(f64),
    Missed(f64),
    /// Nothing can measure it so far.
    NotYet(String),
    /// The result should have it and does not.
    NoValue,
}

pub fn judge(budget: &Budget, record: &Record) -> Verdict {
    let id = &budget.id;
    match record.values.get(id) {
        Some(&value) if value <= budget.limit => Verdict::Met(value),
        // Also what is not a number.
        Some(&value) => Verdict::Missed(value),
        None => match &budget.not_yet {
            Some(why) => Verdict::NotYet(why.clone()),
            None => Verdict::NoValue,
        },
    }
}

/// The budgets that belong to a result: those of its benchmark, and for the flythrough, which is
/// the report on all of them, those that nothing measures yet.
fn concern(budget: &Budget, record: &Record) -> bool {
    budget.bench == record.bench || record.bench == "flythrough" && budget.not_yet.is_some()
}

/// The table, and the names of the budgets that were not met.
pub fn table(budgets: &[Budget], record: &Record) -> (String, Vec<String>) {
    let mut table = String::new();
    let mut failed = Vec::new();
    let row = |table: &mut String, cells: [&str; 4]| {
        let [measure, budget, measured, verdict] = cells;
        // Writing to a string cannot fail.
        let _ = writeln!(
            table,
            "| {measure:<40} | {budget:<32} | {measured:>12} | {verdict} |"
        );
    };
    row(&mut table, ["Measure", "Budget", "Measured", "Verdict"]);
    row(&mut table, ["---", "---", "---", "---"]);
    for budget in budgets.iter().filter(|budget| concern(budget, record)) {
        let amount = |value: f64| format!("{value:.2} {}", budget.unit);
        let (measured, verdict) = match judge(budget, record) {
            Verdict::Met(value) => (amount(value), "ok".to_owned()),
            Verdict::Missed(value) => {
                failed.push(format!("{} ({})", budget.measure, budget.says));
                (amount(value), "MISSED".to_owned())
            }
            Verdict::NotYet(why) => ("-".to_owned(), format!("not measured yet: {why}")),
            Verdict::NoValue => {
                failed.push(format!("{} (no value)", budget.measure));
                ("-".to_owned(), "NOT MEASURED".to_owned())
            }
        };
        let verdict = match &budget.preliminary {
            Some(missing) => format!("{verdict}, preliminary: {missing}"),
            None => verdict,
        };
        row(
            &mut table,
            [&budget.measure, &budget.says, &measured, &verdict],
        );
    }
    (table, failed)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn read(path: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let text = std::fs::read_to_string(root.join(path)).unwrap();
        // Git may check out with other line ends.
        text.replace("\r\n", "\n")
    }

    /// The rows of the table after `heading`, without its head.
    fn rows(text: &str, heading: &str) -> Vec<(String, String)> {
        let (_, after) = text.split_once(heading).unwrap();
        (after.lines())
            .skip_while(|line| !line.starts_with('|'))
            .take_while(|line| line.starts_with('|'))
            .skip(2)
            .map(|line| {
                let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
                (cells[0].to_owned(), cells[1].to_owned())
            })
            .collect()
    }

    fn budgets() -> Vec<Budget> {
        parse(&read("benches/budgets.ron")).unwrap()
    }

    #[test]
    fn the_roadmap_the_document_and_the_file_say_the_same() {
        let roadmap = rows(&read("docs/plan/ROADMAP.md"), "## Performance budgets");
        assert!(roadmap.len() >= 8);
        assert_eq!(rows(&read("docs/BUDGETS.md"), "## Budgets"), roadmap);

        let budgets = budgets();
        let mut grouped: Vec<(String, String)> = Vec::new();
        for budget in &budgets {
            // The number that is judged is the one in the words.
            let number = format!("at most {} {}", budget.limit, budget.unit);
            assert!(budget.says.contains(&number), "{budget:?}");
            match grouped.last_mut() {
                Some((measure, says)) if *measure == budget.measure => {
                    *says = format!("{says}, {}", budget.says);
                }
                _ => grouped.push((budget.measure.clone(), budget.says.clone())),
            }
        }
        assert_eq!(grouped, roadmap);
    }

    fn record(bench: &str, values: &[(&str, f64)]) -> Record {
        Record {
            bench: bench.into(),
            values: values.iter().map(|&(k, v)| (k.to_owned(), v)).collect(),
            ..Record::default()
        }
    }

    /// Every value that the flythrough gives, exactly at its limit.
    fn at_the_limit() -> Record {
        let values: Vec<_> = (budgets().into_iter())
            .filter(|budget| budget.bench == "flythrough" && budget.not_yet.is_none())
            .map(|budget| (budget.id, budget.limit))
            .collect();
        let values: Vec<_> = values.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        record("flythrough", &values)
    }

    #[test]
    fn a_value_over_its_limit_or_missing_fails() {
        let mut budgets = budgets();
        // None is at present.
        budgets[0].preliminary = Some("without something".into());
        let (text, failed) = table(&budgets, &at_the_limit());
        assert_eq!(failed, Vec::<String>::new());
        assert_eq!(text.matches("not measured yet").count(), 1, "{text}");
        assert_eq!(
            text.matches("ok, preliminary: without").count(),
            1,
            "{text}"
        );
        assert!(!text.contains("NOT MEASURED"));

        for bad in [3.001, f64::NAN, f64::INFINITY] {
            let mut record = at_the_limit();
            record.values.insert("main_thread_wall_max_ms".into(), bad);
            let (text, failed) = table(&budgets, &record);
            assert_eq!(failed.len(), 1, "{text}");
            assert!(text.contains("MISSED"));
        }

        let mut record = at_the_limit();
        record.values.remove("memory_gb");
        let (text, failed) = table(&budgets, &record);
        assert_eq!(failed.len(), 1, "{text}");
        assert!(text.contains("NOT MEASURED"));
    }

    #[test]
    fn every_budget_belongs_to_a_benchmark_that_exists() {
        // A wrong name would take the budget out of every table.
        for budget in budgets() {
            assert!(
                ["flythrough", "tick"].contains(&budget.bench.as_str()),
                "{budget:?}"
            );
        }
    }

    #[test]
    fn what_is_not_measured_yet_is_judged_once_it_is() {
        let budgets = budgets();
        let (text, failed) = table(&budgets, &record("tick", &[]));
        assert!(
            failed.is_empty() && text.contains("not measured yet"),
            "{text}"
        );
        assert!(!text.contains("| ok |"), "{text}");
        let slow = record("tick", &[("tick_200_mobs_p99_ms", 11.0)]);
        assert_eq!(table(&budgets, &slow).1.len(), 1);
    }
}
