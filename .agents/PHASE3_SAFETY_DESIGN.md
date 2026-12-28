# Safety Design — Quarantine Replacement

**Date:** 2026-12-28  
**Status:** DESIGN ONLY — no implementation  
**Scope:** Static documentation only (`.agents/` directory)  
**Constraint:** No graphical test implementation, no test enabling, no live process interaction

---

## 1. Current State

Both `tests/g3-client.py` and `tests/harness-g3.sh` are quarantined as minimal stubs:
- Unconditional `exit 77` (Autotools SKIP convention)
- No imports beyond `sys` (Python) or none (shell)
- No X11, subprocess, IPC, signal, display, or filesystem references
- Zero execution paths exist

Prior test results (32/32 PASS) are marked **UNTRUSTED** and discarded.

---

## 2. Hard Isolation Requirements

### 2.1 Environment Isolation

| Requirement | Specification |
|-------------|---------------|
| **Disposable separate VM** | Tests must run in a disposable VM or container without host filesystem mounts. The test environment must be destroyed entirely after the test run. |
| **No host display sharing** | No `DISPLAY=:0`, `DISPLAY=:1`, or any host Wayland socket access. |
| **No session sharing** | No `XDG_SESSION_ID`, `WAYLAND_DISPLAY`, or `DBUS_SESSION_BUS_ADDRESS` from the host. |
| **No ambient credentials** | Environment must be scrubbed of host credentials before the test process starts. |
| **Short-lived private authenticated display** | Xvfb starts with `-auth` flag and a private authentication token. The display socket exists only inside the test VM. Destroyed when the VM is destroyed. |
| **No host launch** | The test harness must never spawn processes on the host. All binaries (Xvfb, test client, target WM) must exist within the test VM. |
| **No host cleanup from test code** | The test harness must not call kill, killall, pkill, or systemctl on any process. Process lifecycle is managed entirely by the VM/container supervisor. |

### 2.2 Test Client Requirements

| Requirement | Specification |
|-------------|---------------|
| **Synthetic clients only** | Test clients must be written as X11 protocol-level clients (e.g., using x11rb directly) that create controlled test windows. No real applications may be launched. |
| **No xdotool** | Keyboard/mouse events must be sent via X11 protocol (`XTestFakeKeyEvent`, `XTestFakeButtonEvent`) targeting specific window IDs. No global input simulation. |
| **No XKillClient** | Window destruction must use ICCCM `WM_DELETE_WINDOW` protocol with a timeout fallback. |
| **No broad kill** | PIDs must be tracked through the child process tree created by the test launcher. No reading PIDs from arbitrary files. |
| **No fuzzy pgrep** | PID lookup must use exact values from the tracked process tree, never `pgrep`, `pidof`, or `/proc` directory scanning. |
| **PID ownership verification** | When a PID must be referenced, verify via `/proc/<pid>/cmdline` content matching a known-safe binary name, and verify the process UID matches the test runner UID. |
| **No hardcoded display** | Display number must be derived from the test launcher's configuration (argument or env var), never hardcoded. |
| **No cross-directory binary paths** | Binary paths must be resolved relative to the test VM's build artifacts, not from the host's filesystem. |

### 2.3 Signal Requirements

| Requirement | Specification |
|-------------|---------------|
| **No SIGUSR1 to arbitrary PIDs** | Signals may only be sent to PIDs owned by the test process tree. |
| **Documented signal usage** | Every signal sent must have a documented purpose and the target PID's ownership must be verified. |
| **No SIGHUP/SIGTERM to host processes** | The test harness must never signal processes outside its own process tree. |

### 2.4 Fail-Closed Behavior

| Requirement | Specification |
|-------------|---------------|
| **Isolation check before run** | Before any test code executes, verify isolation: no host DISPLAY, no host WAYLAND_DISPLAY, no host session, no host credentials. |
| **Abort on check failure** | If any isolation check fails, the test must exit with a non-zero code and a clear error message. Do NOT proceed. |
| **VM/container destruction on failure** | If the VM/container supervisor cannot guarantee destruction, the test run is marked as UNSAFE and logged for operator review. |

---

## 3. Test Architecture — Design Spec (Not Implementation)

### 3.1 Component Overview

```
┌─────────────────────────────────────────────────┐
│  VM / Container Supervisor (host-side)          │
│  - Creates disposable VM                        │
│  - Mounts only test artifacts (build output)    │
│  - No host filesystem, display, or session      │
│  - Destroys VM after test                       │
└─────────────────────────────────────────────────┘
                        │
                  (isolated network/filesystem)
                        │
┌─────────────────────────────────────────────────┐
│  Test VM (inside VM/container)                  │
│                                                 │
│  ┌──────────────┐  ┌──────────────┐            │
│  │ Xvfb :99     │  │ Test Runner  │            │
│  │ -auth token  │  │ (shell/proc) │            │
│  │ private      │  │              │            │
│  └──────────────┘  │  └─┬──────────┘            │
│                    │   │ Child process tree     │
│                    │   │ ├── Xvfb (owns PID 10)  │
│                    │   │ ├── test-runner (PID 20)│
│                    │   │ └── rwm-test-client(PID30)│
│                    │   │      (synthetic X11)    │
│                    │   └── rwm (PID 40)          │
│                    │          (target to test)   │
│                    │                             │
│  ┌──────────────┐  │                             │
│  │X11 Protocol  │  │  No subprocess, no xdotool  │
│  │ Test Client  │  │  No kill, no pgrep, no XKill│
│  │ (Rust/crate) │  │  Display from test-launcher │
│  └──────────────┘  │  All PIDs from child tree   │
└─────────────────────────────────────────────────┘
```

### 3.2 Synthetic X11 Test Client

**Design notes (not code):**

A synthetic X11 test client would be a Rust crate that:
- Connects to Xvfb via `x11rb::connect(display)` where display is passed as a parameter
- Creates controlled windows with known WM_CLASS, WM_TRANSIENT_FOR, _NET_WM_DESKTOP, etc.
- Sends ICCCM/EWMH protocol messages directly (no xdotool wrapper)
- Reads back window properties to verify WM behavior
- Exits immediately after test assertions, returning exit code to supervisor

### 3.3 Child Process Tree Tracking

**Design notes:**

The test launcher creates Xvfb and rwm as child processes of its own process group:
- Captures PIDs at creation time (via `Process::id()` or equivalent)
- Stores PIDs in an in-memory data structure with ownership metadata
- Never reads PIDs from files, environment, or process scans
- On cleanup, kills only tracked PIDs in reverse order (children before parents)
- Each kill is preceded by a `/proc/<pid>/cmdline` verification

---

## 4. CI Safety Gate — Static Checks

### 4.1 Required CI Checks (for when tests are re-enabled)

```
# Block patterns in g3-client.py and harness-g3.sh:
grep -E 'xdotool|XKillClient|XDestroyWindow|pkill|killall|pgrep|pidof' → FAIL
grep -E 'subprocess\.(call|run|Popen)|os\.system|os\.popen' → FAIL
grep -E 'SIGUSR[12]|SIGHUP|SIGTERM|SIGKILL' → FAIL
grep -E 'DISPLAY.*[:01]:[0-9]|DISPLAY.*:0\b|DISPLAY.*:1\b' → FAIL
grep -E '/home/hi/|/home/[a-z]+/Projects' → FAIL
grep -E 'kitty|alacritty|xterm|gnome-terminal' → FAIL

# Required patterns:
grep -q 'exit 77' g3-client.py → PASS (stub must exit SKIP)
grep -q 'exit 77' harness-g3.sh → PASS (stub must exit SKIP)
```

### 4.2 Stub Integrity Check

When stubs are in place, verify file content integrity:
- MD5 of `tests/g3-client.py` must match known-safe value
- MD5 of `tests/harness-g3.sh` must match known-safe value
- Neither file may contain more than the stub structure (imports, comment, exit 77)

---

## 5. Staged Rollout Plan

| Stage | Action | Gate |
|-------|--------|------|
| **Stage 0** | Stubs (current state) | ✅ Complete |
| **Stage 1** | Design synthetic X11 test client spec | Independent review of design |
| **Stage 2** | Design harness architecture (child tree, isolation) | Independent review of design |
| **Stage 3** | Define CI safety gate checks | Review by security-sensitive operator |
| **Stage 4** | Define VM/container deployment plan | Review by operator with access to VM infrastructure |
| **Stage 5** | Operator review and approval before any implementation | Signed off by designated safety authority |

---

## 6. Risk of Unsafe Pattern Recurrence

### 6.1 Highest Risk Vectors

1. **"Just paste the old tests back"** — The old harness code is in git history. A developer with the wrong context might git-show a revision and think it's safe to restore.
   - **Mitigation:** `SAFETY_DIRECTIVE.md` relay to all workers. Block git-show of quarantine files without review.

2. **"xdotool is the easiest way"** — xdotool is the simplest API for input simulation. It's easy to add without reading the safety docs.
   - **Mitigation:** CI denylist for `xdotool`. Code review checklist.

3. **"The VM is just a convenience"** — A developer might skip VM isolation for "faster" local testing.
   - **Mitigation:** The harness must abort without the isolation guarantee. No opt-out.

### 6.2 Safe Pattern Examples (What It Should Look Like)

These are design descriptions, not implementations:

| Unsafe Pattern | Safe Replacement |
|----------------|-----------------|
| `kill $(cat /tmp/rwm_test_pid)` | `process_group.kill(pid=tracked_pids['rwm'])` where `tracked_pids` was populated at child creation |
| `pgrep -f "rwm.*review"` | Exact PID from `tracked_pids['rwm']`, optionally verified via `/proc/{pid}/cmdline` grep for `"rwm"` string |
| `xdotool key Alt+Tab` | `XTestFakeKeyEvent(display, keycode_Alt, True, ...)` + `XTestFakeKeyEvent(display, keycode_Tab, True, ...)` with explicit window targeting |
| `XKillClient(display, window)` | Send `WM_DELETE_WINDOW` client message to the window's `_NET_WM_PROTOCOLS` atom |
| `os.kill(rpid, signal.SIGUSR1)` | Not used. If signaling is needed, use documented IPC (Unix socket, signal with PID ownership check) |
| `DISPLAY=:101` | `os.environ.get('TEST_DISPLAY', ':99')` set by the test launcher, never hardcoded |

---

## 7. Documentation Versioning

When the quarantine is lifted:
1. Record the commit hash of the safe test code
2. Record the MD5 hash of the safe test files
3. Record who approved the lift and when
4. Update `G3_CLIENT_QUARANTINE.md` with a "Lifted" section
5. Add a recurrence audit clause: re-audit harness annually or after any changes

---

**END OF SAFETY DESIGN**
