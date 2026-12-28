//! Which 1 was pressed: that of the row above the letters or that of the number pad? The window
//! library doesn't say, and Blender's keys need to know, so Windows is asked.

use std::sync::atomic::{AtomicBool, Ordering};

static LAST_WAS_PAD: AtomicBool = AtomicBool::new(false);

/// Whether the last key pressed was a digit or the point of the number pad.
#[must_use]
pub fn last() -> bool {
    LAST_WAS_PAD.load(Ordering::Relaxed)
}

/// Looks at every message Windows sends before anything else does.
#[cfg(windows)]
pub fn watch<T: 'static>(builder: &mut winit::event_loop::EventLoopBuilder<T>) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_SYSKEYDOWN};
    use winit::platform::windows::EventLoopBuilderExtWindows;
    builder.with_msg_hook(|msg| {
        // SAFETY: winit documents the pointer as one to a valid MSG for the time of this call.
        let msg = unsafe { &*msg.cast::<MSG>() };
        if msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN {
            // VK_NUMPAD0 to VK_NUMPAD9, and VK_DECIMAL.
            LAST_WAS_PAD.store(matches!(msg.wParam, 0x60..=0x69 | 0x6e), Ordering::Relaxed);
        }
        // Everything still goes its way.
        false
    });
}

#[cfg(not(windows))]
pub fn watch<T: 'static>(_: &mut winit::event_loop::EventLoopBuilder<T>) {}
