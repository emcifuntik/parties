//! What a run found: one line per step, and the files that show it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// How a step went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
    /// Not run, and why is in the detail: a precondition the machine does
    /// not meet (no second monitor), or an earlier step that failed.
    Skip,
}

/// One step of a scenario.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub scenario: String,
    pub step: String,
    pub outcome: Outcome,
    pub detail: String,
    /// Whose work this failure is already, when it is somebody's
    /// ([`crate::known`]).
    pub known: Option<&'static str>,
    /// Screenshots and contact sheets, relative to the report directory.
    pub artifacts: Vec<PathBuf>,
}

/// The report of a run. Scenarios add to it from wherever they are.
#[derive(Debug)]
pub struct Report {
    dir: PathBuf,
    scenario: Mutex<String>,
    entries: Mutex<Vec<Entry>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Report {
    #[must_use]
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            scenario: Mutex::new(String::new()),
            entries: Mutex::new(Vec::new()),
        }
    }

    /// The directory of the report.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The steps that follow belong to `scenario`.
    pub fn begin(&self, scenario: &str) {
        scenario.clone_into(&mut lock(&self.scenario));
    }

    /// A path inside the report directory as the report names it.
    fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.dir).unwrap_or(path).to_path_buf()
    }

    pub fn add(
        &self,
        step: &str,
        outcome: Outcome,
        detail: impl Into<String>,
        known: Option<&'static str>,
        artifacts: &[PathBuf],
    ) {
        let entry = Entry {
            scenario: lock(&self.scenario).clone(),
            step: step.to_owned(),
            outcome,
            detail: detail.into(),
            known: if outcome == Outcome::Fail {
                known.or_else(|| crate::known::step(step))
            } else {
                None
            },
            artifacts: artifacts.iter().map(|path| self.relative(path)).collect(),
        };
        let mark = match outcome {
            Outcome::Pass => "ok  ",
            Outcome::Fail => "FAIL",
            Outcome::Skip => "skip",
        };
        let mut line = format!("  {mark} {}", entry.step);
        if outcome != Outcome::Pass && !entry.detail.is_empty() {
            let _ = write!(line, ": {}", entry.detail);
        }
        println!("{line}");
        lock(&self.entries).push(entry);
    }

    pub fn pass(&self, step: &str, detail: impl Into<String>) {
        self.add(step, Outcome::Pass, detail, None, &[]);
    }

    pub fn fail(&self, step: &str, detail: impl Into<String>) {
        self.add(step, Outcome::Fail, detail, None, &[]);
    }

    pub fn skip(&self, step: &str, detail: impl Into<String>) {
        self.add(step, Outcome::Skip, detail, None, &[]);
    }

    /// A step that passes when `ok`; `detail` says what was seen.
    pub fn check(&self, step: &str, ok: bool, detail: impl Into<String>) -> bool {
        self.add(
            step,
            if ok { Outcome::Pass } else { Outcome::Fail },
            detail,
            None,
            &[],
        );
        ok
    }

    /// As [`Self::check`], for a failure that is a defect known before
    /// the run, with the files that show it.
    pub fn check_known(
        &self,
        step: &str,
        ok: bool,
        detail: impl Into<String>,
        known: Option<&'static str>,
        artifacts: &[PathBuf],
    ) -> bool {
        self.add(
            step,
            if ok { Outcome::Pass } else { Outcome::Fail },
            detail,
            known,
            artifacts,
        );
        ok
    }

    #[must_use]
    pub fn entries(&self) -> Vec<Entry> {
        lock(&self.entries).clone()
    }

    #[must_use]
    pub fn failures(&self) -> usize {
        lock(&self.entries)
            .iter()
            .filter(|entry| entry.outcome == Outcome::Fail)
            .count()
    }

    /// The report as Markdown.
    #[must_use]
    pub fn markdown(&self, title: &str, facts: &[(String, String)]) -> String {
        let entries = self.entries();
        let count = |outcome| {
            entries
                .iter()
                .filter(|entry| entry.outcome == outcome)
                .count()
        };
        let mut out = format!("# {title}\n\n");
        for (name, value) in facts {
            let _ = writeln!(out, "- {name}: {value}");
        }
        let _ = writeln!(
            out,
            "- Steps: {} passed, {} failed, {} skipped\n",
            count(Outcome::Pass),
            count(Outcome::Fail),
            count(Outcome::Skip)
        );
        let failures: Vec<&Entry> = entries
            .iter()
            .filter(|entry| entry.outcome == Outcome::Fail)
            .collect();
        if !failures.is_empty() {
            out.push_str("## Failures\n\n");
            for (heading, wanted) in [
                ("Product, new", false),
                ("Product, known and assigned", true),
            ] {
                let rows: Vec<&&Entry> = failures
                    .iter()
                    .filter(|entry| entry.known.is_some() == wanted)
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                let _ = writeln!(out, "### {heading}\n");
                out.push_str("| Scenario | Step | What was seen | Assigned to | Files |\n|---|---|---|---|---|\n");
                for entry in rows {
                    out.push_str(&row(entry, true));
                }
                out.push('\n');
            }
        }
        let skipped: Vec<&Entry> = entries
            .iter()
            .filter(|entry| entry.outcome == Outcome::Skip)
            .collect();
        if !skipped.is_empty() {
            out.push_str("## Not testable here\n\n| Scenario | Step | Why |\n|---|---|---|\n");
            for entry in skipped {
                let _ = writeln!(
                    out,
                    "| {} | {} | {} |",
                    cell(&entry.scenario),
                    cell(&entry.step),
                    cell(&entry.detail)
                );
            }
            out.push('\n');
        }
        out.push_str("## Every step\n");
        let mut scenario = "";
        for entry in &entries {
            if entry.scenario != scenario {
                scenario = &entry.scenario;
                let _ = write!(
                    out,
                    "\n### {scenario}\n\n| Result | Step | What was seen | Files |\n|---|---|---|---|\n"
                );
            }
            out.push_str(&row(entry, false));
        }
        out
    }
}

/// Text as a cell of a Markdown table.
fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace(['\r', '\n'], " ")
}

fn files(entry: &Entry) -> String {
    entry
        .artifacts
        .iter()
        .map(|path| {
            let path = path.to_string_lossy().replace('\\', "/");
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            format!("[{name}]({path})")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn row(entry: &Entry, with_scenario: bool) -> String {
    if with_scenario {
        format!(
            "| {} | {} | {} | {} | {} |\n",
            cell(&entry.scenario),
            cell(&entry.step),
            cell(&entry.detail),
            entry.known.unwrap_or(""),
            files(entry)
        )
    } else {
        let mark = match entry.outcome {
            Outcome::Pass => "pass",
            Outcome::Fail => "**FAIL**",
            Outcome::Skip => "skip",
        };
        format!(
            "| {mark} | {} | {} | {} |\n",
            cell(&entry.step),
            cell(&entry.detail),
            files(entry)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_lists_failures_first_and_every_step_after() {
        let report = Report::new(PathBuf::from("out"));
        report.begin("first run");
        report.pass("the window opens", "");
        report.check_known(
            "a passkey makes an identity",
            false,
            "a dialog said | no",
            Some("#1"),
            &[PathBuf::from("out").join("shots").join("a.png")],
        );
        report.begin("home");
        report.fail("the list scrolls", "it did not");
        report.skip("maximised", "no second monitor");
        assert_eq!(report.failures(), 2);
        let text = report.markdown("Run", &[("Server".to_owned(), "127.0.0.1:1".to_owned())]);
        assert!(text.contains("- Steps: 1 passed, 2 failed, 1 skipped"));
        let unknown = text.find("### Product, new").unwrap();
        let known = text.find("### Product, known and assigned").unwrap();
        assert!(unknown < known);
        assert!(text.contains("| first run | a passkey makes an identity | a dialog said \\| no | #1 | [a.png](shots/a.png) |"));
        assert!(text.contains("| home | maximised | no second monitor |"));
        assert!(text.contains("### home\n\n| Result | Step |"));
        assert!(text.contains("| **FAIL** | the list scrolls | it did not |  |"));
    }

    #[test]
    fn a_pass_is_never_a_known_defect() {
        let report = Report::new(PathBuf::from("out"));
        report.check_known("a switch moves", true, "", Some("#11"), &[]);
        assert_eq!(report.entries()[0].known, None);
    }
}
