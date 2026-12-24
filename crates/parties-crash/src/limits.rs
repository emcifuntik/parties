//! How often a problem is reported: a crash that comes back with every start
//! says nothing new the tenth time.

use serde_json::{Value, json};

/// Reports made in one run of the program.
pub(crate) const MAX_PER_START: usize = 5;
/// Reports made in one day, over all starts.
pub(crate) const MAX_PER_DAY: usize = 10;
/// Of these, reports of the same problem.
pub(crate) const MAX_OF_ONE_PER_DAY: usize = 3;

const SECONDS_OF_A_DAY: u64 = 24 * 60 * 60;

/// What was reported in this run and today.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    this_start: Vec<u64>,
    day: u64,
    today: Vec<u64>,
}

impl Limits {
    /// Reads what an earlier run counted. What is not readable counts as
    /// nothing.
    pub(crate) fn of_text(text: &str) -> Self {
        let read: Value = serde_json::from_str(text).unwrap_or_default();
        let problems = read["today"].as_array().into_iter().flatten();
        Self {
            this_start: Vec::new(),
            day: read["day"].as_u64().unwrap_or_default(),
            today: problems
                .filter_map(Value::as_u64)
                .take(MAX_PER_DAY)
                .collect(),
        }
    }

    /// What the next run has to know.
    pub(crate) fn to_text(&self) -> String {
        json!({ "day": self.day, "today": self.today }).to_string()
    }

    /// Counts a report of `problem` in this run, or says that there were
    /// enough: a problem is reported once in a run.
    pub(crate) fn take_now(&mut self, problem: u64, seconds: u64) -> bool {
        if self.this_start.contains(&problem)
            || self.this_start.len() >= MAX_PER_START
            || !self.take_of_earlier(problem, seconds)
        {
            return false;
        }
        self.this_start.push(problem);
        true
    }

    /// The same for the crash an earlier run ended with.
    pub(crate) fn take_of_earlier(&mut self, problem: u64, seconds: u64) -> bool {
        let day = seconds / SECONDS_OF_A_DAY;
        if day != self.day {
            self.day = day;
            self.today.clear();
        }
        let of_this = self.today.iter().filter(|known| **known == problem).count();
        if self.today.len() >= MAX_PER_DAY || of_this >= MAX_OF_ONE_PER_DAY {
            return false;
        }
        self.today.push(problem);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = SECONDS_OF_A_DAY;

    #[test]
    fn a_run_reports_a_problem_once_and_five_problems_at_most() {
        let mut limits = Limits::default();
        assert!(limits.take_now(1, DAY));
        assert!(!limits.take_now(1, DAY));
        let taken = (2..100).filter(|problem| limits.take_now(*problem, DAY));
        assert_eq!(taken.count(), MAX_PER_START - 1);
    }

    #[test]
    fn a_day_has_ten_reports_over_all_starts() {
        let mut text = String::new();
        let mut taken = 0;
        for start in 0..100 {
            let mut limits = Limits::of_text(&text);
            taken += usize::from(limits.take_of_earlier(start, DAY));
            taken += usize::from(limits.take_now(1000 + start, DAY + 5));
            text = limits.to_text();
        }
        assert_eq!(taken, MAX_PER_DAY);
        assert!(Limits::of_text(&text).take_now(1, 2 * DAY), "another day");
    }

    #[test]
    fn a_crash_that_comes_with_every_start_is_sent_three_times_a_day() {
        let mut text = String::new();
        let mut taken = 0;
        for _ in 0..100 {
            let mut limits = Limits::of_text(&text);
            taken += usize::from(limits.take_of_earlier(7, DAY));
            text = limits.to_text();
        }
        assert_eq!(taken, MAX_OF_ONE_PER_DAY);
    }

    #[test]
    fn what_cannot_be_read_counts_as_nothing() {
        for text in ["", "[]", "{\"day\":\"x\",\"today\":[\"a\",-1]}", "\u{0}"] {
            assert_eq!(Limits::of_text(text), Limits::default(), "{text}");
        }
        let many = format!("{{\"day\":1,\"today\":{:?}}}", vec![1; 5000]);
        assert_eq!(Limits::of_text(&many).today.len(), MAX_PER_DAY);
    }
}
