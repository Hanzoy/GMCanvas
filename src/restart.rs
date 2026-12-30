use eframe::egui;
use std::{
    env, fs, io,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{self, Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, IsIconic, IsWindowVisible, SetForegroundWindow, SetWindowPos,
        ShowWindow, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE,
    },
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

fn request_path() -> io::Result<PathBuf> {
    Ok(env::current_exe()?.with_file_name(format!("gmcanvas-restart-{}", process::id())))
}

pub(crate) struct Restart {
    request: PathBuf,
    next_check: Instant,
    raise_on_show: bool,
}

impl Restart {
    pub(crate) fn new(resume: bool) -> io::Result<Self> {
        let request = request_path()?;
        // A crashed instance may have left a request for a recycled PID.
        let _ = fs::remove_file(&request);
        Ok(Self {
            request,
            next_check: Instant::now(),
            raise_on_show: resume,
        })
    }

    pub(crate) fn requested(&mut self, ctx: &egui::Context, frame: &eframe::Frame) -> bool {
        if self.raise_on_show {
            self.raise_window(ctx, frame);
        }
        let now = Instant::now();
        if now < self.next_check && !ctx.input(|i| i.viewport().close_requested()) {
            ctx.request_repaint_after(self.next_check - now);
            return false;
        }
        let interval = Duration::from_secs(1);
        self.next_check = now + interval;
        ctx.request_repaint_after(interval);
        self.request.is_file()
    }

    fn raise_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Ok(RawWindowHandle::Win32(window)) = frame.window_handle().map(|h| h.as_raw()) else {
            self.raise_on_show = false;
            return;
        };
        let hwnd = window.hwnd.get() as _;
        // eframe keeps the native window hidden until the first frame is painted.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            ctx.request_repaint();
            return;
        }
        self.raise_on_show = false;
        // Raise once in the normal window band. Windows decides whether the
        // replacement may also take keyboard focus.
        let focused = unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0, flags);
            SetForegroundWindow(hwnd) != 0
        };
        crate::diagnostics::event(format_args!("restart foreground={focused}"));
    }
}

pub(crate) fn resume_if_requested() -> io::Result<()> {
    let request = request_path()?;
    if !request.is_file() {
        return Ok(());
    }
    // The app owns the handoff. No process in the agent's job waits for its host.
    crate::diagnostics::event("restart spawning replacement");
    let child = Command::new(request.with_file_name("gmcanvas.exe"))
        .arg("--resume")
        .arg(format!("--previous-pid={}", process::id()))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Pass foreground permission only to the replacement, if we still have it.
    unsafe { AllowSetForegroundWindow(child.id()) };
    crate::diagnostics::event(format_args!("restart spawned child_pid={}", child.id()));
    let _ = fs::remove_file(request);
    Ok(())
}

// Only remove the previous image after the replacement has opened its window.
pub(crate) fn remove_previous_image() {
    let previous = env::args_os().find_map(|arg| {
        arg.to_str()?
            .strip_prefix("--previous-pid=")?
            .parse::<u32>()
            .ok()
    });
    if let (Some(pid), Ok(exe)) = (previous, env::current_exe()) {
        crate::diagnostics::event(format_args!("restart resumed previous_pid={pid}"));
        let _ = fs::remove_file(exe.with_file_name(format!("gmcanvas-running-{pid}.exe")));
    }
}
