use std::{
    backtrace::Backtrace,
    fmt::Display,
    fs::{self, File, OpenOptions},
    io::Write,
    panic, process,
    sync::OnceLock,
    thread,
};
use time::OffsetDateTime;

static LOG: OnceLock<File> = OnceLock::new();

pub(crate) fn init(resume: bool) {
    let Some(dir) = eframe::storage_dir("GMCanvas").map(|p| p.join("logs")) else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("gmcanvas.log");
    if path.metadata().is_ok_and(|m| m.len() >= 1024 * 1024) {
        let _ = fs::rename(&path, dir.join("gmcanvas.previous.log"));
    }
    let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = LOG.set(file);
    let build = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    event(format_args!(
        "start version={} build={build} resume={resume}",
        env!("CARGO_PKG_VERSION")
    ));

    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // Panic payloads (especially unwrap errors) can contain user data.
        let location = info
            .location()
            .map(|loc| loc.to_string())
            .unwrap_or_default();
        let thread = thread::current();
        event(format_args!(
            "panic thread={} id={:?} at {}",
            thread.name().unwrap_or("unnamed"),
            thread.id(),
            filename(&location)
        ));
        // Write the location first in case symbol resolution itself fails.
        let trace = Backtrace::force_capture().to_string();
        let mut frames = String::new();
        for line in trace.lines().take(120) {
            if let Some(path) = line.trim_start().strip_prefix("at ") {
                frames.push_str("       at ");
                frames.push_str(filename(path));
            } else {
                frames.push_str(line);
            }
            frames.push('\n');
        }
        event(format_args!(
            "backtrace id={:?}\n{}",
            thread.id(),
            frames.trim_end()
        ));
        previous(info);
    }));
}

fn filename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

pub(crate) fn event(message: impl Display) {
    if let Some(mut file) = LOG.get() {
        let now = OffsetDateTime::now_utc();
        let (h, m, s, ms) = now.to_hms_milli();
        let line = format!(
            "{}T{h:02}:{m:02}:{s:02}.{ms:03}Z pid={} {message}\n",
            now.date(),
            process::id()
        );
        let _ = file.write_all(line.as_bytes());
    }
}
