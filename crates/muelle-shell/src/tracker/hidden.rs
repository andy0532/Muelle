//! Apps that stay open with no window on screen: closing their window hides it
//! and leaves the app in the notification area (WeChat, Discord, Steam).

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetWindow, GetWindowLongW,
            GetWindowTextLengthW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, WS_CAPTION,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        },
    },
    core::BOOL,
};

use super::{class_name, is_program, normalize_id, process_image};

/// Whether a hidden window of `app_id` means that the app is open. Windows
/// itself runs in File Explorer's program, with or without its windows.
pub(super) fn keeps_app_open(app_id: &str) -> bool {
    is_program(app_id) && !crate::launcher::is_file_explorer(app_id)
}

/// Whether the window still exists and its app hid it. One on another virtual
/// desktop is cloaked, not hidden.
pub(super) fn is_hidden(hwnd: HWND) -> bool {
    // SAFETY: Read-only queries, harmless on a destroyed handle.
    unsafe { IsWindow(Some(hwnd)).as_bool() && !IsWindowVisible(hwnd).as_bool() }
}

/// What tells an app's main window from the helper ones that most programs
/// keep hidden: a title, a title bar and no owner.
fn is_main_window(titled: bool, owned: bool, style: u32, ex_style: u32) -> bool {
    titled
        && !owned
        && style & WS_CAPTION.0 == WS_CAPTION.0
        && ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) == 0
}

fn is_hidden_main_window(hwnd: HWND) -> bool {
    // SAFETY: Read-only queries on a top-level window handle.
    is_hidden(hwnd)
        && is_app_window_class(&class_name(hwnd))
        && unsafe {
            is_main_window(
                GetWindowTextLengthW(hwnd) != 0,
                GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()),
                GetWindowLongW(hwnd, GWL_STYLE) as u32,
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
            )
        }
}

/// Whether `class` can be an app's own window: message-only, tray, hook,
/// input method and notification helper windows are never the main window,
/// even when they carry a title and a caption style.
fn is_app_window_class(class: &str) -> bool {
    let class = class.to_ascii_lowercase();
    class != "ime"
        && class != "msctfime ui"
        && !(class.contains("messagewindow")
            || class.contains("tray")
            || class.contains("hook")
            || class.contains("notify"))
}

fn search_hidden_main_windows(app_id: &str, first_only: bool) -> Vec<isize> {
    struct Search<'a> {
        app_id: &'a str,
        first_only: bool,
        windows: Vec<isize>,
    }
    unsafe extern "system" fn look(hwnd: HWND, search: LPARAM) -> BOOL {
        // SAFETY: Points to the `Search` below, alive for the whole call.
        let search = unsafe { &mut *(search.0 as *mut Search<'_>) };
        if is_hidden_main_window(hwnd) {
            let mut pid = 0u32;
            // SAFETY: Writes the process id of the window.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if process_image(pid).is_some_and(|image| normalize_id(&image) == search.app_id) {
                search.windows.push(hwnd.0 as isize);
                if search.first_only {
                    return false.into();
                }
            }
        }
        true.into()
    }
    if !keeps_app_open(app_id) {
        return Vec::new();
    }
    let mut search = Search {
        app_id,
        first_only,
        windows: Vec::new(),
    };
    // SAFETY: `search` outlives the synchronous enumeration. Stopping it early
    // is reported as an error, which says nothing here.
    unsafe {
        let _ = EnumWindows(Some(look), LPARAM(&raw mut search as isize));
    }
    search.windows
}

/// The app's main windows that are hidden, also when the app was already in
/// the notification area before Muelle started. They still belong to the
/// running app: its menu can ask them to close or end their processes.
#[must_use]
pub fn hidden_main_windows(app_id: &str) -> Vec<isize> {
    search_hidden_main_windows(app_id, false)
}

/// Whether the program `app_id` (see [`normalize_id`]) is open with its main
/// window hidden, also when it was already so before Muelle started.
///
/// It looks at every window and at the program of the likely ones: for when an
/// app is opened, never for the dock's thread.
#[must_use]
pub fn has_hidden_main_window(app_id: &str) -> bool {
    !search_hidden_main_windows(app_id, true).is_empty()
}

/// Arguments that ask a program whose main window is hidden in the
/// notification area to bring that window back, as its own taskbar or Start
/// menu shortcut does. `None` when the program is not known to need any.
///
/// Showing the hidden window from outside with `ShowWindow` is not enough:
/// the program keeps believing it is hidden (WeChat paints a blank window and
/// ignores the close button), so the program itself has to be asked.
#[must_use]
pub fn tray_reopen_arguments(app_id: &str) -> Option<&'static str> {
    let name = std::path::Path::new(app_id).file_name()?.to_str()?;
    // WeChat 4.x (Weixin.exe) handles a plain launch, and `--scene=desktop`
    // (its desktop shortcut), as a new instance when its window is hidden to
    // the tray. The scenes of its taskbar and Start menu shortcuts restore the
    // running instance's window instead. Verified on Weixin 4.2.1.
    name.eq_ignore_ascii_case("weixin.exe")
        .then_some("--scene=taskbarpins")
}

#[cfg(test)]
mod tests {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_POPUP,
        },
        core::w,
    };

    use super::*;

    #[test]
    fn only_titled_unowned_windows_with_a_title_bar_are_main_windows() {
        let framed = WS_OVERLAPPEDWINDOW.0;
        assert!(is_main_window(true, false, framed, 0));
        assert!(!is_main_window(false, false, framed, 0));
        assert!(!is_main_window(true, true, framed, 0));
        assert!(!is_main_window(true, false, WS_POPUP.0, 0));
        assert!(!is_main_window(true, false, framed, WS_EX_TOOLWINDOW.0));
        assert!(!is_main_window(true, false, framed, WS_EX_NOACTIVATE.0));
    }

    #[test]
    fn file_explorer_and_packaged_apps_never_count_as_hidden() {
        let explorer = format!(
            "{}\\explorer.exe",
            std::env::var("WINDIR").unwrap_or_default().to_lowercase()
        );
        assert!(!keeps_app_open(&explorer));
        assert!(!keeps_app_open("shell:AppsFolder\\App_1!App"));
        assert!(keeps_app_open("c:\\apps\\weixin.exe"));
    }

    #[test]
    fn message_tray_and_hook_windows_are_not_app_windows() {
        assert!(is_app_window_class("Qt51514QWindowIcon"));
        assert!(is_app_window_class("Static"));
        assert!(!is_app_window_class("Qt51514WxTrayIconMessageWindowClass"));
        assert!(!is_app_window_class("Chrome_SystemMessageWindow"));
        assert!(!is_app_window_class("iFLY_notify_window"));
        assert!(!is_app_window_class("GDI+ Hook Window Class"));
        assert!(!is_app_window_class("MSCTFIME UI"));
        assert!(!is_app_window_class("IME"));
    }

    #[test]
    fn weixin_is_asked_for_its_window_with_its_taskbar_scene() {
        assert_eq!(
            tray_reopen_arguments(r"c:\program files\tencent\weixin\weixin.exe"),
            Some("--scene=taskbarpins")
        );
        assert_eq!(
            tray_reopen_arguments(r"d:\apps\Weixin.EXE"),
            Some("--scene=taskbarpins")
        );
        assert_eq!(tray_reopen_arguments(r"c:\apps\discord.exe"), None);
        assert_eq!(tray_reopen_arguments(r"c:\apps\wechat.exe"), None);
    }

    #[test]
    fn a_hidden_window_is_found_until_it_is_destroyed() -> windows::core::Result<()> {
        let this = normalize_id(
            &std::env::current_exe()
                .unwrap_or_default()
                .to_string_lossy(),
        );
        // SAFETY: A window of this test, never shown, destroyed below.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("Static"),
                w!("Muelle hidden window test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                100,
                100,
                None,
                None,
                None,
                None,
            )?
        };
        let (hidden, found) = (is_hidden(window), has_hidden_main_window(&this));
        let listed = hidden_main_windows(&this);
        // SAFETY: The window made above, on its own thread.
        unsafe { DestroyWindow(window)? };
        assert!(hidden && found);
        assert!(listed.contains(&(window.0 as isize)), "listed: {listed:?}");
        assert!(!is_hidden(window));
        assert!(!hidden_main_windows(&this).contains(&(window.0 as isize)));
        Ok(())
    }
}
