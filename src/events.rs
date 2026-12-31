use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::{BTreeMap, HashSet};
use std::ptr::{null, null_mut};
use windows_sys::Win32::UI::Shell::ShellExecuteW;

pub type Time = DateTime<Utc>;

pub fn timestamp(text: &str) -> Option<Time> {
    DateTime::parse_from_rfc3339(text.trim())
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

pub struct Event {
    pub id: u16,
    pub created: Option<Time>,
    pub record: Option<u64>,
    pub activity: Option<String>,
    data: BTreeMap<String, String>,
}

impl Event {
    pub fn field(&self, name: &str) -> Option<&str> {
        self.data.get(name).map(String::as_str)
    }
    pub fn time(&self, name: &str) -> Option<Time> {
        self.field(name).and_then(timestamp)
    }
    pub fn number(&self, name: &str) -> Option<u32> {
        self.field(name)?.parse().ok().filter(|n| *n != u32::MAX)
    }
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

fn text<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(n, name)?.text().map(str::trim)
}

pub struct Events {
    pub items: Vec<Event>,
    pub skipped: u32,
}

pub fn parse(input: &str, accepts: impl Fn(&str, u16) -> bool, fields: &[&str]) -> Result<Events> {
    let xml = input.trim_start_matches('\u{feff}').trim();
    let options = || ParsingOptions {
        nodes_limit: 500_000,
        ..Default::default()
    };
    let wrapped;
    let doc = match Document::parse_with_options(xml, options()) {
        Ok(doc) => doc,
        Err(_) => {
            wrapped = format!("<Events>{xml}</Events>");
            Document::parse_with_options(&wrapped, options())
                .context("Expected event XML (not binary EVTX) or an app JSON export")?
        }
    };
    let mut seen = HashSet::new();
    let mut items = vec![];
    let mut skipped = 0;
    let mut computer = None;
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Event")
    {
        let Some(system) = child(node, "System") else {
            skipped += 1;
            continue;
        };
        let Some(id) = text(system, "EventID").and_then(|s| s.parse().ok()) else {
            skipped += 1;
            continue;
        };
        let provider = child(system, "Provider")
            .and_then(|n| n.attribute("Name"))
            .unwrap_or_default();
        if !accepts(provider, id) {
            skipped += 1;
            continue;
        }
        if let Some(name) = text(system, "Computer").filter(|v| !v.is_empty()) {
            ensure!(
                computer.is_none_or(|known: &str| known.eq_ignore_ascii_case(name)),
                "This XML contains events from multiple PCs. Import one PC at a time."
            );
            computer = Some(name);
        }
        let created = child(system, "TimeCreated")
            .and_then(|n| n.attribute("SystemTime"))
            .and_then(timestamp);
        let record = text(system, "EventRecordID").and_then(|s| s.parse().ok());
        if let Some(no) = record
            && !seen.insert((id, no, created))
        {
            skipped += 1;
            continue;
        }
        let activity = child(system, "Correlation")
            .and_then(|n| n.attribute("ActivityID"))
            .filter(|s| {
                !s.is_empty() && s.len() <= 64 && *s != "{00000000-0000-0000-0000-000000000000}"
            })
            .map(str::to_ascii_lowercase);
        let mut data = BTreeMap::new();
        if let Some(body) = child(node, "EventData") {
            for element in body.children().filter(Node::is_element) {
                let Some(name) = element.attribute("Name") else {
                    continue;
                };
                if let Some(s) = element.text().map(str::trim).filter(|s| !s.is_empty())
                    && fields.contains(&name)
                {
                    ensure!(
                        s.len() <= 2048,
                        "Event field {name} exceeds the supported size."
                    );
                    data.insert(name.to_owned(), s.to_owned());
                }
            }
        }
        items.push(Event {
            id,
            created,
            record,
            activity,
            data,
        });
        ensure!(
            items.len() <= 5000,
            "Too many events. Export at most 5,000 relevant records."
        );
    }
    Ok(Events { items, skipped })
}

pub fn settings(uri: &'static str) -> Result<()> {
    let target = uri.encode_utf16().chain([0]).collect::<Vec<_>>();
    // Only constant ms-settings: pages supplied by our buttons are dispatched.
    let status = unsafe { ShellExecuteW(null_mut(), null(), target.as_ptr(), null(), null(), 1) };
    ensure!(
        status as isize > 32,
        "Windows could not open Settings. Open it manually and search for the page."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_and_deduplicates_but_never_combines_machines() {
        let event = "<Event><System><Provider Name='P'/><EventID>7</EventID><EventRecordID>45</EventRecordID><Computer>synthetic</Computer></System></Event>";
        let input = format!("{event}{event}");
        let events = parse(&input, |p, n| p == "P" && n == 7, &[]).unwrap();
        assert_eq!((events.items.len(), events.skipped), (1, 1));
        assert!(parse(&input.replacen("synthetic", "other", 1), |_, _| true, &[]).is_err());
        assert!(parse("<!DOCTYPE x><Event/>", |_, _| true, &[]).is_err());
    }
}
