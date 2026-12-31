use anyhow::{Context, Result, bail, ensure};
use rusty_sleep_engine::{
    analysis::{Analysis, Session, median},
    capture::{self, CHECKS, Query},
    desk,
    events::Time,
};
use serde_json::{Value, json};
use std::{
    os::windows::fs::MetadataExt,
    path::{Component, Path},
    sync::Arc,
    thread::{self, JoinHandle},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
};

#[derive(Default)]
pub struct Engine {
    data: Option<Analysis>,
    scan: Option<Scan>,
}

struct Scan {
    work: Arc<desk::Work>,
    worker: JoinHandle<Result<capture::Report>>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(scan) = self.scan.take() {
            scan.work.cancel();
            let _ = scan.worker.join();
        }
    }
}

fn input(request: &Value) -> Result<&Path> {
    let path = match request.get("inputs") {
        None => &request["path"],
        Some(Value::Array(items)) if items.len() == 1 && request["path"].is_null() => &items[0],
        _ => bail!("Choose exactly one Sleep XML or JSON report."),
    };
    Ok(Path::new(
        path.as_str().context("Choose a local report file.")?,
    ))
}

fn open(file: &Path) -> Result<capture::Report> {
    let mut current = file
        .ancestors()
        .last()
        .context("Choose a local file.")?
        .to_owned();
    for part in file.components().skip(2) {
        let Component::Normal(name) = part else {
            bail!("Choose a direct path to a local file.")
        };
        current.push(name);
        let info = std::fs::symlink_metadata(&current)?;
        ensure!(
            info.file_attributes() & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT) == 0,
            "Copy this report out of links or offline folders first."
        );
    }
    let body = desk::read(file)?;
    let json = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    ensure!(
        body.trim_start().starts_with(if json { '{' } else { '<' }),
        "The report contents do not match the extension."
    );
    capture::parse(&body)
}

fn stamp(at: Time) -> String {
    at.format("%Y-%m-%d %H:%M:%S").to_string()
}

fn transition(a: &Analysis, i: usize) -> Value {
    let s = &a.sessions[i];
    let events = [s.enter, s.resume, s.trouble]
        .into_iter()
        .flatten()
        .map(|id| {
            let e = &a.report.records[id];
            json!({
                "provider": e.provider(), "id": e.event, "logged": stamp(e.logged),
                "record":e.number, "timer":e.timer, "reason":e.reason, "type":e.wake_type,
                "state":e.state, "scenario":e.scenario, "activity":e.activity
            })
        })
        .collect::<Vec<_>>();
    json!({
        "id":i, "time":stamp(s.at), "start":s.start.map(stamp), "end":s.end.map(stamp),
        "mode":s.mode.label(), "seconds":s.seconds(), "source":s.source(), "reason":s.reason,
        "wake_unknown":s.end.is_some() && s.wake.is_none(), "evidence":s.evidence(),
        "explicit":s.trouble.is_some(), "events":events
    })
}

fn overview(a: &Analysis) -> Value {
    let sessions = (0..a.sessions.len())
        .map(|i| transition(a, i))
        .collect::<Vec<_>>();
    let sources = a
        .groups
        .iter()
        .map(|g| {
            json!({
                "name":g.name, "ids":g.ids, "armed":g.armed,"latest":stamp(a.sessions[g.ids[0]].at),
                "median":median(g.ids.iter().filter_map(|&i| a.sessions[i].seconds()))
            })
        })
        .collect::<Vec<_>>();
    let cross = a
        .cross
        .as_ref()
        .map(|x| json!({"label":x.label, "source":x.query_source, "session":x.latest}));
    let requests = a
        .requests
        .as_ref()
        .and_then(|r| (!r.entries.is_empty() || r.confirmed_empty).then_some(r.entries.len()));
    let checks = CHECKS
        .iter()
        .map(|q| {
            let reading = a.report.check(*q);
            json!({
                "name":q.label(), "command":q.args().join(" "), "help":q.help(),
                "at":reading.map(|c| stamp(c.at)), "success":reading.map(|c| c.output.is_ok())
            })
        })
        .collect::<Vec<_>>();
    json!({
        "sessions":sessions, "sources":sources, "cross":cross, "requests":requests,
        "checks":checks, "records":a.report.records.len(), "log_error":a.report.event_error,
        "captured":a.report.captured.map(stamp), "limited":a.report.at_limit, "skipped":a.report.skipped,
        "missing_wakes":a.sessions.iter().filter(|s| s.end.is_some() && s.wake.is_none()).count(),
        "timed":a.sessions.iter().filter_map(Session::seconds).count()
    })
}

fn check(a: &Analysis, index: usize) -> Result<Value> {
    let q = *CHECKS.get(index).context("Choose a power check.")?;
    let Some(check) = a.report.check(q) else {
        return Ok(json!({"error":"Not captured in this report."}));
    };
    let text = match &check.output {
        Ok(raw) => raw,
        Err(message) => return Ok(json!({"error":message})),
    };
    let mut result = json!({"raw":text});
    match q {
        Query::Requests => {
            if let Some(r) = &a.requests {
                result["empty"] = json!(r.confirmed_empty);
                result["entries"] = json!(r.entries.iter().map(|item| json!({
                    "category":item.category, "owner":item.owner, "reason":item.explanation, "effect":item.effect()
                })).collect::<Vec<_>>());
            }
        }
        Query::Timers => {
            result["timers"] = json!(
                a.timers
                    .iter()
                    .map(|t| json!({
                        "owner":t.setter, "expires":t.expires, "session":t.matching
                    }))
                    .collect::<Vec<_>>()
            );
        }
        Query::States => result["states"] = json!(a.states),
        _ => {}
    }
    Ok(result)
}

impl Engine {
    fn replace(&mut self, report: capture::Report) -> Value {
        let data = Analysis::new(report);
        let result = overview(&data);
        self.data = Some(data);
        result
    }

    fn finish_scan(&mut self) -> Result<Value> {
        let scan = self.scan.take().context("No scan is running.")?;
        let report = scan
            .worker
            .join()
            .map_err(|_| anyhow::anyhow!("The scan stopped unexpectedly."))?;
        if scan.work.cancelled() {
            return Ok(json!({"cancelled":true}));
        }
        Ok(self.replace(report?))
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let op = request["op"]
            .as_str()
            .context("Select a Sleep operation.")?;
        match op {
            "cancel" => {
                if let Some(scan) = &self.scan {
                    scan.work.cancel();
                }
                return Ok(json!(self.scan.is_some()));
            }
            "progress" => {
                let scan = self.scan.as_ref().context("No scan is running.")?;
                if !scan.worker.is_finished() {
                    return Ok(json!({"phase":scan.work.phase()}));
                }
                return self.finish_scan();
            }
            "scan" | "open" | "export" if self.scan.is_some() => {
                bail!("Wait for the scan or cancel it first.")
            }
            "scan" => {
                let work = Arc::new(desk::Work::default());
                let token = Arc::clone(&work);
                let worker = thread::Builder::new()
                    .name("Sleep power checks".into())
                    .spawn(move || capture::collect(&token))?;
                self.scan = Some(Scan { work, worker });
                return Ok(json!({"phase":"Starting power checks…"}));
            }
            _ => {}
        }
        let path = || -> Result<&Path> {
            let file = if op == "open" {
                input(request)?
            } else {
                Path::new(request["path"].as_str().context("Choose a file.")?)
            };
            ensure!(crate::store::local(file), "Choose a file on a local drive.");
            let root = [
                file.as_os_str().as_encoded_bytes()[0] as u16,
                b':' as u16,
                b'\\' as u16,
                0,
            ];
            ensure!(
                matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6),
                "Choose a local file, not a network location."
            );
            ensure!(
                file.extension().is_some_and(
                    |e| e.eq_ignore_ascii_case("xml") || e.eq_ignore_ascii_case("json")
                ),
                "Choose an event XML document or Sleep JSON file."
            );
            Ok(file)
        };
        if op == "open" {
            return Ok(self.replace(open(path()?)?));
        }
        let a = self
            .data
            .as_ref()
            .context("Scan this PC or open a saved report first.")?;
        match op {
            "check" => check(
                a,
                request["index"].as_u64().context("Choose a power check.")? as usize,
            ),
            "export" => {
                let full = request["power"] == true;
                ensure!(
                    !full || request["confirmed"] == true,
                    "Confirm inclusion of private power check text first."
                );
                let bytes = a.report.exported(full)?;
                desk::save(path()?, "json", &bytes, request["replace"] == true)?;
                Ok(json!(true))
            }
            _ => bail!("Unknown Sleep operation"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_sleep_engine::{capture::Check, events::timestamp};

    fn fixture(output: Result<String, String>) -> Analysis {
        let mut r = capture::parse(r#"<Event><System><Provider Name="Microsoft-Windows-Kernel-Power"/>
            <EventID>42</EventID><TimeCreated SystemTime="2026-01-02T01:02:03Z"/></System></Event>"#).unwrap();
        r.checks.push(Check {
            query: Query::Requests,
            at: timestamp("2026-01-02T03:00:00Z").unwrap(),
            output,
        });
        Analysis::new(r)
    }

    #[test]
    fn invalid_handoffs_leave_current_power_checks_available() -> Result<()> {
        let mut engine = Engine {
            data: Some(fixture(Ok("SYSTEM:\nNone.".into()))),
            scan: None,
        };
        for inputs in [
            json!([]),
            json!(["C:\\a.xml", "C:\\b.xml"]),
            json!(["\\\\other\\report.xml"]),
            json!(["C:\\event.evtx"]),
        ] {
            assert!(
                engine
                    .handle(&json!({"op":"open","inputs":inputs}))
                    .is_err()
            );
        }
        assert_eq!(
            engine.handle(&json!({"op":"check","index":0}))?["raw"],
            "SYSTEM:\nNone."
        );
        Ok(())
    }

    #[test]
    fn cancelling_before_publication_keeps_the_previous_checks() -> Result<()> {
        let work = Arc::new(desk::Work::default());
        let worker = thread::spawn(|| Ok(fixture(Ok("Replacement".into())).report));
        let mut engine = Engine {
            data: Some(fixture(Ok("Original".into()))),
            scan: Some(Scan { work, worker }),
        };
        assert_eq!(engine.handle(&json!({"op":"cancel"}))?, true);
        assert_eq!(engine.finish_scan()?["cancelled"], true);
        assert_eq!(
            engine.handle(&json!({"op":"check","index":0}))?["raw"],
            "Original"
        );
        Ok(())
    }

    #[test]
    fn unavailable_or_unrecognized_requests_are_not_reported_as_none() {
        assert!(overview(&fixture(Err("Denied".into())))["requests"].is_null());
        assert!(overview(&fixture(Ok("Localized".into())))["requests"].is_null());
        let data = fixture(Ok("DISPLAY:\nNone.\nSYSTEM:\nNone.".into()));
        assert_eq!(overview(&data)["requests"], 0);
        assert!(overview(&data)["sessions"][0]["seconds"].is_null());
        assert_eq!(overview(&data)["sessions"][0]["events"][0]["id"], 42);
    }

    #[test]
    fn source_drilldown_links_wakes_newest_first_and_preserves_missing_durations() {
        let mut report = fixture(Ok("SYSTEM:\nNone.".into())).report;
        let mut event = report.records[0].clone();
        report.records.clear();
        event.event = 1;
        for (hour, label) in [(2, "USB pad"), (3, "Other"), (4, "Device - USB Pad")] {
            event.logged = timestamp(&format!("2026-01-02T0{hour}:00:00Z")).unwrap();
            event.woke = Some(event.logged);
            event.source = Some(label.into());
            report.records.push(event.clone());
        }
        report.checks.push(Check {
            query: Query::Armed,
            at: event.logged,
            output: Ok("USB pad".into()),
        });
        let view = overview(&Analysis::new(report));
        assert_eq!(view["sources"][0]["ids"], json!([2, 0]));
        assert_eq!(view["sources"][0]["latest"], view["sessions"][2]["end"]);
        assert_eq!(view["sources"][0]["armed"], true);
        assert_eq!(view["sources"][1]["armed"], false);
        assert!(view["sources"][0]["median"].is_null());
    }

    #[test]
    fn original_output_is_on_demand_and_full_export_requires_confirmation() {
        let a = fixture(Ok("SYSTEM:\n[PROCESS] Synthetic.exe\nPlayback".into()));
        assert!(!overview(&a).to_string().contains("Synthetic.exe"));
        assert_eq!(
            check(&a, 0).unwrap()["entries"][0]["effect"],
            "Can prevent idle sleep"
        );
        let mut engine = Engine {
            data: Some(a),
            scan: None,
        };
        let err = engine
            .handle(&json!({"op":"export","power":true}))
            .unwrap_err();
        assert!(err.to_string().contains("Confirm"));
    }
}
