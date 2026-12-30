use crate::{
    desk::{self, Work},
    events::{self, Time},
};
use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};

const FORMAT: &str = "rusty.sleep/1";
const FILTER: &str = "/q:*[System[(Provider[@Name='Microsoft-Windows-Kernel-Power'] and (EventID=41 or EventID=42 or EventID=107 or EventID=109 or EventID=506 or EventID=507)) or (Provider[@Name='Microsoft-Windows-Power-Troubleshooter'] and EventID=1) or (Provider[@Name='Microsoft-Windows-Kernel-General'] and (EventID=12 or EventID=13))]]";
const FIELDS: &[&str] = &[
    "SleepTime",
    "WakeTime",
    "WakeSourceText",
    "WakeSourceType",
    "WakeTimerOwner",
    "TargetState",
    "EffectiveState",
    "Reason",
    "ScenarioInstanceId",
    "ScenarioInstanceID",
];

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Query {
    Requests,
    LastWake,
    Timers,
    Armed,
    States,
}

pub const CHECKS: [Query; 5] = [
    Query::Requests,
    Query::LastWake,
    Query::Timers,
    Query::Armed,
    Query::States,
];

impl Query {
    pub fn label(self) -> &'static str {
        match self {
            Self::Requests => "Requests",
            Self::LastWake => "Last wake",
            Self::Timers => "Wake timers",
            Self::Armed => "Armed devices",
            Self::States => "Sleep states",
        }
    }
    pub fn args(self) -> &'static [&'static str] {
        match self {
            Self::Requests => &["/requests"],
            Self::LastWake => &["/lastwake"],
            Self::Timers => &["/waketimers"],
            Self::Armed => &["/devicequery", "wake_armed"],
            Self::States => &["/a"],
        }
    }
    pub fn help(self) -> &'static str {
        match self {
            Self::Requests => {
                "Active requests can delay idle sleep or screen-off. They are a point-in-time reading, not proof of a past blocker."
            }
            Self::LastWake => {
                "Windows’ last-wake query has no event timestamp. Compare with the nearest recent completed transition; never substitute it for a missing historical source."
            }
            Self::Timers => {
                "Scheduled wake timers at query time. They may change or expire and do not establish why a previous wake happened."
            }
            Self::Armed => {
                "These devices currently have permission to wake this PC. Permission does not prove a device actually woke it."
            }
            Self::States => {
                "Sleep and hibernation states supported or unavailable according to this installation of Windows."
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub query: Query,
    pub at: Time,
    pub output: Result<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub event: u16,
    pub logged: Time,
    pub number: Option<u64>,
    pub activity: Option<String>,
    pub slept: Option<Time>,
    pub woke: Option<Time>,
    pub source: Option<String>,
    pub wake_type: Option<u32>,
    pub timer: Option<String>,
    pub state: Option<u32>,
    pub reason: Option<u32>,
    pub scenario: Option<u32>,
}

impl Record {
    pub fn boundary(&self) -> bool {
        matches!(self.event, 12 | 13 | 41 | 109)
    }
    pub fn provider(&self) -> &'static str {
        match self.event {
            1 => "Power-Troubleshooter",
            12 | 13 => "Kernel-General",
            _ => "Kernel-Power",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    format: String,
    pub captured: Option<Time>,
    pub checks: Vec<Check>,
    pub records: Vec<Record>,
    pub event_error: Option<String>,
    pub at_limit: bool,
    pub skipped: u32,
}

fn xml(input: &str) -> Result<(Vec<Record>, u32)> {
    let data = events::parse(
        input,
        |provider, id| match provider {
            "Microsoft-Windows-Power-Troubleshooter" => id == 1,
            "Microsoft-Windows-Kernel-Power" => matches!(id, 41 | 42 | 107 | 109 | 506 | 507),
            "Microsoft-Windows-Kernel-General" => matches!(id, 12 | 13),
            _ => false,
        },
        FIELDS,
    )?;
    let mut skipped = data.skipped;
    let mut records = vec![];
    let mut seen = HashSet::new();
    for e in data.items {
        let slept = e.time("SleepTime");
        let woke = e.time("WakeTime");
        let Some(logged) = e.created else {
            skipped += 1;
            continue;
        };
        if e.id == 1 && slept.is_some() && woke.is_some() && !seen.insert((slept, woke)) {
            skipped += 1;
            continue;
        }
        records.push(Record {
            event: e.id,
            logged,
            number: e.record,
            slept,
            woke,
            source: e.field("WakeSourceText").map(str::to_owned),
            wake_type: e.number("WakeSourceType"),
            timer: e.field("WakeTimerOwner").map(str::to_owned),
            state: e
                .number("EffectiveState")
                .or_else(|| e.number("TargetState")),
            reason: e.number("Reason"),
            scenario: e
                .number("ScenarioInstanceId")
                .or_else(|| e.number("ScenarioInstanceID")),
            activity: e.activity,
        });
    }
    records.sort_by_key(|r| (r.logged, r.number));
    Ok((records, skipped))
}

pub fn parse(text: &str) -> Result<Report> {
    let mut r: Report = if text.trim_start().starts_with('{') {
        serde_json::from_str(text).context("Invalid Sleep JSON report")?
    } else {
        let (records, skipped) = xml(text)?;
        ensure!(
            records.iter().any(|r| !r.boundary()),
            "No usable sleep or wake events in this XML. Use System log XML with event times."
        );
        Report {
            format: FORMAT.to_owned(),
            captured: None,
            checks: vec![],
            records,
            event_error: None,
            at_limit: false,
            skipped,
        }
    };
    ensure!(r.format == FORMAT, "Unsupported Sleep file version");
    ensure!(
        r.records.len() <= 5000 && r.checks.len() <= CHECKS.len(),
        "Too many events or power queries."
    );
    ensure!(
        !r.records.is_empty() || !r.checks.is_empty(),
        "Empty Sleep report"
    );
    let mut seen = HashSet::new();
    for c in &r.checks {
        ensure!(seen.insert(c.query), "Duplicate query");
        ensure!(
            match &c.output {
                Ok(s) => s.len() <= 131072,
                Err(e) => e.len() <= 2048,
            },
            "Oversized power query"
        );
    }
    ensure!(
        r.event_error.as_ref().is_none_or(|e| e.len() <= 2048),
        "Unexpected event error size"
    );
    for v in &r.records {
        ensure!(
            matches!(v.event, 1 | 12 | 13 | 41 | 42 | 107 | 109 | 506 | 507),
            "Unexpected event ID"
        );
        ensure!(
            [&v.source, &v.timer, &v.activity]
                .into_iter()
                .flatten()
                .all(|s| s.len() <= 2048),
            "Oversized event field"
        );
    }
    r.records.sort_by_key(|r| (r.logged, r.number));
    Ok(r)
}

fn power_text(bytes: &[u8]) -> Result<String> {
    ensure!(
        bytes.len() <= 131072,
        "Query output is larger than 128 KiB."
    );
    if let Ok(text) = desk::decode(bytes) {
        return Ok(text.trim().to_owned());
    }
    // Legacy powercfg output can use the Windows OEM code page, even with redirected pipes.
    let mut out = vec![0u16; bytes.len()];
    let count = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            bytes.as_ptr(),
            bytes.len() as i32,
            out.as_mut_ptr(),
            out.len() as i32,
        )
    };
    ensure!(count > 0, "Windows returned unreadable text.");
    Ok(String::from_utf16(&out[..count as usize])?
        .trim()
        .to_owned())
}

pub fn collect(work: &Work) -> Result<Report> {
    let mut checks = vec![];
    for (i, query) in CHECKS.into_iter().enumerate() {
        work.step(&format!(
            "{} of 6  ·  Checking {}…",
            i + 1,
            query.label().to_lowercase()
        ))?;
        let at = Utc::now();
        let output = work
            .command("powercfg.exe", query.args(), None, 15)
            .and_then(|v| power_text(&v))
            .and_then(|text| {
                ensure!(!text.is_empty(), "Windows returned no text.");
                Ok(text)
            })
            .map_err(|e| format!("{e:#}"));
        checks.push(Check { query, at, output });
    }
    work.step("6 of 6  ·  Reading sleep and wake events…")?;
    let events = work
        .command(
            "wevtutil.exe",
            &[
                "qe",
                "System",
                FILTER,
                "/rd:true",
                "/c:3000",
                "/f:xml",
                "/e:Events",
                "/uni:true",
            ],
            None,
            40,
        )
        .and_then(|bytes| xml(&desk::decode(&bytes)?));
    work.step("Correlating transitions and checks…")?;
    let (records, skipped, event_error) = match events {
        Ok((records, skipped)) => (records, skipped, None),
        Err(e) => (vec![], 0, Some(format!("{e:#}"))),
    };
    if records.is_empty() && checks.iter().all(|c| c.output.is_err()) {
        bail!(
            "No usable power checks or System events. Check Windows policy or open an earlier report. {}",
            event_error.as_deref().unwrap_or_default()
        );
    }
    Ok(Report {
        format: FORMAT.to_owned(),
        captured: Some(Utc::now()),
        checks,
        event_error,
        at_limit: records.len() + skipped as usize >= 3000,
        records,
        skipped,
    })
}

impl Report {
    pub fn check(&self, query: Query) -> Option<&Check> {
        self.checks.iter().find(|c| c.query == query)
    }

    pub fn text(&self, query: Query) -> Option<&str> {
        self.check(query)?.output.as_ref().ok().map(String::as_str)
    }

    pub fn exported(&self, with_power: bool) -> Result<Vec<u8>> {
        if with_power {
            return Ok(serde_json::to_vec_pretty(self)?);
        }
        ensure!(
            !self.records.is_empty(),
            "No event history to export. Use the full report to include power checks."
        );
        let mut history = self.clone();
        history.checks.clear();
        Ok(serde_json::to_vec_pretty(&history)?)
    }
}
