use crate::{
    analysis::{Analysis, Mode, Session, median},
    capture::{CHECKS, Query},
    desk::{metrics, pages},
    events::Time,
    plot::{Point, bars},
};
use pulse_ui::{Palette, badge, egui::*, empty, item, panel, property, section, small};
use std::cmp::Reverse;

fn date(at: Time) -> String {
    at.format("%Y-%m-%d %H:%M:%S").to_string()
}
fn when(at: Option<Time>) -> String {
    at.map(date).unwrap_or_else(|| "Unknown".into())
}
fn duration(s: Option<i64>) -> String {
    match s {
        None => "Unknown".to_owned(),
        Some(n) if n < 60 => format!("{n} s"),
        Some(n) if n < 3600 => format!("{} m {:02} s", n / 60, n % 60),
        Some(n) => format!("{} h {:02} m", n / 3600, n / 60 % 60),
    }
}

fn matches_mode(s: &Session, index: usize) -> bool {
    match index {
        1 => s.mode == Mode::Standby,
        2 => s.mode == Mode::Hibernate,
        3 => s.mode == Mode::Modern,
        4 => s.mode == Mode::Unspecified,
        _ => true,
    }
}

fn modes(ui: &mut Ui, selected: &mut usize) -> bool {
    let old = *selected;
    ui.horizontal_wrapped(|ui| {
        for (i, name) in ["All", "Sleep", "Hibernate", "Modern Standby", "Unspecified"]
            .iter()
            .enumerate()
        {
            ui.selectable_value(selected, i, *name);
        }
    });
    old != *selected
}

#[derive(Default)]
pub struct View {
    pub page: usize,
    pub detail: Option<usize>,
    check: usize,
    mode: usize,
    trend_mode: usize,
    focus: usize,
    query: String,
    group_q: String,
    group: Option<usize>,
    sort: usize,
    offsets: [usize; 3],
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, t: Palette, a: &Analysis) {
        match self.page {
            0 => self.overview(ui, t, a),
            1 => self.checks(ui, t, a),
            2 => self.history(ui, t, a),
            3 => self.groups(ui, t, a),
            _ => guide(ui, t, Some(a)),
        }
    }

    fn overview(&mut self, ui: &mut Ui, t: Palette, a: &Analysis) {
        let request_count = a
            .requests
            .as_ref()
            .map(|r| {
                if r.entries.is_empty() && !r.confirmed_empty {
                    "Review text".into()
                } else {
                    r.entries.len().to_string()
                }
            })
            .unwrap_or_else(|| "Unknown".into());
        let missing = a
            .sessions
            .iter()
            .filter(|s| s.end.is_some() && s.wake.is_none())
            .count();
        let complete = a.sessions.iter().filter(|s| s.seconds().is_some()).count();
        metrics(
            ui,
            t,
            &[
                ("Power requests", request_count, "At scan time only"),
                (
                    "Timed intervals",
                    complete.to_string(),
                    "Explicit and estimated",
                ),
                (
                    "Unattributed wakes",
                    missing.to_string(),
                    "Wake time, no source",
                ),
            ],
        );
        let failed = a.report.checks.iter().filter(|c| c.output.is_err()).count();
        if failed > 0 || a.report.checks.is_empty() || a.report.event_error.is_some() {
            panel(ui, t, |ui| {
                if a.report.checks.is_empty() {
                    ui.label(small(
                        t,
                        "Event-only report. Power requests and last wake were not recorded.",
                    ));
                } else if failed > 0 {
                    ui.colored_label(t.warning, format!("{failed} unavailable power checks. Open Power checks for individual results."));
                }
                if let Some(err) = &a.report.event_error {
                    ui.colored_label(t.warning, format!("System log unavailable. {err}"));
                }
            });
        }
        panel(ui, t, |ui| {
            ui.label(section("Last wake vs. event history"));
            self.cross_check(ui, t, a);
            ui.horizontal_wrapped(|ui| {
                if ui.button("See power requests").clicked() {
                    self.check = 0;
                    self.page = 1;
                }
                if ui.button("All transitions").clicked() {
                    self.page = 2;
                }
                if ui.button("Rank wake sources").clicked() {
                    self.page = 3;
                }
            });
        });
        panel(ui, t, |ui| {
            ui.label(section("Time between entry and wake"));
            modes(ui, &mut self.trend_mode);
            let mut ids: Vec<_> = a
                .sessions
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, s)| matches_mode(s, self.trend_mode))
                .take(30)
                .collect();
            ids.reverse();
            let points: Vec<_> = ids
                .iter()
                .map(|(_, s)| {
                    let hours = s.seconds().map(|v| v as f64 / 3600.);
                    let (value, extra) = if s.trouble.is_some() {
                        (hours, None)
                    } else {
                        (hours.map(|_| 0.), hours)
                    };
                    Point {
                        label: s.at.format("%b %d · %H:%M").to_string(),
                        value,
                        extra,
                        hint: format!(
                            "{} · {}\n{} · {}\n{}",
                            date(s.at),
                            s.mode.label(),
                            duration(s.seconds()),
                            s.source(),
                            s.evidence()
                        ),
                    }
                })
                .collect();
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(t.series[0], "Explicit");
                ui.colored_label(t.series[1], "Kernel estimate");
                ui.label(small(t, "Dots: unknown · Up to 30 latest transitions"));
            });
            if let Some(i) = bars(ui, t, &points, "hours") {
                self.detail = Some(ids[i].0);
            }
            let median_time = median(ids.iter().filter_map(|(_, s)| s.seconds()));
            let short = ids
                .iter()
                .filter(|(_, s)| s.seconds().is_some_and(|n| n < 300))
                .count();
            ui.label(format!(
                "Median {}   ·   {short} under 5 min   ·   {} timed",
                duration(median_time),
                ids.iter().filter(|(_, s)| s.seconds().is_some()).count()
            ));
            ui.label(small(t, "Oldest to newest. No inference about actual low-power residency. Short intervals can be intentional; look for repeated sources and timing."));
        });
    }

    fn cross_check(&mut self, ui: &mut Ui, t: Palette, a: &Analysis) {
        if let Some(check) = &a.cross {
            ui.label(format!(
                "Query: {}",
                check
                    .query_source
                    .as_deref()
                    .unwrap_or("No recognized source · see Windows output")
            ));
            if let Some(i) = check.latest {
                let s = &a.sessions[i];
                let text = format!("Event: {}   ·   {}", when(s.end), s.source());
                if ui.add(Button::new(text).wrap()).clicked() {
                    self.detail = Some(i);
                }
            }
            ui.label(small(t, &check.label));
        } else {
            ui.label(
                "No successful last-wake reading. Look for explicit wake-source text in History.",
            );
        }
    }

    fn checks(&mut self, ui: &mut Ui, t: Palette, a: &Analysis) {
        if a.report.checks.is_empty() {
            empty(
                ui,
                t,
                "\u{e945}",
                "No power checks in this report",
                "Scan this PC for point-in-time evidence or import a report that includes the original power checks.",
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for (i, kind) in CHECKS.iter().enumerate() {
                if ui
                    .selectable_value(&mut self.check, i, kind.label())
                    .changed()
                {
                    self.offsets[2] = 0;
                }
            }
        });
        let kind = CHECKS[self.check];
        panel(ui, t, |ui| {
            ui.label(section(format!("powercfg {}", kind.args().join(" "))));
            ui.label(kind.help());
            let Some(c) = a.report.check(kind) else {
                ui.label("Not captured.");
                return;
            };
            ui.label(small(t, format!("Queried {} UTC", date(c.at))));
            match &c.output {
                Err(err) => {
                    ui.colored_label(t.warning, "Unavailable · not evidence of an empty result");
                    ui.label(err);
                    ui.label(small(t, "Access and support vary by Windows policy and hardware. Try a later scan or review the other checks. Sleep does not request elevation."));
                }
                Ok(raw) => {
                    if kind == Query::Requests
                        && let Some(r) = &a.requests
                    {
                        if r.confirmed_empty {
                            ui.label("Windows listed no active requests at this instant.");
                        } else if r.entries.is_empty() {
                            ui.colored_label(t.warning, "Could not identify requests in this output. Review the original text below.");
                        } else {
                            let range = pages(ui, t, &mut self.offsets[2], r.entries.len(), 5);
                            for entry in &r.entries[range] {
                                ui.separator();
                                ui.horizontal_wrapped(|ui| {
                                    badge(ui, t, &entry.category);
                                    ui.strong(entry.effect());
                                });
                                ui.add(Label::new(&entry.owner).wrap());
                                if !entry.explanation.is_empty() {
                                    ui.label(small(t, &entry.explanation));
                                }
                            }
                            ui.label(small(t, "Check whether the app is busy with expected work such as playback. Save your work and rescan later. Do not override an unfamiliar request."));
                        }
                    }
                    if kind == Query::LastWake {
                        self.cross_check(ui, t, a);
                    }
                    if kind == Query::Timers && !a.timers.is_empty() {
                        ui.label(small(t, "Expiry text is shown as supplied by Windows, not converted to UTC. An owner match does not identify a particular scheduled task."));
                        let range = pages(ui, t, &mut self.offsets[2], a.timers.len(), 5);
                        for timer in &a.timers[range] {
                            ui.separator();
                            ui.label(&timer.setter);
                            ui.label(format!("Expires: {}", timer.expires));
                            if let Some(i) = timer.matching
                                && ui
                                    .button(format!(
                                        "Same owner in event · {} UTC",
                                        date(a.sessions[i].at)
                                    ))
                                    .clicked()
                            {
                                self.detail = Some(i);
                            }
                        }
                    }
                    if kind == Query::Armed {
                        let matched: Vec<_> = a
                            .groups
                            .iter()
                            .enumerate()
                            .filter(|(_, g)| g.armed)
                            .collect();
                        if matched.is_empty() {
                            ui.label(small(t, "No exact device-label match in recorded wake sources. Different labels may describe the same device."));
                        } else {
                            ui.label(section("Also named in wake history"));
                            let range = pages(ui, t, &mut self.offsets[2], matched.len(), 5);
                            for &(i, g) in &matched[range] {
                                if ui
                                    .add(
                                        Button::new(format!(
                                            "{} · {} recorded wakes",
                                            g.name,
                                            g.ids.len()
                                        ))
                                        .wrap(),
                                    )
                                    .clicked()
                                {
                                    self.reset_history();
                                    self.group = Some(i);
                                    self.page = 2;
                                }
                            }
                        }
                    }
                    if kind == Query::States && !a.states.is_empty() {
                        ui.label(section("Reported available at capture"));
                        for state in &a.states {
                            ui.label(state);
                        }
                    }
                    ui.separator();
                    ui.label(section("Windows output"));
                    ScrollArea::vertical()
                        .id_salt(("text", self.check))
                        .max_height(250.)
                        .show(ui, |ui| {
                            ui.add(
                                Label::new(RichText::new(raw).monospace())
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                    if ui
                        .button("Copy query output")
                        .on_hover_text("May include local paths and device identifiers")
                        .clicked()
                    {
                        ui.ctx().copy_text(raw.clone());
                    }
                }
            }
        });
    }

    fn reset_history(&mut self) {
        self.group = None;
        self.query.clear();
        self.focus = 0;
        self.mode = 0;
        self.sort = 0;
        self.offsets[0] = 0;
    }

    fn history(&mut self, ui: &mut Ui, t: Palette, a: &Analysis) {
        if a.sessions.is_empty() {
            empty(
                ui,
                t,
                "\u{e81c}",
                "No transitions recorded",
                "Check log availability in Guide, or import another report. Power checks alone cannot reconstruct past sessions.",
            );
            return;
        }
        if let Some(group) = self.group {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Show all sources").clicked() {
                    self.reset_history();
                }
                ui.add(Label::new(&a.groups[group].name).truncate());
            });
        }
        if modes(ui, &mut self.mode) {
            self.offsets[0] = 0;
        }
        ui.horizontal_wrapped(|ui| {
            if pulse_ui::search(ui, &mut self.query, "Date, reason, source · Ctrl+F", 215.)
                .changed()
            {
                self.offsets[0] = 0;
            }
            let orders = ["Latest first", "Longest first", "Shortest first"];
            ComboBox::from_id_salt("sort")
                .selected_text(orders[self.sort])
                .show_ui(ui, |ui| {
                    for (i, text) in orders.iter().enumerate() {
                        if ui.selectable_value(&mut self.sort, i, *text).changed() {
                            self.offsets[0] = 0;
                        }
                    }
                });
            if ui.button("Reset").clicked() {
                self.reset_history();
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (i, text) in [
                "All evidence",
                "Under 5 min",
                "Unknown source",
                "No duration",
            ]
            .iter()
            .enumerate()
            {
                if ui.selectable_value(&mut self.focus, i, *text).changed() {
                    self.offsets[0] = 0;
                }
            }
        });
        let q = self.query.trim().to_lowercase();
        let ids: Vec<_> = if let Some(i) = self.group {
            a.groups[i].ids.clone()
        } else {
            (0..a.sessions.len()).rev().collect()
        };
        let mut matched: Vec<_> = ids
            .into_iter()
            .filter(|&i| {
                let s = &a.sessions[i];
                let include = match self.focus {
                    1 => s.seconds().is_some_and(|n| n < 300),
                    2 => s.wake.is_none() && s.end.is_some(),
                    3 => s.seconds().is_none(),
                    _ => true,
                };
                include
                    && matches_mode(s, self.mode)
                    && (q.is_empty()
                        || date(s.at).contains(&q)
                        || when(s.start).contains(&q)
                        || s.reason.to_lowercase().contains(&q)
                        || s.source().to_lowercase().contains(&q))
            })
            .collect();
        match self.sort {
            1 => matched.sort_by_key(|&i| Reverse(a.sessions[i].seconds())),
            2 => matched.sort_by_key(|&i| a.sessions[i].seconds().unwrap_or(i64::MAX)),
            _ => {}
        }
        if matched.is_empty() {
            empty(
                ui,
                t,
                "\u{e721}",
                "No matches",
                "Reset filters to see all recorded transitions.",
            );
            return;
        }
        ui.label(small(
            t,
            format!(
                "{} results · Select a transition for original times and event IDs",
                matched.len()
            ),
        ));
        let range = pages(ui, t, &mut self.offsets[0], matched.len(), 10);
        for &i in &matched[range] {
            let s = &a.sessions[i];
            let headline = format!(
                "{}  ·  {}  ·  {}",
                when(s.start),
                s.mode.label(),
                duration(s.seconds())
            );
            let line = format!(
                "Wake: {}  ·  {}  ·  {}",
                when(s.end),
                s.source(),
                s.evidence()
            );
            if item(ui, t, &headline, &line, false)
                .on_hover_text(&line)
                .clicked()
            {
                self.detail = Some(i);
            }
        }
    }

    fn groups(&mut self, ui: &mut Ui, t: Palette, a: &Analysis) {
        if a.groups.is_empty() {
            empty(
                ui,
                t,
                "\u{e9d2}",
                "No wake observations",
                "A power query or an entry event alone does not identify historical wake sources.",
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if pulse_ui::search(ui, &mut self.group_q, "Filter source · Ctrl+F", 260.).changed() {
                self.offsets[1] = 0;
            }
            if ui.button("Clear").clicked() {
                self.group_q.clear();
                self.offsets[1] = 0;
            }
        });
        ui.label(small(t, "Counted from wake events, not powercfg. Unknown means no source text. An armed match means the device label also appeared in this report’s wake_armed query, not that permission caused the wake."));
        let q = self.group_q.trim().to_lowercase();
        let groups: Vec<_> = a
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.name.to_lowercase().contains(&q))
            .collect();
        if groups.is_empty() {
            ui.label("No matching source. Clear the filter to see all wakes.");
            return;
        }
        let range = pages(ui, t, &mut self.offsets[1], groups.len(), 8);
        let peak = a.groups[0].ids.len() as f32;
        for &(j, g) in &groups[range] {
            let latest = &a.sessions[g.ids[0]];
            let headline = format!("{} wakes   ·   {}", g.ids.len(), g.name);
            let line = format!(
                "Last event {}  ·  Median {}{}",
                date(latest.at),
                duration(median(
                    g.ids.iter().filter_map(|&i| a.sessions[i].seconds())
                )),
                if g.armed { "  ·  Armed match" } else { "" }
            );
            if item(ui, t, &headline, &line, false)
                .on_hover_text(&g.name)
                .clicked()
            {
                self.reset_history();
                self.group = Some(j);
                self.page = 2;
            }
            pulse_ui::meter(
                ui,
                t,
                g.ids.len() as f32 / peak,
                if g.armed { t.series[1] } else { t.accent },
            );
        }
    }

    pub fn inspect(&mut self, ctx: &Context, t: Palette, a: &Analysis) {
        let Some(i) = self.detail else { return };
        let s = &a.sessions[i];
        let m = Modal::new("session".into()).frame(pulse_ui::card(t)).show(ctx, |ui| {
            ui.set_width(540.);
            ScrollArea::vertical().max_height(ctx.content_rect().height() - 160.).show(ui, |ui| {
                ui.label(section(format!("{}  ·  {}", s.mode.label(), duration(s.seconds()))));
                property(ui, t, "Entered · UTC", &when(s.start));
                property(ui, t, "Woke · UTC", &when(s.end));
                property(ui, t, "Entry reason", &s.reason);
                ui.label(format!("Wake source: {}", s.source()));
                ui.label(small(t, s.evidence()));
                if let Some(j) = s.trouble {
                    let r = &a.report.records[j];
                    if let Some(timer) = &r.timer { ui.label(format!("Wake timer owner: {timer}")); }
                    if let Some(code) = r.wake_type { ui.label(small(t, format!("Wake source type code {code}"))); }
                }
                if let Some(check) = &a.cross && check.latest == Some(i) { ui.label(small(t, &check.label)); }
                if s.wake.is_none() { ui.label("No source text was recorded. A current request, timer or armed device cannot fill this gap."); }
                ui.separator();
                ui.label(section("Matched events"));
                for j in [s.enter, s.resume, s.trouble].into_iter().flatten() {
                    let r = &a.report.records[j];
                    ui.strong(format!("{}  ·  Event {}  ·  {}", r.provider(), r.event, date(r.logged)));
                    ui.horizontal_wrapped(|ui| {
                        for (name, v) in [("Record", r.number), ("Reason", r.reason.map(u64::from)), ("State", r.state.map(u64::from)), ("Scenario", r.scenario.map(u64::from))] {
                            if let Some(v) = v { ui.label(small(t, format!("{name} {v}"))); }
                        }
                    });
                    if let Some(id) = &r.activity { ui.label(small(t, format!("Activity {id}"))); }
                }
                ui.label(small(t, "Times above are log times in UTC. Explicit event 1 timestamps take precedence. Kernel-only durations use event timestamps, not measured sleep residency."));
            });
            ui.button("Close   ·   Esc").clicked()
        });
        if m.inner || m.should_close() {
            self.detail = None;
        }
    }
}

pub fn guide(ui: &mut Ui, t: Palette, a: Option<&Analysis>) {
    if let Some(a) = a {
        panel(ui, t, |ui| {
            ui.label(section("Evidence coverage"));
            ui.label(format!(
                "{} events   ·   {} skipped or duplicate   ·   {} successful power checks",
                a.report.records.len(),
                a.report.skipped,
                a.report.checks.iter().filter(|c| c.output.is_ok()).count()
            ));
            if let Some(error) = &a.report.event_error {
                ui.colored_label(t.warning, error);
            }
            if a.report.at_limit {
                ui.colored_label(
                    t.warning,
                    "Capture limit reached. Older endpoints may be missing.",
                );
            }
        });
    }
    for (heading, body) in [
        (
            "Scan or open",
            "Scan this PC runs five read-only powercfg queries, then requests up to 3,000 matching System events. No background monitoring. Open accepts Sleep JSON or Windows System event XML (one PC), not binary EVTX.",
        ),
        (
            "How transitions are matched",
            "Power-Troubleshooter 1 supplies sleep and wake timestamps. Nearest Kernel-Power 42 / 107 events within two minutes provide context. Unmatched 42 / 107 and Modern Standby 506 / 507 events are paired separately without crossing known restart or shutdown boundaries. Incomplete pairs stay visible.",
        ),
        (
            "Use evidence carefully",
            "A power request can explain why idle sleep is delayed now. For unexpected wakes, compare the event source and time with the last-wake reading and armed devices. Current timers and requests are not historical causes. Localized output may require manual review.",
        ),
        (
            "Keep reports private",
            "Event history exports include activity times, source labels and timer owners. Full exports also contain Windows query output with paths and device identifiers. Files stay local unless you share them.",
        ),
        (
            "Shortcuts",
            "F5 or Ctrl+R scan · Ctrl+O open · Ctrl+E export events · Ctrl+1–5 views · Ctrl+F search History or Wake sources · Tab / Enter select · Esc close · Ctrl+B sidebar",
        ),
    ] {
        panel(ui, t, |ui| {
            ui.label(section(heading));
            ui.label(body);
        });
    }
}
