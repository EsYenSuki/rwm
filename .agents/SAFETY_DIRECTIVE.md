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
