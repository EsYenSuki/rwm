# G3 Client Test Quarantine — 2026-12-28

**Status:** QUARANTINED (stubbed out, no execution path)  
**Prior results:** 32/32 PASS — UNTRUSTED. Harness contained unsafe broad signaling mechanisms that could affect any display or process.  
**Trigger:** Previous worker reported killing every non-vulkan rwm process; test harnesses contain unsafe broad signaling patterns  
**Worker:** Non-OpenAI safety agent (static audit + remediation only)

## Files Modified

| File | Change |
|------|--------|
| `tests/g3-client.py` | Entire file replaced with minimal stub: no imports beyond sys, no X11, no subprocess, no execution path, unconditional exit 77 |
| `tests/harness-g3.sh` | Entire file replaced with minimal stub: unconditional exit 77, all unsafe logic removed |
| `.agents/SAFETY_DIRECTIVE.md` | Updated incident note — removed re-enable instructions, results marked UNTRUSTED |
| `.agents/G3_EVIDENCE.md` | Item 29 changed to UNTRUSTED/QUARANTINED, prior 32/32 PASS results discarded |

## Unsafe Patterns Discovered (reason for quarantine)

### tests/g3-client.py (original)

| Pattern | Risk |
|---------|------|
| `xdotool` key injection to display :101 | Broad input simulation — affects any window on display |
| `XKillClient` / ForceKillClient | Kills client at X server level, breaks Xlib connection |
| `proc.terminate()` on rwm PID | Kills without PID ownership verification |
| Hardcoded display `:101` | Assumes display ownership |
| Hardcoded binary path `/home/hi/Projects/rwm-review/target/release/rwm` | Cross-directory binary reference |

### tests/harness-g3.sh (original)

| Pattern | Risk |
|---------|------|
| `kill $(cat /tmp/rwm_test_pid)` | **BROAD KILL** — arbitrary PID from file, no ownership check, no DISPLAY verification |
| `pgrep -f "rwm.*review"` | Fuzzy PID match — can target unrelated processes |
| `os.kill(rpid, signal.SIGUSR1)` | SIGUSR1 to unverified process PID |
| Embedded Python with X11 connections | Full X11 client manipulation on :101 |

## Status of Changes

Both test files are now minimal stubs. They contain:
- No imports beyond `sys` (g3-client.py) or none at all (harness-g3.sh)
- No X11 connections, no subprocess calls, no display references
- No opt-in mechanism, no environment variable bypass, no retained runnable logic
- Unconditional `exit 77` as the only execution path

## Prior Results: UNTRUSTED

The previously reported "32/32 PASS" for g3-client.py **cannot be trusted as evidence**. The test harness contained mechanisms (xdotool key injection, XKillClient, broad kill via file-PID, fuzzy pgrep) that are inherently unsafe regardless of whether the display was "isolated." These mechanisms could affect any X11 display or process on the system. The results are discarded.

## Re-test: Full Redesign Required

The current test architecture is fundamentally unsafe. A full redesign is required before any re-test:
- No xdotool — use X11 protocol-level synthetic events directly on verified client IDs
- No XKillClient — use ICCCM WM_DELETE_WINDOW or protocol-safe client destruction
- No broad `kill` from PID file — verify PID via /proc/<pid>/cmdline match and parent process
- No fuzzy `pgrep` — use exact PIDs from child process tracking
- No hardcoded display — derive from test-launcher-provided environment
- No cross-directory binary paths — use relative or build-artifact-local paths

Until such a redesign is complete and independently reviewed, these test files remain stubs.

## File Evidence (Hashes)

| File | State | MD5 |
|------|-------|-----|
| `tests/g3-client.py` | Original (before quarantine) | `918cc96404f6c4ff76a727907a88c8bd` |
| `tests/harness-g3.sh` | Original (before quarantine) | `ad744d73ef19a7bbf458907aaefae8c9` |
