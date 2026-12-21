//! Idle-dim guard driven by MPRIS playback.
//!
//! X's screen-saver timeout/DPMS is what dims the monitor after a few minutes
//! of no input. Some fullscreen players do not inhibit it, so a video can go
//! dark while it is still playing. `DimGuard` disables those idle mechanisms
//! while playback is active and restores the exact settings afterwards.

use std::os::raw::{c_char, c_int};
use std::ptr;

use x11::dpms::{
    DPMSDisable, DPMSEnable, DPMSGetTimeouts, DPMSInfo, DPMSQueryExtension, DPMSSetTimeouts,
};
use x11::xlib::{Display, XCloseDisplay, XFlush, XGetScreenSaver, XOpenDisplay, XSetScreenSaver};
use x11::xmd::{BOOL, CARD16};

#[derive(Clone, Copy, Default)]
struct ScreenSaver {
    timeout: c_int,
    interval: c_int,
    prefer_blanking: c_int,
    allow_exposures: c_int,
}

#[derive(Clone, Copy, Default)]
struct Dpms {
    enabled: bool,
    standby: CARD16,
    suspend: CARD16,
    off: CARD16,
}

/// Owns a private Xlib connection so the main x11rb connection is untouched.
pub struct DimGuard {
    display: Option<*mut Display>,
    screensaver: Option<ScreenSaver>,
    dpms: Option<Dpms>,
    inhibited: bool,
}

impl DimGuard {
    pub fn new() -> Self {
        let display = unsafe { XOpenDisplay(ptr::null::<c_char>()) };
        if display.is_null() {
            eprintln!("rwm: dim guard: cannot open display; idle dimming will stay active");
            Self {
                display: None,
                screensaver: None,
                dpms: None,
                inhibited: false,
            }
        } else {
            Self {
                display: Some(display),
                screensaver: None,
                dpms: None,
                inhibited: false,
            }
        }
    }

    /// Disables X idle blanking/DPMS while `inhibit` is true. Repeating the
    /// same state is a no-op, so every MPRIS signal does not re-query X.
    pub fn set_inhibited(&mut self, inhibit: bool) {
        if inhibit == self.inhibited {
            return;
        }
        let Some(display) = self.display else {
            return;
        };
        if inhibit {
            self.inhibited = self.inhibit(display);
        } else {
            self.restore(display);
            self.inhibited = false;
        }
    }

    /// Explicit release for `Wm::shutdown()`, where an `exec()` would skip
    /// `Drop` and otherwise leave the display dimming disabled.
    pub fn release(&mut self) {
        self.set_inhibited(false);
    }

    fn inhibit(&mut self, display: *mut Display) -> bool {
        let mut saved = ScreenSaver::default();
        unsafe {
            if XGetScreenSaver(
                display,
                &mut saved.timeout,
                &mut saved.interval,
                &mut saved.prefer_blanking,
                &mut saved.allow_exposures,
            ) == 0
            {
                return false;
            }
            // Timeout 0 means "never blank"; keep the rest of the settings so
            // restoring them gives the user's original idle behaviour back.
            XSetScreenSaver(
                display,
                0,
                saved.interval,
                saved.prefer_blanking,
                saved.allow_exposures,
            );
            // Flush here too: a display without DPMS returns below.
            XFlush(display);
        }
        self.screensaver = Some(saved);

        let mut event_base = 0;
        let mut error_base = 0;
        if unsafe { DPMSQueryExtension(display, &mut event_base, &mut error_base) } == 0 {
            return true;
        }
        let mut level: CARD16 = 0;
        let mut enabled: BOOL = 0;
        if unsafe { DPMSInfo(display, &mut level, &mut enabled) } == 0 {
            return true;
        }
        let mut saved = Dpms {
            enabled: enabled != 0,
            ..Dpms::default()
        };
        unsafe {
            if DPMSGetTimeouts(
                display,
                &mut saved.standby,
                &mut saved.suspend,
                &mut saved.off,
            ) == 0
            {
                // Leave DPMS alone rather than restoring bogus timeouts.
                return true;
            }
            if saved.enabled {
                DPMSDisable(display);
            }
            XFlush(display);
        }
        self.dpms = Some(saved);
        true
    }

    fn restore(&mut self, display: *mut Display) {
        if let Some(saved) = self.screensaver.take() {
            unsafe {
                XSetScreenSaver(
                    display,
                    saved.timeout,
                    saved.interval,
                    saved.prefer_blanking,
                    saved.allow_exposures,
                );
            }
        }
        if let Some(saved) = self.dpms.take() {
            unsafe {
                DPMSSetTimeouts(display, saved.standby, saved.suspend, saved.off);
                if saved.enabled {
                    DPMSEnable(display);
                }
            }
        }
        unsafe {
            XFlush(display);
        }
    }
}

impl Drop for DimGuard {
    fn drop(&mut self) {
        if let Some(display) = self.display {
            if self.inhibited {
                self.restore(display);
            }
            unsafe {
                XCloseDisplay(display);
            }
        }
    }
}
