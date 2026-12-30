#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod capture;
mod desk;
mod events;
mod plot;
mod views;

use analysis::Analysis;
use desk::Desk;
use pulse_ui::{Shell, body, eframe, egui::*, header, panel, primary, section, small};
use std::{path::PathBuf, sync::Arc};

const NAV: &[(&str, &str)] = &[
    ("\u{e708}", "Overview"),
    ("\u{e945}", "Power checks"),
    ("\u{e81c}", "History"),
    ("\u{e9d2}", "Wake sources"),
    ("\u{e946}", "Guide"),
];

fn main() {
    pulse_ui::run("Sleep", |_, shell| SleepApp {
        shell,
        job: Desk::default(),
        data: None,
        source: String::new(),
        view: views::View::default(),
        confirm: false,
    });
}

struct SleepApp {
    shell: Shell,
    job: Desk<Done>,
    data: Option<Arc<Analysis>>,
    source: String,
    view: views::View,
    confirm: bool,
}

enum Done {
    Data(Arc<Analysis>, String),
    Notice(String),
}

impl SleepApp {
    fn scan(&mut self, ctx: &Context) {
        self.job.start(ctx, "Starting read-only checks…", |work| {
            let a = Analysis::new(capture::collect(work)?);
            work.check()?;
            Ok(Some(Done::Data(Arc::new(a), "This PC".into())))
        });
    }

    fn open(&mut self, ctx: &Context, path: Option<PathBuf>) {
        self.job.start(ctx, "Opening sleep history…", move |work| {
            let Some(p) = desk::pick(path, &["json", "xml"]) else {
                return Ok(None);
            };
            work.step("Checking sleep records…")?;
            let report = capture::parse(&desk::read(&p)?)?;
            work.step("Matching transitions…")?;
            let a = Analysis::new(report);
            work.check()?;
            Ok(Some(Done::Data(
                Arc::new(a),
                format!(
                    "Imported · {}",
                    p.file_name().unwrap_or_default().to_string_lossy()
                ),
            )))
        });
    }

    fn export(&mut self, ctx: &Context, power: bool) {
        if let Some(a) = self.data.clone() {
            self.job
                .start(ctx, "Preparing a portable report…", move |work| {
                    let bytes = a.report.exported(power)?;
                    let name = if power {
                        "Sleep-full.json"
                    } else {
                        "Sleep-history.json"
                    };
                    Ok(desk::export(work, name, &bytes)?
                        .map(|p| Done::Notice(format!("Saved {}", p.display()))))
                });
        }
    }

    fn settings(&mut self, ctx: &Context) {
        self.job
            .start(ctx, "Opening Windows power settings…", |work| {
                work.check()?;
                events::settings("ms-settings:powersleep")?;
                Ok(Some(Done::Notice(
                    "Sent the power page to Windows Settings. No settings changed by Sleep.".into(),
                )))
            });
    }
}

impl eframe::App for SleepApp {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if let Some(done) = self.job.poll(ctx) {
            match done {
                Done::Data(a, source) => {
                    self.view = views::View::default();
                    self.source = source;
                    self.data = Some(a);
                    self.shell
                        .notice("Report ready · Review coverage and timestamps");
                }
                Done::Notice(s) => self.shell.notice(s),
            }
        }
        if self.view.detail.is_none() && !self.confirm {
            desk::shortcuts(ctx, &mut self.view.page, NAV.len());
            let paths = pulse_ui::dropped(ctx);
            if !paths.is_empty() && (paths.len() > 1 || self.job.busy()) {
                self.shell
                    .notice("Drop one report after the current task finishes.");
            } else if !self.job.busy() {
                if let Some(p) = paths.first() {
                    self.open(ctx, Some(p.clone()));
                } else if desk::key(ctx, Key::R) || ctx.input(|i| i.key_pressed(Key::F5)) {
                    self.scan(ctx);
                } else if desk::key(ctx, Key::O) {
                    self.open(ctx, None);
                } else if desk::key(ctx, Key::E) {
                    self.export(ctx, false);
                }
            }
        }
        self.shell.nav(
            ctx,
            &mut self.view.page,
            NAV,
            "F5   Scan this PC\nCtrl+O   Open\nCtrl+E   Save history\nCtrl+1–5   Views",
        );
        let t = self.shell.t;
        body(t).show(ctx, |ui| {
            header(ui, NAV[self.view.page].1, |ui| {
                ui.add_enabled_ui(!self.job.busy(), |ui| {
                    if primary(ui, t, "Scan this PC").clicked() { self.scan(ctx); }
                    if ui.button("Open…").clicked() { self.open(ctx, None); }
                    ui.add_enabled_ui(self.data.is_some(), |ui| {
                        ui.menu_button("Export", |ui| {
                            if ui.add_enabled(self.data.as_ref().is_some_and(|a| !a.report.records.is_empty()), Button::new("Event history · JSON…")).clicked() {
                                ui.close(); self.export(ctx, false);
                            }
                            if ui.add_enabled(self.data.as_ref().is_some_and(|a| !a.report.checks.is_empty()), Button::new("Include power checks…")).clicked() {
                                ui.close(); self.confirm = true;
                            }
                        });
                    });
                });
            });
            self.job.status(ui, t);
            ScrollArea::vertical().id_salt(("page", self.view.page)).auto_shrink([false, false]).show(ui, |ui| {
                if let Some(a) = &self.data {
                    let when = a.report.captured.map(|d| format!(" · Captured {}", d.format("%Y-%m-%d %H:%M:%S"))).unwrap_or_default();
                    let line = format!("{}{when}  ·  {} events  ·  UTC", self.source, a.report.records.len());
                    ui.add(Label::new(small(t, &line)).truncate()).on_hover_text(line);
                    self.view.show(ui, t, a);
                } else {
                    if self.view.page != 4 {
                        panel(ui, t, |ui| {
                            ui.label(section("Why is this PC awake?"));
                            ui.label("Read active power requests, wake timers, last wake, armed devices and supported states. Match historical sleep and wake events without changing power settings.");
                            ui.add_enabled_ui(!self.job.busy(), |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if primary(ui, t, "Run checks and read events").clicked() { self.scan(ctx); }
                                    if ui.button("Open a report…").clicked() { self.open(ctx, None); }
                                });
                            });
                            ui.label(small(t, "No background service. Drop a Sleep JSON report or System event XML file here. Scans can include process paths, device names and scheduled tasks."));
                        });
                    }
                    views::guide(ui, t, None);
                }
                if matches!(self.view.page, 1 | 4) {
                    panel(ui, t, |ui| {
                        ui.label("Check idle timeouts in Windows Settings on this PC. This opens the local page even for an imported report.");
                        if ui.add_enabled(!self.job.busy(), Button::new("Open Power & sleep settings")).clicked() { self.settings(ctx); }
                    });
                }
            });
        });
        if let Some(a) = &self.data {
            self.view.inspect(ctx, t, a);
        }
        if self.confirm
            && pulse_ui::dialog(ctx, t, "Include power query text?", |ui| {
                ui.label("The full JSON file includes raw Windows responses, which can expose usernames in paths, device identifiers, process names and timer tasks. Store it privately. Use Event history to omit these checks.");
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, t, "Choose destination…").clicked() {
                        self.export(ctx, true);
                        true
                    } else {
                        ui.button("Cancel").clicked()
                    }
                })
                .inner
            })
        {
            self.confirm = false;
        }
        self.shell.finish(ctx);
    }
}
