//! Bounded file I/O and system tool execution for the existing event collector.
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
};

const LIMIT: usize = 24 * 1024 * 1024;

fn bounded(source: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "Input exceeds {} KiB. Choose a shorter report.",
        limit / 1024
    );
    Ok(bytes)
}

pub fn decode(bytes: &[u8]) -> Result<String> {
    let le = bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0);
    if le || bytes.starts_with(&[0xfe, 0xff]) || bytes.first() == Some(&0) {
        let (pairs, rest) = bytes.as_chunks::<2>();
        ensure!(rest.is_empty(), "Truncated UTF-16 text");
        let words: Vec<_> = pairs
            .iter()
            .copied()
            .map(if le {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            })
            .collect();
        return Ok(String::from_utf16(&words)?
            .trim_start_matches('\u{feff}')
            .to_owned());
    }
    Ok(std::str::from_utf8(bytes)
        .context("Use UTF-8 or UTF-16 text")?
        .trim_start_matches('\u{feff}')
        .to_owned())
}

pub fn read(path: &Path) -> Result<String> {
    let file =
        File::open(path).context("Cannot open this report. Check the location and permissions.")?;
    ensure!(file.metadata()?.is_file(), "Choose a regular report file.");
    decode(&bounded(file, LIMIT)?)
}

pub fn save(path: &Path, extension: &str, bytes: &[u8], replace: bool) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension)),
        "Choose a .{extension} filename."
    );
    ensure!(
        bytes.len() <= LIMIT,
        "The export would exceed 24 MiB; nothing was written."
    );
    let mut pending =
        tempfile::NamedTempFile::new_in(path.parent().context("No destination folder")?)?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    if replace {
        pending.persist(path)
    } else {
        pending.persist_noclobber(path)
    }
    .map_err(|e| e.error)
    .context("Cannot save here. Check permissions or choose a different filename.")?;
    Ok(())
}

pub struct Work {
    started: Instant,
    phase: Mutex<String>,
    stopped: AtomicBool,
}

impl Default for Work {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            phase: Mutex::new("Starting power checks…".into()),
            stopped: AtomicBool::new(false),
        }
    }
}

impl Work {
    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    pub fn phase(&self) -> String {
        format!(
            "{}   ·   {} s",
            self.phase.lock().unwrap(),
            self.started.elapsed().as_secs()
        )
    }

    pub fn step(&self, label: &str) -> Result<()> {
        ensure!(!self.cancelled(), "Scan cancelled.");
        ensure!(
            self.started.elapsed().as_secs() < 135,
            "Collection timed out: {label}"
        );
        *self.phase.lock().unwrap() = label.to_owned();
        Ok(())
    }

    pub fn command(
        &self,
        tool: &'static str,
        args: &[&'static str],
        folder: Option<&Path>,
        seconds: u64,
    ) -> Result<Vec<u8>> {
        ensure!(!self.cancelled(), "Scan cancelled.");
        let mut buffer = [0u16; 32768];
        let count =
            unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        ensure!(
            (1..buffer.len()).contains(&count),
            "Cannot locate Windows system tools."
        );
        let system = PathBuf::from(OsString::from_wide(&buffer[..count]));
        let mut child = Command::new(system.join(tool))
            .args(args)
            .current_dir(folder.unwrap_or(&system))
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Cannot start {tool}. Check Windows application policy."))?;
        let out = child.stdout.take().context("Missing output pipe")?;
        let err = child.stderr.take().context("Missing error pipe")?;
        let output = thread::spawn(move || bounded(out, LIMIT));
        let errors = thread::spawn(move || bounded(err, 65536));
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) if self.cancelled() => break Err(anyhow!("Scan cancelled.")),
                Ok(None) if start.elapsed().as_secs() < seconds => {
                    thread::sleep(Duration::from_millis(50))
                }
                Ok(None) => break Err(anyhow!("{tool} timed out. Try opening a saved report.")),
                Err(e) => break Err(e.into()),
            }
        };
        if status.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let out = output
            .join()
            .map_err(|_| anyhow!("Cannot read tool output"))??;
        let err = errors
            .join()
            .map_err(|_| anyhow!("Cannot read tool errors"))??;
        let status = status?;
        if !status.success() {
            let detail: String = decode(&err)
                .unwrap_or_default()
                .trim()
                .chars()
                .take(360)
                .collect();
            bail!("{tool} returned {status}. {detail}");
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_windows_output_must_be_complete() {
        let bytes: Vec<_> = "<Events/>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(
            decode(&bounded(&bytes[..], bytes.len()).unwrap()).unwrap(),
            "<Events/>"
        );
        assert!(bounded(&bytes[..], bytes.len() - 1).is_err());
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
    }
}
