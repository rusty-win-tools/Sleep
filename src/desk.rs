use anyhow::{Context as _, Result, anyhow, bail, ensure};
use pulse_ui::{Palette, egui::*, panel, small};
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
};

pub const LIMIT: usize = 24 * 1024 * 1024;

fn bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "Input exceeds the {} KiB safety limit. Try a smaller report.",
        limit / 1024
    );
    Ok(bytes)
}

pub fn decode(bytes: &[u8]) -> Result<String> {
    let little = bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0);
    let big = bytes.starts_with(&[0xfe, 0xff]) || bytes.first() == Some(&0);
    if little || big {
        ensure!(bytes.len().is_multiple_of(2), "Truncated UTF-16 text");
        let words: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                if little {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        Ok(String::from_utf16(&words)?
            .trim_start_matches('\u{feff}')
            .to_owned())
    } else {
        Ok(std::str::from_utf8(bytes)
            .context("Use UTF-8 or UTF-16 text")?
            .trim_start_matches('\u{feff}')
            .to_owned())
    }
}

pub fn read(path: &Path) -> Result<String> {
    let f =
        File::open(path).context("Cannot open this file. Check its location and permissions")?;
    ensure!(
        f.metadata()?.is_file(),
        "Choose a regular file, not a folder or device"
    );
    decode(&bounded(f, LIMIT)?)
}

pub fn pick(path: Option<PathBuf>, extensions: &[&str]) -> Option<PathBuf> {
    path.or_else(|| {
        rfd::FileDialog::new()
            .add_filter("Supported files", extensions)
            .pick_file()
    })
}

pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() <= LIMIT,
        "The file would exceed 24 MiB; nothing was written."
    );
    let mut pending =
        tempfile::NamedTempFile::new_in(path.parent().context("No destination folder")?)?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    pending
        .persist(path)
        .map_err(|e| e.error)
        .context("Cannot save here. Close any open copy or choose another folder.")?;
    Ok(())
}

pub fn export(work: &Work, name: &str, bytes: &[u8]) -> Result<Option<PathBuf>> {
    let ext = name.rsplit_once('.').context("Missing format")?.1;
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
    else {
        return Ok(None);
    };
    ensure!(
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext)),
        "Choose a .{ext} filename. Nothing was written."
    );
    work.step("Saving a complete copy…")?;
    write(&path, bytes)?;
    Ok(Some(path))
}

pub struct Work {
    cancel: AtomicBool,
    label: Mutex<String>,
    ctx: Context,
}

impl Work {
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "Cancelled");
        Ok(())
    }

    pub fn step(&self, label: &str) -> Result<()> {
        self.check()?;
        *self.label.lock().unwrap() = label.to_owned();
        self.ctx.request_repaint();
        Ok(())
    }

    pub fn command(
        &self,
        tool: &'static str,
        args: &[&'static str],
        folder: Option<&Path>,
        seconds: u64,
    ) -> Result<Vec<u8>> {
        self.check()?;
        let mut dir = [0u16; 32768];
        // Resolve system tools through Windows, never PATH or the working folder.
        let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
        ensure!(
            n > 0 && n < dir.len(),
            "Could not locate Windows system tools"
        );
        let system = PathBuf::from(OsString::from_wide(&dir[..n]));
        let mut child = Command::new(system.join(tool))
            .args(args)
            .current_dir(folder.unwrap_or(&system))
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Cannot start {tool}. Check Windows application policy."))?;
        let output = child.stdout.take().unwrap();
        let errors = child.stderr.take().unwrap();
        let out = thread::spawn(move || bounded(output, LIMIT));
        let err = thread::spawn(move || bounded(errors, 65536));
        let start = Instant::now();
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Err(e) => break Err(anyhow!(e)),
                Ok(None) => {}
            }
            if let Err(e) = self.check() {
                break Err(e);
            }
            if start.elapsed().as_secs() >= seconds {
                break Err(anyhow!(
                    "{tool} did not finish in {seconds} seconds. Try again or import a saved file."
                ));
            }
            thread::sleep(Duration::from_millis(50));
        };
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let status = result?;
        let stdout = out
            .join()
            .map_err(|_| anyhow!("Cannot read tool output"))??;
        let stderr = err
            .join()
            .map_err(|_| anyhow!("Cannot read tool errors"))??;
        if !status.success() {
            let message =
                decode(if stderr.is_empty() { &stdout } else { &stderr }).unwrap_or_default();
            let message: String = message.trim().chars().take(360).collect();
            bail!("{tool} returned {status}. {message}");
        }
        Ok(stdout)
    }
}

struct Running<T> {
    worker: Arc<Work>,
    done: Receiver<Result<Option<T>>>,
    since: Instant,
}

pub struct Desk<T> {
    running: Option<Running<T>>,
    closing: bool,
    pub error: Option<String>,
}

impl<T> Default for Desk<T> {
    fn default() -> Self {
        Self {
            running: None,
            closing: false,
            error: None,
        }
    }
}

impl<T> Drop for Desk<T> {
    fn drop(&mut self) {
        if let Some(r) = &self.running {
            r.worker.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl<T: Send + 'static> Desk<T> {
    pub fn busy(&self) -> bool {
        self.running.is_some() || self.closing
    }

    pub fn start(
        &mut self,
        ctx: &Context,
        label: &str,
        f: impl FnOnce(&Work) -> Result<Option<T>> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        let worker = Arc::new(Work {
            cancel: AtomicBool::new(false),
            label: Mutex::new(label.to_owned()),
            ctx: ctx.clone(),
        });
        let work = worker.clone();
        let (tx, done) = sync_channel(1);
        self.error = None;
        match thread::Builder::new()
            .name("Report worker".into())
            .spawn(move || {
                let result = f(&work);
                let _ = tx.send(result);
                work.ctx.request_repaint();
            }) {
            Ok(_) => {
                self.running = Some(Running {
                    worker,
                    done,
                    since: Instant::now(),
                })
            }
            Err(e) => self.error = Some(format!("Cannot start worker: {e}")),
        }
    }

    pub fn poll(&mut self, ctx: &Context) -> Option<T> {
        let r = self.running.as_ref()?;
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            r.worker.cancel.store(true, Ordering::Relaxed);
            self.closing = true;
        }
        let result = match r.done.try_recv() {
            Ok(v) => v,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow!("Worker stopped unexpectedly. Please retry."))
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(150));
                return None;
            }
        };
        let cancelled = r.worker.cancel.load(Ordering::Relaxed);
        self.running = None;
        if self.closing {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        match result {
            Ok(v) => v,
            Err(e) => {
                if !cancelled {
                    self.error = Some(format!("{e:#}").chars().take(600).collect());
                }
                None
            }
        }
    }

    pub fn status(&mut self, ui: &mut Ui, t: Palette) {
        if let Some(r) = &self.running {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                let cancel = r.worker.cancel.load(Ordering::Relaxed);
                let label = if cancel {
                    "Stopping… Cancel any open file dialog.".to_owned()
                } else {
                    r.worker.label.lock().unwrap().clone()
                };
                ui.label(small(
                    t,
                    format!("{label}   {} s", r.since.elapsed().as_secs()),
                ));
                if !cancel && ui.small_button("Cancel").clicked() {
                    r.worker.cancel.store(true, Ordering::Relaxed);
                }
            });
        }
        if let Some(message) = self.error.clone() {
            panel(ui, t, |ui| {
                ui.colored_label(t.warning, message);
                if ui.small_button("Dismiss").clicked() {
                    self.error = None;
                }
            });
        }
    }
}

pub fn key(ctx: &Context, key: Key) -> bool {
    ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, key))
}

pub fn shortcuts(ctx: &Context, page: &mut usize, count: usize) {
    for (i, num) in [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
    ]
    .iter()
    .enumerate()
    .take(count)
    {
        if key(ctx, *num) {
            *page = i;
        }
    }
}

pub fn metrics(ui: &mut Ui, t: Palette, items: &[(&str, String, &str)]) {
    pulse_ui::card_row(ui, t, items.len(), |cols| {
        for (col, &(name, ref value, detail)) in cols.iter_mut().zip(items) {
            col.scope(|ui| {
                ui.add(Label::new(small(t, name)).truncate())
                    .on_hover_text(name);
                ui.add(
                    Label::new(
                        RichText::new(value)
                            .font(pulse_ui::bold(22.))
                            .color(t.accent),
                    )
                    .truncate(),
                )
                .on_hover_text(value);
                ui.add(Label::new(small(t, detail)).truncate())
                    .on_hover_text(detail);
            });
        }
    });
}

pub fn pages(
    ui: &mut Ui,
    t: Palette,
    index: &mut usize,
    total: usize,
    size: usize,
) -> std::ops::Range<usize> {
    let last = total.saturating_sub(1) / size;
    *index = (*index).min(last);
    if last > 0 {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(*index > 0, Button::new("Previous"))
                .clicked()
            {
                *index -= 1;
            }
            ui.label(small(
                t,
                format!("Page {} of {}   ·   {total} matches", *index + 1, last + 1),
            ));
            if ui.add_enabled(*index < last, Button::new("Next")).clicked() {
                *index += 1;
            }
        });
    }
    *index * size..total.min((*index + 1) * size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_windows_unicode_without_loss_and_refuses_truncated_inputs() {
        let data: Vec<_> = "\u{feff}<Événement/>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode(&data).unwrap(), "<Événement/>");
        assert!(decode(&data[1..]).is_err());
        assert!(bounded(&data[..], 4).is_err());
    }
}
