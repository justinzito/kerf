//! macOS only: center the window's close / minimize / zoom buttons in
//! Kerf's 44 pt top bar, the way Electron's `trafficLightPosition` does.
//! AppKit puts them in a 28 pt title bar and re-lays them out on resize,
//! full screen and focus changes, so this runs every frame and only
//! touches the frames when they've drifted.

use objc2_app_kit::{NSView, NSWindowButton, NSWindowStyleMask};
use objc2_foundation::NSPoint;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Gap between button origins (AppKit's own spacing).
const SPACING: f64 = 20.0;

pub fn place_traffic_lights(frame: &eframe::Frame, bar_height: f64, left: f64) {
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    // SAFETY: the AppKit handle's view lives as long as the window, and
    // eframe calls us on the main thread.
    let view: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else { return };
    // In full screen the buttons live in a separate title bar window.
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return;
    }
    let buttons: Vec<_> = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton]
        .into_iter()
        .filter_map(|b| window.standardWindowButton(b))
        .collect();
    let Some(first) = buttons.first() else { return };
    // Button -> title bar view -> title bar container (spans the window top).
    let Some(container) = (unsafe { first.superview() }).and_then(|t| unsafe { t.superview() }) else { return };
    let win_h = window.frame().size.height;
    let mut c = container.frame();
    if (c.size.height - bar_height).abs() > 0.5 || (c.origin.y - (win_h - bar_height)).abs() > 0.5 {
        c.size.height = bar_height;
        c.origin.y = win_h - bar_height;
        container.setFrame(c);
    }
    for (i, b) in buttons.iter().enumerate() {
        let f = b.frame();
        let want = NSPoint::new(left + i as f64 * SPACING, ((bar_height - f.size.height) / 2.0).round());
        if (f.origin.x - want.x).abs() > 0.5 || (f.origin.y - want.y).abs() > 0.5 {
            b.setFrameOrigin(want);
        }
    }
}

/// Keep macOS from napping Kerf in the background (App Nap), which slows its
/// timers: `kerf send` and the live files need answering while the window is
/// covered. The activity lasts for the life of the app. Idle system sleep is
/// still allowed.
pub fn stay_awake() {
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
    let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
        &NSString::from_str("Answering kerf send while in the background"),
    );
    std::mem::forget(token);
}
