//! What Windows leaves behind when Muelle takes one of its panels to a display
//! of another scale (#308): the region it cuts the panel with, still that of
//! the old size, and the notification center where Muelle put it.
use std::sync::Mutex;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{CreateRectRgn, DeleteObject, GetWindowRgnBox, HGDIOBJ, SetWindowRgn},
    UI::WindowsAndMessaging::{
        IsWindow, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
    },
};

/// Enlarges the region Windows gave a panel, now `size` large, to its content
/// there, `ratio` times as large: Windows works it out at the scale it opened
/// the panel at, each time its content changes. The content stands on the
/// window's foot, and the empty part above it stays cut off, for clicks to go
/// through. Returns the region set; `last` was the one before.
pub(super) fn fit(window: HWND, size: (i32, i32), ratio: f32, last: Option<RECT>) -> Option<RECT> {
    let mut cut = RECT::default();
    // SAFETY: Reads the region's bounds into a local; 0 without a region.
    let found = unsafe { GetWindowRgnBox(window, &mut cut) }.0 != 0;
    if !found || last == Some(cut) {
        return None;
    }
    let cut = scaled(cut, size, ratio);
    let id = window.0 as isize;
    // Setting it waits for the panel, up to 120 ms as it opens: not here, on
    // the Dock's own thread.
    let started = std::thread::Builder::new()
        .name("muelle-panel-region".into())
        .spawn(move || {
            // SAFETY: Fails without effect if the window is gone. Windows owns
            // the region once it is set; until then it is ours.
            unsafe {
                let region = CreateRectRgn(cut.left, cut.top, cut.right, cut.bottom);
                if SetWindowRgn(HWND(id as *mut _), Some(region), true) == 0 {
                    let _ = DeleteObject(HGDIOBJ::from(region));
                }
            }
        });
    started.is_ok().then_some(cut)
}

fn scaled(cut: RECT, size: (i32, i32), ratio: f32) -> RECT {
    // Never less than Windows shows: too much only leaves empty space.
    let height = ((cut.bottom - cut.top) as f32 * ratio.max(1.0)).ceil() as i32;
    RECT {
        left: 0,
        top: (size.1 - height).max(0),
        right: size.0,
        bottom: size.1,
    }
}

/// The notification center and its place before Muelle moved it. Windows does
/// not put it back by itself: it would open there from then on, also with
/// Win+N, at a size made for that display.
static HOME: Mutex<Option<(isize, RECT)>> = Mutex::new(None);

pub(super) fn leaving_home(window: HWND, rect: RECT) {
    let id = window.0 as isize;
    if let Ok(mut home) = HOME.lock()
        && home.is_none_or(|(known, _)| known != id)
    {
        *home = Some((id, rect));
    }
}

/// `window` was hidden: it goes home if Muelle had moved it.
pub(super) fn hidden(window: HWND) {
    if HOME
        .try_lock()
        .is_ok_and(|home| home.is_some_and(|(id, _)| id == window.0 as isize))
    {
        restore();
    }
}

pub(super) fn restore() {
    let Some((id, home)) = HOME.lock().ok().and_then(|mut home| home.take()) else {
        return;
    };
    let window = HWND(id as *mut _);
    let _dpi = super::PhysicalCoordinates::new();
    // SAFETY: Moves another process's window without waiting for it.
    let moved = unsafe {
        if !IsWindow(Some(window)).as_bool() {
            return;
        }
        SetWindowPos(
            window,
            None,
            home.left,
            home.top,
            home.right - home.left,
            home.bottom - home.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        )
    };
    if let Err(error) = moved {
        crate::log::line(&format!("panel de Windows: no se pudo devolver: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_region_grows_with_the_content() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        // Quick Settings, 384x1032 at 100% with its content 400 px high, on a
        // 150% display that leaves room for 1500 px.
        let grown = rect(0, 900, 576, 1500);
        assert_eq!(scaled(rect(0, 632, 384, 1032), (576, 1500), 1.5), grown);
        // Later Windows knows the new width, but still not the new height.
        assert_eq!(scaled(rect(0, 1100, 576, 1500), (576, 1500), 1.5), grown);
        // The notification center fills its window.
        assert_eq!(
            scaled(rect(0, 7, 360, 1032), (540, 1500), 1.5),
            rect(0, 0, 540, 1500)
        );
        // On a display of a lower scale nothing of it is lost.
        assert_eq!(
            scaled(rect(0, 511, 480, 1020), (384, 816), 0.8),
            rect(0, 307, 384, 816)
        );
    }
}
