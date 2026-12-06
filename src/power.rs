//! Power bar at the bottom of the menu and the actions behind its buttons.

use std::os::windows::process::CommandExt;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LUID, WPARAM, CloseHandle, ERROR_SUCCESS, GetLastError, SetLastError};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_PRIVILEGES_ATTRIBUTES, TOKEN_QUERY,
};
use windows::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES, SetSuspendState};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{SC_MONITORPOWER, SendMessageW, WM_SYSCOMMAND};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Lock,
    Sleep,
    SignOut,
    Restart,
    Shutdown,
}

pub const ACTIONS: [Action; 5] = [Action::Lock, Action::Sleep, Action::SignOut, Action::Restart, Action::Shutdown];

impl Action {
    pub fn label(self) -> String {
        crate::lang::t(match self {
            Action::Lock => "power.lock",
            Action::Sleep => "power.sleep",
            Action::SignOut => "power.sign_out",
            Action::Restart => "power.restart",
            Action::Shutdown => "power.shutdown",
        })
    }

    /// Closes apps and ends the session: drawn in the alert color.
    pub fn is_dangerous(self) -> bool {
        matches!(self, Action::SignOut | Action::Restart | Action::Shutdown)
    }

    /// Name used in `confirm_power`.
    pub fn from_name(name: &str) -> Option<Action> {
        Some(match name.to_ascii_lowercase().as_str() {
            "lock" => Action::Lock,
            "sleep" => Action::Sleep,
            "sign_out" => Action::SignOut,
            "restart" => Action::Restart,
            "shutdown" => Action::Shutdown,
            _ => return None,
        })
    }

    pub fn run(self, hwnd: HWND) {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let shutdown = |args: &[&str]| {
            let _ = std::process::Command::new("shutdown").args(args).creation_flags(CREATE_NO_WINDOW).spawn();
        };
        match self {
            Action::Lock => {
                let _ = unsafe { LockWorkStation() };
            }
            Action::Sleep => sleep(hwnd),
            Action::SignOut => shutdown(&["/l"]),
            Action::Restart => shutdown(&["/r", "/t", "0"]),
            Action::Shutdown => shutdown(&["/s", "/t", "0"]),
        }
    }
}

/// How Sleep can be requested on this system.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SleepPath {
    /// Classic sleep: SetSuspendState puts the machine into S1-S3.
    Suspend,
    /// Modern Standby (S0 low power idle): SetSuspendState is documented to fail there (and can
    /// hibernate instead), while switching the display off starts Modern Standby.
    DisplayOff,
}

fn sleep_path(caps: &SYSTEM_POWER_CAPABILITIES) -> SleepPath {
    if caps.AoAc { SleepPath::DisplayOff } else { SleepPath::Suspend }
}

/// Sleep: the documented call where it works, the display-off path on Modern Standby. If the
/// suspend call fails anyway (a token without SeShutdownPrivilege), the display still goes off.
fn sleep(hwnd: HWND) {
    let mut caps = SYSTEM_POWER_CAPABILITIES::default();
    let path = match unsafe { GetPwrCapabilities(&mut caps) } {
        true => sleep_path(&caps),
        false => SleepPath::Suspend,
    };
    if path == SleepPath::Suspend && suspend() {
        return;
    }
    display_off(hwnd);
}

/// SetSuspendState needs SE_SHUTDOWN_NAME, which an interactive token has but keeps disabled.
fn suspend() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let enabled = set_shutdown_privilege(token, true);
        let suspended = enabled && SetSuspendState(false, false, false);
        set_shutdown_privilege(token, false);
        let _ = CloseHandle(token);
        suspended
    }
}

/// Enables or disables SE_SHUTDOWN_NAME on `token`. AdjustTokenPrivileges reports a privilege the
/// token does not hold only through GetLastError, so that is checked before any other call.
unsafe fn set_shutdown_privilege(token: HANDLE, enabled: bool) -> bool {
    unsafe {
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid).is_err() {
            return false;
        }
        let attributes = if enabled { SE_PRIVILEGE_ENABLED } else { TOKEN_PRIVILEGES_ATTRIBUTES(0) };
        let change = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: attributes }] };
        SetLastError(ERROR_SUCCESS);
        let adjusted = AdjustTokenPrivileges(token, false, Some(&change), 0, None, None).is_ok();
        adjusted && GetLastError() == ERROR_SUCCESS
    }
}

/// Turns the display off through the window's own DefWindowProc; on Modern Standby that is what
/// enters the low-power state. Broadcasting it would queue a copy in every top-level window that
/// turns the screen off again after each wake.
fn display_off(hwnd: HWND) {
    unsafe {
        SendMessageW(hwnd, WM_SYSCOMMAND, Some(WPARAM(SC_MONITORPOWER as usize)), Some(LPARAM(2)));
    }
}

/// Buttons that ask for confirmation unless `confirm_power` says otherwise.
pub const DEFAULT_CONFIRM: [Action; 3] = [Action::SignOut, Action::Restart, Action::Shutdown];

#[derive(Default)]
pub struct PowerBar {
    /// Keyboard focus is on the bar (Tab), on this button.
    pub focused: Option<usize>,
}

impl PowerBar {
    pub fn move_focus(&mut self, delta: isize) {
        let current = self.focused.unwrap_or(0) as isize;
        self.focused = Some((current + delta).clamp(0, ACTIONS.len() as isize - 1) as usize);
    }

    /// Tab (or Shift+Tab with `reverse`) through the bar: list -> first button (last in reverse) ->
    /// ... -> list again.
    pub fn tab(&mut self, reverse: bool) {
        let last = ACTIONS.len() - 1;
        self.focused = match (self.focused, reverse) {
            (None, false) => Some(0),
            (None, true) => Some(last),
            (Some(i), false) if i < last => Some(i + 1),
            (Some(i), true) if i > 0 => Some(i - 1),
            _ => None,
        };
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_focus_clamps() {
        let mut bar = PowerBar::default();
        bar.move_focus(10);
        assert_eq!(bar.focused, Some(4));
        bar.move_focus(-10);
        assert_eq!(bar.focused, Some(0));
    }

    #[test]
    fn tab_walks_the_bar_and_returns_to_the_list() {
        let mut bar = PowerBar::default();
        let mut seen = Vec::new();
        for _ in 0..=ACTIONS.len() {
            bar.tab(false);
            seen.push(bar.focused);
        }
        assert_eq!(seen, [Some(0), Some(1), Some(2), Some(3), Some(4), None]);
        seen.clear();
        for _ in 0..=ACTIONS.len() {
            bar.tab(true);
            seen.push(bar.focused);
        }
        assert_eq!(seen, [Some(4), Some(3), Some(2), Some(1), Some(0), None]);
    }

    #[test]
    fn names_map_to_actions() {
        assert_eq!(Action::from_name("sign_out"), Some(Action::SignOut));
        assert_eq!(Action::from_name("SHUTDOWN"), Some(Action::Shutdown));
        assert_eq!(Action::from_name("signout"), None);
        for action in ACTIONS {
            assert_eq!(DEFAULT_CONFIRM.contains(&action), action.is_dangerous());
        }
    }

    #[test]
    fn modern_standby_sleeps_by_turning_the_display_off() {
        let classic = SYSTEM_POWER_CAPABILITIES { SystemS3: true, ..Default::default() };
        assert_eq!(sleep_path(&classic), SleepPath::Suspend);
        let modern = SYSTEM_POWER_CAPABILITIES { AoAc: true, ..Default::default() };
        assert_eq!(sleep_path(&modern), SleepPath::DisplayOff);
        let both = SYSTEM_POWER_CAPABILITIES { AoAc: true, SystemS3: true, ..Default::default() };
        assert_eq!(sleep_path(&both), SleepPath::DisplayOff, "Modern Standby wins over a legacy S3 entry");
    }

    /// Not a sleep test: it only proves the token can be granted the privilege SetSuspendState needs
    /// (the enable/disable pair leaves the process as it found it).
    #[test]
    fn shutdown_privilege_can_be_enabled_and_restored() {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).unwrap();
            assert!(set_shutdown_privilege(token, true), "an interactive token has SE_SHUTDOWN_NAME");
            assert!(set_shutdown_privilege(token, false));
            assert!(set_shutdown_privilege(token, true), "the privilege can be enabled again after a restore");
            let _ = set_shutdown_privilege(token, false);
            let _ = CloseHandle(token);
        }
    }
}
