//! Lock, sleep, log off, restart and shut down the target, through the OS's own tools so the
//! session is closed cleanly. `Ok` means the OS accepted the request, not that it finished.

use std::process::Command;

use cometdesk_clip::PowerAction;

pub fn run(action: PowerAction) -> Result<(), String> {
    #[cfg(windows)]
    if action == PowerAction::Sleep {
        return sleep();
    }
    let (program, args) = command(action);
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(all(unix, not(target_os = "macos")))]
    if matches!(action, PowerAction::Lock | PowerAction::Logoff) {
        // Some desktops start programs outside the session; `auto` is then the graphical one.
        cmd.arg(std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into()));
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // no console
    let out = cmd
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    Err(format!("{program} failed ({}): {}", out.status, why.trim()))
}

/// Called directly: `rundll32` passes no real arguments, so the machine may hibernate instead.
#[cfg(windows)]
fn sleep() -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    // The call returns only after the machine has woken up; the GUI must get its answer before.
    std::thread::spawn(move || {
        let ok = unsafe { windows_sys::Win32::System::Power::SetSuspendState(false, false, false) };
        let _ = tx.send(if ok {
            Ok(())
        } else {
            Err(format!("cannot sleep: {}", std::io::Error::last_os_error()))
        });
    });
    // A refusal comes at once; no answer means the machine is going to sleep.
    rx.recv_timeout(std::time::Duration::from_millis(300))
        .unwrap_or(Ok(()))
}

#[cfg(windows)]
fn command(action: PowerAction) -> (&'static str, &'static [&'static str]) {
    match action {
        PowerAction::Lock => ("rundll32.exe", &["user32.dll,LockWorkStation"]),
        PowerAction::Sleep => unreachable!("handled by sleep()"),
        PowerAction::Logoff => ("shutdown.exe", &["/l"]),
        PowerAction::Restart => ("shutdown.exe", &["/r", "/t", "0"]),
        PowerAction::Shutdown => ("shutdown.exe", &["/s", "/t", "0"]),
    }
}

#[cfg(target_os = "macos")]
fn command(action: PowerAction) -> (&'static str, &'static [&'static str]) {
    match action {
        // Locks when "require password after sleep or screen saver" is on, which it is by default.
        PowerAction::Lock => ("pmset", &["displaysleepnow"]),
        PowerAction::Sleep => ("pmset", &["sleepnow"]),
        PowerAction::Logoff => (
            "osascript",
            &["-e", "tell application \"System Events\" to log out"],
        ),
        PowerAction::Restart => (
            "osascript",
            &["-e", "tell application \"System Events\" to restart"],
        ),
        PowerAction::Shutdown => (
            "osascript",
            &["-e", "tell application \"System Events\" to shut down"],
        ),
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn command(action: PowerAction) -> (&'static str, &'static [&'static str]) {
    match action {
        PowerAction::Lock => ("loginctl", &["lock-session"]),
        PowerAction::Sleep => ("systemctl", &["suspend"]),
        PowerAction::Logoff => ("loginctl", &["terminate-session"]),
        PowerAction::Restart => ("systemctl", &["reboot"]),
        PowerAction::Shutdown => ("systemctl", &["poweroff"]),
    }
}
