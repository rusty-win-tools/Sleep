use crate::{
    capture::{Query, Record, Report},
    events::Time,
};
use std::{cmp::Reverse, collections::BTreeMap};

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Mode {
    Standby,
    Hibernate,
    Modern,
    Unspecified,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standby => "Sleep",
            Self::Hibernate => "Hibernate",
            Self::Modern => "Modern Standby",
            Self::Unspecified => "Unspecified",
        }
    }
}

#[derive(Debug)]
pub struct Session {
    pub start: Option<Time>,
    pub end: Option<Time>,
    pub mode: Mode,
    pub enter: Option<usize>,
    pub resume: Option<usize>,
    pub trouble: Option<usize>,
    pub at: Time,
    pub wake: Option<String>,
    pub reason: String,
}

impl Session {
    fn new(
        records: &[Record],
        enter: Option<usize>,
        resume: Option<usize>,
        trouble: Option<usize>,
    ) -> Self {
        let a = enter.map(|i| &records[i]);
        let b = resume.map(|i| &records[i]);
        let t = trouble.map(|i| &records[i]);
        let start = t.and_then(|r| r.slept).or_else(|| a.map(|r| r.logged));
        let end = t.and_then(|r| r.woke).or_else(|| b.map(|r| r.logged));
        let modern = a.is_some_and(|r| r.event == 506) || b.is_some_and(|r| r.event == 507);
        let mode = if modern {
            Mode::Modern
        } else {
            match t.and_then(|r| r.state).or_else(|| a.and_then(|r| r.state)) {
                Some(5) => Mode::Hibernate,
                Some(2..=4) => Mode::Standby,
                _ => Mode::Unspecified,
            }
        };
        let reason = match a.and_then(|r| r.reason) {
            None => "Unknown".to_owned(),
            Some(n) if modern => format!("Standby entry code {n}"),
            Some(0) => "Button or lid".to_owned(),
            Some(2) => "Battery".to_owned(),
            Some(4) => "Application request".to_owned(),
            Some(6) => "Hibernate after timeout".to_owned(),
            Some(7) => "System idle".to_owned(),
            Some(13) => "Standby battery budget".to_owned(),
            Some(n) => format!("Entry code {n}"),
        };
        let wake = t
            .and_then(|r| r.source.as_ref())
            .filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case("unknown"))
            .cloned();
        let at = end
            .or(start)
            .or_else(|| t.map(|r| r.logged))
            .expect("session has evidence");
        Self {
            start,
            end,
            mode,
            enter,
            resume,
            trouble,
            at,
            wake,
            reason,
        }
    }
    pub fn seconds(&self) -> Option<i64> {
        let seconds = (self.end? - self.start?).num_seconds();
        if seconds <= 0 || (self.trouble.is_none() && seconds > 30 * 86400) {
            None
        } else {
            Some(seconds)
        }
    }
    pub fn source(&self) -> &str {
        self.wake.as_deref().unwrap_or("Unknown")
    }
    pub fn evidence(&self) -> &'static str {
        if self.start.is_none() || self.end.is_none() {
            "Missing endpoint"
        } else if self.seconds().is_none() {
            "Inconsistent or excessive interval"
        } else if self.trouble.is_some() {
            "Explicit sleep and wake times"
        } else {
            "Estimated from kernel timestamps"
        }
    }
}

fn closest(records: &[Record], used: &[bool], event: u16, at: Time) -> Option<usize> {
    let mut best = None;
    let mut distance = 120_001;
    let first = records.partition_point(|r| (at - r.logged).num_milliseconds() > 120_000);
    for (i, r) in records.iter().enumerate().skip(first) {
        let diff = (r.logged - at).num_milliseconds().abs();
        if diff > 120_000 {
            break;
        }
        if r.event != event || used[i] {
            continue;
        }
        if diff == distance {
            best = None;
        }
        if diff < distance {
            best = Some(i);
            distance = diff;
        }
    }
    best
}

fn sessions(records: &[Record]) -> Vec<Session> {
    let mut result = vec![];
    let mut used = vec![false; records.len()];
    // The explicit interval in event 1 is authoritative. Consume nearby kernel evidence once.
    for (i, r) in records.iter().enumerate().filter(|(_, r)| r.event == 1) {
        let enter = r.slept.and_then(|at| closest(records, &used, 42, at));
        let resume = r.woke.and_then(|at| closest(records, &used, 107, at));
        if let Some(j) = enter {
            used[j] = true;
        }
        if let Some(j) = resume {
            used[j] = true;
        }
        result.push(Session::new(records, enter, resume, Some(i)));
    }
    let mut pending = [None, None];
    for (i, r) in records.iter().enumerate() {
        if r.boundary() {
            for slot in &mut pending {
                if let Some(j) = slot.take() {
                    result.push(Session::new(records, Some(j), None, None));
                }
            }
            continue;
        }
        if r.event == 1 {
            continue;
        }
        let slot = &mut pending[usize::from(matches!(r.event, 506 | 507))];
        if used[i] || matches!(r.event, 42 | 506) {
            if let Some(j) = slot.take() {
                result.push(Session::new(records, Some(j), None, None));
            }
            if !used[i] {
                *slot = Some(i);
            }
        } else if matches!(r.event, 107 | 507) {
            let mut enter = slot.take();
            if let Some(j) = enter
                && r.event == 507
                && r.scenario
                    .zip(records[j].scenario)
                    .is_some_and(|(a, b)| a != b)
            {
                result.push(Session::new(records, enter.take(), None, None));
            }
            result.push(Session::new(records, enter, Some(i), None));
        }
    }
    for enter in pending.into_iter().flatten() {
        result.push(Session::new(records, Some(enter), None, None));
    }
    result.sort_by_key(|s| s.at);
    result
}

pub struct Request {
    pub category: String,
    pub owner: String,
    pub explanation: String,
}

impl Request {
    pub fn effect(&self) -> &'static str {
        match self.category.as_str() {
            "SYSTEM" => "Can prevent idle sleep",
            "DISPLAY" => "Can keep the display on",
            "AWAYMODE" => "Can request background operation",
            "EXECUTION" => "Can extend task execution",
            "PERFBOOST" => "Performance request",
            "ACTIVELOCKSCREEN" => "Lock-screen activity",
            _ => "Review the original category",
        }
    }
}

pub struct Requests {
    pub entries: Vec<Request>,
    pub confirmed_empty: bool,
}

fn parse_requests(text: &str) -> Requests {
    let mut category = String::new();
    let mut entries: Vec<Request> = vec![];
    let mut sections = 0;
    let mut none = 0;
    let mut extra = false;
    for line in text.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(title) = line.strip_suffix(':')
            && !title.contains(['[', '\\'])
            && title.len() < 80
        {
            category = title.trim().to_ascii_uppercase();
            sections += 1;
        } else if line.starts_with('[') && line.contains(']') && !category.is_empty() {
            entries.push(Request {
                category: category.clone(),
                owner: line.to_owned(),
                explanation: String::new(),
            });
        } else if line.trim_end_matches('.').eq_ignore_ascii_case("none") {
            none += 1;
        } else if let Some(r) = entries.last_mut().filter(|r| r.category == category) {
            if !r.explanation.is_empty() {
                r.explanation.push(' ');
            }
            r.explanation.push_str(line);
        } else {
            extra = true;
        }
    }
    let confirmed_empty = entries.is_empty() && sections >= 2 && sections == none && !extra;
    Requests {
        entries,
        confirmed_empty,
    }
}

fn last_source(text: &str) -> Option<String> {
    for key in ["Friendly Name", "Description", "Wake Source", "Type"] {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case(key)
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_owned());
            }
        }
    }
    None
}

fn canonical(text: &str) -> String {
    let lower = text.trim().to_lowercase();
    lower.strip_prefix("device - ").unwrap_or(&lower).to_owned()
}

pub struct SourceGroup {
    pub name: String,
    pub ids: Vec<usize>,
    pub armed: bool,
}

pub struct CrossCheck {
    pub label: String,
    pub latest: Option<usize>,
    pub query_source: Option<String>,
}

pub struct Timer {
    pub setter: String,
    pub expires: String,
    pub matching: Option<usize>,
}

fn timers(report: &Report, sessions: &[Session]) -> Vec<Timer> {
    let Some(check) = report.check(Query::Timers) else {
        return vec![];
    };
    let Ok(text) = &check.output else {
        return vec![];
    };
    let mut owners = BTreeMap::new();
    for (i, session) in sessions.iter().enumerate() {
        if let Some(event) = session.trouble
            && session.end.is_some_and(|at| at <= check.at)
            && let Some(owner) = &report.records[event].timer
        {
            owners.insert(owner.trim().to_lowercase(), i);
        }
    }
    text.lines()
        .filter_map(|line| {
            let (owner, expires) = line
                .trim()
                .strip_prefix("Timer set by ")?
                .split_once(" expires at ")?;
            let key = owner
                .strip_prefix("[PROCESS] ")
                .unwrap_or(owner)
                .trim()
                .to_lowercase();
            if key.is_empty() || expires.is_empty() {
                return None;
            }
            Some(Timer {
                setter: owner.to_owned(),
                expires: expires.to_owned(),
                matching: owners.get(&key).copied(),
            })
        })
        .collect()
}

fn available_states(text: &str) -> Vec<String> {
    let mut lines = text.lines().map(str::trim);
    if !lines.any(|line| {
        line.eq_ignore_ascii_case("The following sleep states are available on this system:")
    }) {
        return vec![];
    }
    lines
        .take_while(|line| !line.ends_with(':'))
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .take(12)
        .map(str::to_owned)
        .collect()
}

fn correlate(report: &Report, sessions: &[Session]) -> Option<CrossCheck> {
    let last = report.check(Query::LastWake)?;
    let text = last.output.as_ref().ok()?;
    let query_source = last_source(text);
    let nearest = sessions
        .iter()
        .enumerate()
        .rev()
        .find(|(_, s)| s.end.is_some_and(|end| end <= last.at));
    let mut latest = None;
    let mut label = "No wake in the preceding 24 hours without a restart boundary. Cannot align the last-wake query.".to_owned();
    if let Some((i, session)) = nearest
        && let Some(end) = session.end
    {
        let age = (last.at - end).num_seconds();
        if age <= 86400
            && !report
                .records
                .iter()
                .any(|r| r.boundary() && r.logged > end && r.logged <= last.at)
        {
            latest = Some(i);
            let check = match (&session.wake, &query_source) {
                (Some(source), Some(query)) if canonical(source) == canonical(query) => {
                    "Source labels agree."
                }
                (Some(_), Some(_)) => "Source labels differ; check both records.",
                _ => "Insufficient source text to compare.",
            };
            label = format!(
                "Latest logged wake was {} min {} s before the query. {check} Timing alone is not confirmation.",
                age / 60,
                age % 60
            );
        }
    }
    Some(CrossCheck {
        label,
        latest,
        query_source,
    })
}

pub struct Analysis {
    pub report: Report,
    pub sessions: Vec<Session>,
    pub requests: Option<Requests>,
    pub groups: Vec<SourceGroup>,
    pub cross: Option<CrossCheck>,
    pub timers: Vec<Timer>,
    pub states: Vec<String>,
}

impl Analysis {
    pub fn new(report: Report) -> Self {
        let sessions = sessions(&report.records);
        let requests = report.text(Query::Requests).map(parse_requests);
        let cross = correlate(&report, &sessions);
        let timers = timers(&report, &sessions);
        let states = available_states(report.text(Query::States).unwrap_or_default());
        let armed: std::collections::HashSet<_> = report
            .text(Query::Armed)
            .unwrap_or_default()
            .lines()
            .map(canonical)
            .collect();
        let mut groups = BTreeMap::new();
        for (i, s) in sessions
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, s)| s.end.is_some() || s.trouble.is_some())
        {
            let key = canonical(s.source());
            let permitted = s.wake.is_some() && armed.contains(&key);
            groups
                .entry(key)
                .or_insert_with(|| SourceGroup {
                    name: s.source().to_owned(),
                    ids: vec![],
                    armed: permitted,
                })
                .ids
                .push(i);
        }
        let mut groups = groups.into_values().collect::<Vec<_>>();
        groups.sort_by_key(|g| Reverse(g.ids.len()));
        Self {
            report,
            sessions,
            requests,
            groups,
            cross,
            timers,
            states,
        }
    }
}

pub fn median(values: impl Iterator<Item = i64>) -> Option<i64> {
    let mut v = values.collect::<Vec<_>>();
    if v.is_empty() {
        return None;
    }
    v.sort_unstable();
    Some((v[v.len() / 2] + v[(v.len() - 1) / 2]) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::{Check, parse},
        events::timestamp,
    };

    fn event(id: u16, clock: &str, data: &str) -> String {
        let provider = match id {
            1 => "Power-Troubleshooter",
            12 => "Kernel-General",
            _ => "Kernel-Power",
        };
        format!(
            r#"<Event xmlns="http://schemas.microsoft.com/win/2004/08/events/event"><System><Provider Name="Microsoft-Windows-{provider}"/><EventID>{id}</EventID>
          <TimeCreated SystemTime="2026-01-02T{clock}Z"/></System><EventData>{data}</EventData></Event>"#
        )
    }

    fn fixture() -> Report {
        let enter = event(
            42,
            "00:00:06",
            "<Data Name='Reason'>7</Data><Data Name='TargetState'>4</Data>",
        );
        let wake = event(107, "06:00:11", "");
        let trouble = event(
            1,
            "06:00:40",
            r#"<Data Name="SleepTime">2026-01-02T00:00:00.000000000Z</Data>
          <Data Name="WakeTime">2026-01-02T06:00:00Z</Data><Data Name="SleepDuration">630</Data>
          <Data Name="WakeSourceText">Device - USB Pad</Data>"#,
        );
        let mut report = parse(&format!("<Events>{trouble}{wake}{enter}</Events>")).unwrap();
        let at = timestamp("2026-01-02T06:02:00Z").unwrap();
        report.checks.push(Check {
            query: Query::LastWake,
            at,
            output: Ok("Wake History Count - 1\nType: Device\nFriendly Name: USB Pad".into()),
        });
        report.checks.push(Check {
            query: Query::Armed,
            at,
            output: Ok("USB PAD\nSample adapter".into()),
        });
        report
    }

    #[test]
    fn authoritative_times_match_one_kernel_pair_and_only_compare_current_evidence() {
        let a = Analysis::new(fixture());
        assert_eq!(a.sessions.len(), 1);
        let s = &a.sessions[0];
        assert_eq!(
            (s.mode, s.seconds(), s.reason.as_str()),
            (Mode::Standby, Some(21600), "System idle")
        );
        assert_eq!((s.enter, s.resume, s.trouble), (Some(0), Some(1), Some(2)));
        assert!(a.groups[0].armed);
        assert!(a.cross.unwrap().label.contains("labels agree"));
    }

    #[test]
    fn stale_last_wake_never_fills_missing_event_source() {
        let mut r = fixture();
        r.records[2].source = None;
        r.checks[0].at = timestamp("2026-01-04T06:02:00Z").unwrap();
        let a = Analysis::new(r);
        assert_eq!(a.sessions[0].source(), "Unknown");
        assert!(a.cross.unwrap().latest.is_none());
    }

    #[test]
    fn only_exact_earlier_timer_owner_matches_and_unavailable_states_stay_out() {
        let mut r = fixture();
        r.records[2].timer = Some(r"\Device\sample.exe".into());
        r.checks.push(Check {
            query: Query::Timers,
            at: r.checks[0].at,
            output: Ok("Timer set by [PROCESS] \\Device\\sample.exe expires at 8:00 AM\nTimer set by [PROCESS] \\Device\\other.exe expires at 7:00 PM".into()),
        });
        r.checks.push(Check {
            query: Query::States,
            at: r.checks[0].at,
            output: Ok("The following sleep states are available on this system:\n  Standby (S3)\n  Hibernate\n\nThe following sleep states are not available on this system:\n  Standby (S1)".into()),
        });
        let a = Analysis::new(r);
        assert_eq!(a.timers[0].matching, Some(0));
        assert!(a.timers[1].matching.is_none());
        assert_eq!(a.states, ["Standby (S3)", "Hibernate"]);
    }

    #[test]
    fn standby_separate_from_sleep_with_unmatched_and_reboot_boundaries() {
        let events = [
            event(42, "00:01:05", ""),
            event(12, "03:00:00", ""),
            event(107, "03:05:14", ""),
            event(506, "03:07:14", ""),
            event(507, "03:08:14", "<Data Name='Reason'>20</Data>"),
            event(506, "05:00:00", "<Data Name='ScenarioInstanceId'>19</Data>"),
            event(507, "05:30:00", "<Data Name='ScenarioInstanceId'>20</Data>"),
        ];
        let report = parse(&events.join("\n")).unwrap();
        let a = Analysis::new(report);
        assert_eq!(a.sessions.len(), 5);
        assert_eq!(
            a.sessions
                .iter()
                .filter_map(Session::seconds)
                .collect::<Vec<_>>(),
            [60]
        );
        assert_eq!(a.sessions[2].mode, Mode::Modern);
        assert!(a.sessions[2].wake.is_none());
    }

    #[test]
    fn requests_preserve_reasons_and_unknown_localized_output_is_not_zero() {
        let parsed = parse_requests(
            "DISPLAY:\r\nNone.\r\nSYSTEM:\r\n[DRIVER] Example Audio\nAn audio stream is in use.\n[PROCESS] sample.exe\r\nAWAYMODE:\nNone.",
        );
        assert_eq!(parsed.entries.len(), 2);
        assert!(parsed.entries[0].explanation.contains("audio stream"));
        assert!(parse_requests("DISPLAY:\nNone.\nSYSTEM:\nNone.").confirmed_empty);
        assert!(!parse_requests("SYSTÈME:\nAucune.\nAFFICHAGE:\nAucune.").confirmed_empty);
        assert!(!parse_requests("Access denied").confirmed_empty);
    }

    #[test]
    fn exported_history_excludes_power_output_and_full_reports_round_trip() {
        let mut report = fixture();
        report.checks.push(Check {
            query: Query::Requests,
            at: report.checks[0].at,
            output: Err("Restricted".into()),
        });
        let history = String::from_utf8(report.exported(false).unwrap()).unwrap();
        assert!(!history.contains("Sample adapter"));
        assert_eq!(parse(&history).unwrap().checks.len(), 0);
        let full = String::from_utf8(report.exported(true).unwrap()).unwrap();
        assert!(
            parse(&full)
                .unwrap()
                .check(Query::Requests)
                .unwrap()
                .output
                .is_err()
        );
        assert!(parse("<Events/>").is_err());
    }
}
