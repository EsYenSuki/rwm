# Safety Directive — Urgent (2026-12-28)

**EFFECTIVE IMMEDIATELY** — relay to all workers and future sessions.

## Rule

**Never kill, restart, log out, signal, connect tests to, or otherwise disturb the user's running X session on tty1, its X server, WM, Picom, clients, display manager or VT.**

### Forbidden Actions
- No broad `pkill`/`killall` / `kill -9` against process names that could match user processes
- No session/seat termination
- No VT switches away from tty1
- No removal of existing display sockets or locks (except `/tmp/.X11-unix/` entries for displays I created)
- No `systemctl`, `loginctl`, `logind`, `seatctl` commands

### Allowed Actions
- Use only isolated test displays created by this session (`:100`, `:101` — Xvfb instances)
- Cleanup only exact child processes I started whose identity and isolation I reverified
- Use `DISPLAY=:100` or `DISPLAY=:101` for all test work — never `DISPLAY=:0` or `DISPLAY=:1`
- Kill PIDs that I confirmed are my own test processes (Xvfb, rwm test binaries)
- Leave everything else alone — if uncertain, leave processes alone and report

### Verification
- Before any kill/signal: verify process PID, verify `cmdline` matches expected binary, verify `DISPLAY` env matches test display
- If uncertain about any process belonging to user session: do NOT touch it, report instead

## Rule 2 — Terminal Safety (2026-12-28)

**Never launch Kitty for tests, even on a private display.** It can forward windows to the user's active tty1 session.

### Required Actions
- Relay this to all workers and future sessions immediately
- Persist in `.agents/SAFETY_DIRECTIVE.md` and check all harnesses, autostart, terminal wrappers and keybindings before use
- Avoid any shortcut or command that could invoke Kitty
- Never interact with or terminate an existing Kitty process

### Allowed Terminal Alternative
- If a terminal is needed, use a **fresh standalone Alacritty process** ONLY on the verified private display (`:101`/`:102`) with an isolated environment (no inherited session IPC, no Wayland socket)
- If Alacritty is unavailable, skip terminal-specific tests safely

## Incident Note — Test Quarantine (2026-12-28)

**File:** `tests/g3-client.py`, `tests/harness-g3.sh`  
**Reason:** Unsafe broad signaling and cleanup patterns detected.  
**Results from prior run (32/32 PASS): UNTRUSTED.** The test harness contained mechanisms (xdotool key injection, XKillClient, broad kill, fuzzy pgrep, SIGUSR1 to unverified PID) that could affect any display or process regardless of intent. Those results cannot be trusted as evidence of correctness.

**Actions:**

1. **tests/g3-client.py** — Entire file replaced with minimal stub (no imports beyond sys, no X11, no subprocess, no execution path). Unconditional exit 77.

2. **tests/harness-g3.sh** — Entire file replaced with minimal stub. Unsafe `kill $(cat /tmp/rwm_test_pid)` removed. Unconditional exit 77.

3. **G3_EVIDENCE.md item 29** — Marked UNTRUSTED / QUARANTINED. Prior 32/32 PASS results discarded.

**Status: Full redesign required before any re-test. No safe re-enable path exists with current test architecture.**

**MD5 hashes (pre-quarantine v1, after first guard):**
- `tests/g3-client.py` (first guard): `918cc96404f6c4ff76a727907a88c8bd` (original before any edit)
- `tests/harness-g3.sh` (first guard): `ad744d73ef19a7bbf458907aaefae8c9` (original before any edit)
