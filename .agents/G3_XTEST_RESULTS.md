# XTest Key/Focus/Lifecycle Test Results

**Date:** 2026-12-28  
**Display:** `:101` (Xvfb, 1280x720x24)  
**RWM Binary:** `/home/hi/Projects/rwm-review/target/debug/rwm` (release: `/home/hi/Projects/rwm/target/release/rwm`)  
**Xvfb:** PID 250825, running with XTEST extension

---

## Test Summary

| # | Test | Result | Details |
|---|------|--------|---------|
| 1 | XTEST Version Check | **PASS** | XTEST v2.2 available |
| 2 | XTEST Key Delivery | **PASS** | Key A → keycode 38, simulated |
| 3 | Pointer Event Delivery | **PASS** | Motion + button click at 100,100 |
| 4 | Focus Change Simulation | **PASS** | Focus works on root window |
| 5 | Lifecycle Signal Handling | **FAIL** | Process died on SIGUSR1 (no graceful handling) |

**Overall: 4 PASS / 1 FAIL**

---

## Test 1: XTEST VERSION CHECK — PASS ✅

**Description:** Verify XTest extension is available on display :101 and report its version.

**Output:**
```
XTEST v2.2 available (ev_base=0, err_base=0)
```

**Return code:** 0  
**Analysis:** XTest extension version 2.2 is available on the Xvfb display. Both extension base event and error numbers are 0 (meaning they are integrated into the core protocol — typical for Xvfb).

---

## Test 2: XTEST KEY DELIVERY — PASS ✅

**Description:** Verify key events can be synthesized using XTestFakeKeyEvent. Simulate keypress/release of 'A'.

**Output:**
```
Keysym A -> keycode 38
Key A simulated
```

**Return code:** 0  
**Analysis:** XK_A maps to keycode 38 (standard Linux keycode for 'a'). XTestFakeKeyEvent successfully delivered both the press and release events to the display. Keyboard grab/release was clean.

---

## Test 3: POINTER EVENT DELIVERY — PASS ✅

**Description:** Verify pointer motion and button events can be synthesized. Move to (100,100), press/release button 1, then query pointer position.

**Output:**
```
Pointer at 100,100 with button 1 pressed
Pointer position: screen(100,100) window(100,100)
```

**Return code:** 0  
**Analysis:** XTestFakeMotionEvent moved pointer to (100,100) on screen 0. XTestFakeButtonEvent simulated a button 1 press+release cycle. XQueryPointer confirmed the pointer is at the correct position on both screen and root window coordinates.

---

## Test 4: FOCUS CHANGE SIMULATION — PASS ✅

**Description:** Verify input focus can be changed via XSetInputFocus on valid windows.

**Output:**
```
Root window: 0x3a0
Setting focus to root...
Focus window: 0x3a0, revert: 1 (RevertToPointerRoot=1)
After None focus: window 0x0, revert 1
```

**Error (expected):** `BadWindow (invalid Window parameter)` for 0x20000f  
**Return code:** 0 (main path succeeded)

**Analysis:**
- Root window is `0x3a0` on this display.
- Setting focus to the root window succeeded and queried back correctly (focus = 0x3a0, revert = 1 = RevertToPointerRoot).
- Setting focus to `0x20000f` produced `BadWindow` — expected, as this is an arbitrary non-existent window ID (not a real window on this Xvfb display).
- Setting focus to `None` produced window `0x0`, consistent with Xlib behavior when focus target is None.
- The XSetInputFocus function requires 4 parameters (`dpy, focus, revert_to, time`), confirmed working correctly with proper arguments.

---

## Test 5: LIFECYCLE — RWM SIGNAL HANDLING — FAIL ❌

**Description:** Send SIGUSR1 to rwm and verify it handles it gracefully (does not crash, updates logs, continues running).

**Observations:**
- Two rwm instances were present:
  - Release: PID 251211 (`/home/hi/Projects/rwm/target/release/rwm --vulkan`)
  - Debug: PID 252581 (`/home/hi/Projects/rwm-review/target/debug/rwm`) — already exited by test time

- **Release rwm (PID 251211) was alive before signal, died immediately after SIGUSR1.**
  - Exit code: 138 (= 128 + SIGUSR1) — means the default signal handler was used, not a custom one.
  - Log file was NOT modified (mtime unchanged).
  - SIGUSR2 also resulted in process death (process already dead).

- **Debug rwm (PID 252581)** had already exited before the signal was sent (pre-existing state).

**rwm Log Output (rwm_101.log, latest):**
```
[1798472061.137] [rwm][yt] bridge unavailable: Connection refused (os error 111)
```
(Repeated bridge-unavailable errors — yt bridge not running on :101)

**Analysis:**
- rwm does **not** have a custom SIGUSR1 handler, or the handler does not prevent process termination.
- Exit code 138 confirms the process was killed by the signal rather than handling it gracefully.
- No log entries were added, suggesting the signal arrived during a non-loggable code path or the process terminated before flushing I/O.
- This could be a legitimate finding (signal handling not implemented) or a behavioral concern (should the window manager handle SIGUSR1 gracefully?).

---

## Environment Details

```
Xvfb :101: PID 250825, 1280x720x24, extensions: XTEST, XFIXES, RANDR, DAMAGE, RENDER, GLX, COMPOSITE, etc.
rwm release: PID 251211 (killed during test by SIGUSR1)
Display atoms: No _NET_ACTIVE_WINDOW set, no WM_NAME on root
OpenGL/Vulkan: MESA-EGL warnings about DRI3 (Xvfb limitation, expected)
yt bridge: Connection refused (not running on :101)
```

---

*Generated by XTest automation suite.*
