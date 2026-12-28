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
**Reason:** Unsafe broad signaling and cleanup patterns detected in test harnesses.  
**Actions:**

1. **tests/g3-client.py** — Added unconditional fail-closed guard. Test exits with code 77 (QUARANTINED) before any X11 connection when `RWM_G3_OWNER_AUTH` is not set.
   - Unsafe patterns found: `xdotool` key injection (broad key simulation), `XKillClient` (force-kills client at X server level, can break Xlib connection), `proc.terminate()` (kills rwm without PID ownership verification), hardcoded display `:101`, hardcoded binary path `/home/hi/Projects/rwm-review/target/release/rwm` (cross-directory).

2. **tests/harness-g3.sh** — Added unconditional fail-closed guard. Harness exits with code 77 before any execution when `RWM_G3_OWNER_AUTH` is not set.
   - Unsafe patterns found: `kill $(cat /tmp/rwm_test_pid)` — broad kill of arbitrary PID from file without ownership verification; embedded Python using `pgrep -f "rwm.*review"` (fuzzy PID match, can target wrong process); `os.kill(rpid, signal.SIGUSR1)` (sends signal without verifying process identity).

3. **G3_EVIDENCE.md item 29** — Changed status from "✅ 32/32 PASS" to "🔒 QUARANTINED" (formerly passing tests, now disabled pending verified ownership).

**Re-enable requirements:** Fresh private authenticated Xvfb server ownership, exact child PID handles verified, and safe isolated environment confirmed. The operator must independently verify display ownership and PID ownership before any re-enablement.

**MD5 hashes (pre-quarantine):**
- `tests/g3-client.py`: `918cc96404f6c4ff76a727907a88c8bd`
- `tests/harness-g3.sh`: `ad744d73ef19a7bbf458907aaefae8c9`
