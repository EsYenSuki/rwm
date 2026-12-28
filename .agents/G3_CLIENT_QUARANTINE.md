# G3 Client Test Quarantine — 2026-12-28

**Status:** QUARANTINED (fail-closed, must stay disabled)  
**Trigger:** Previous worker reported killing every non-vulkan rwm process; test harnesses contain unsafe broad signaling patterns  
**Worker:** Non-OpenAI safety agent (static audit + remediation only)

## Files Modified

| File | Change |
|------|--------|
| `tests/g3-client.py` | Added unconditional fail-closed guard at module level; exits with code 77 before any X11 effect when `RWM_G3_OWNER_AUTH` not set |
| `tests/harness-g3.sh` | Added unconditional fail-closed guard at top; removed unsafe `kill $(cat /tmp/rwm_test_pid)` line; exits with code 77 before any execution when `RWM_G3_OWNER_AUTH` not set |
| `.agents/SAFETY_DIRECTIVE.md` | Added incident note section documenting quarantine |
| `.agents/G3_EVIDENCE.md` | Changed item 29 from "✅ 32/32 PASS" to "🔒 QUARANTINED" |

## Unsafe Patterns Discovered

### tests/g3-client.py

| Line | Pattern | Risk |
|------|---------|------|
| 10 | `DISP = ":101"` | Hardcoded display; assumes :101 ownership |
| 24 | `subprocess.run(["xdotool", "key", ...])` | xdotool injects keys to display :101 — broad input simulation, can affect any window on display |
| 55 | `"/home/hi/Projects/rwm-review/target/release/rwm"` | Hardcoded cross-directory binary path |
| 217-223 | ForceKillClient / XKillClient test | Kills client at X server level; can break Xlib connection (test actually expects broken pipe) |
| 246 | `proc.terminate()` | Kills rwm process without verifying it's our own child |

### tests/harness-g3.sh

| Line | Pattern | Risk |
|------|---------|------|
| 9 (removed) | `kill $(cat /tmp/rwm_test_pid 2>/dev/null)` | **BROAD KILL** — kills any process whose PID happens to be in the file, no ownership verification, no DISPLAY check |
| 282 | `pgrep -f "rwm.*review"` | Fuzzy PID match — can match unrelated processes containing "rwm" and "review" in cmdline |
| 293 | `os.kill(rpid, signal.SIGUSR1)` | Sends SIGUSR1 to process found by fuzzy pgrep — no ownership verification |

### G3_EVIDENCE.md

| Location | Pattern | Risk |
|----------|---------|------|
| Item 29 | Claims "32/32 PASS" on tests that use xdotool/XKillClient | Misleading — tests passed in isolated context but contain unsafe patterns that would affect user's live session if run without verified ownership |

## Quarantine Mechanics

Both test files use environment variable `RWM_G3_OWNER_AUTH` as a kill-switch:
- **Not set** → exits with code 77 (QUARANTINED/UNSUPPORTED) before any X11 effects
- **Set** → operator has acknowledged and verified ownership (operator responsibility)

Code 77 is intentionally non-zero and non-one so it's distinguishable from normal test failures (1) and crashes (2).

## Re-enable Requirements

The operator MUST independently verify all of the following before removing quarantine:

1. **Display ownership**: Display `:101` is a fresh private Xvfb server owned by the authenticated operator session (not shared with user's X session)
2. **PID ownership**: The rwm process PID is a verified child process of this test session (verified via `/proc/<pid>/cmdline` and `/proc/<pid>/status` PPID)
3. **Safe environment**: No user X session, other WMs, Picom, or external processes are running on display `:101`
4. **No broad signals**: All `kill`, `xdotool`, `XKillClient`, and `pgrep` calls replaced with PID-verified, ownership-checked variants

## File Evidence (Pre-Quarantine Hashes)

| File | MD5 |
|------|-----|
| `tests/g3-client.py` | `918cc96404f6c4ff76a727907a88c8bd` |
| `tests/harness-g3.sh` | `ad744d73ef19a7bbf458907aaefae8c9` |

## Limitations

- This is a static audit only — no live X11 connections, no process inspection, no test execution
- Hashes are from git blob content, not live files
- Worker cannot interact with live processes, displays, or IPC sockets
- Quarantine is code-level only; the original unsafe code patterns remain in the file (just guarded by the env-var check)
- A complete fix would require rewriting the tests to use only verified PID-based operations with explicit ownership checks, rather than relying on broad signals or fuzzy process matching
