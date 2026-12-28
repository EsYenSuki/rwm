#!/bin/bash
# G3 Final Validation Harness v3 — QUARANTINED (2026-12-28).
#
# This harness was quarantined for unsafe broad signaling patterns:
#   kill $(cat /tmp/rwm_test_pid) — broad kill, arbitrary PID
#   xdotool key injection, XKillClient via embedded Python
#   pgrep -f "rwm.*review" — fuzzy PID matching
#   SIGUSR1 kill to unverified process
#   Hardcoded display :101, cross-directory binary path
#
# The results are UNTRUSTED and MUST NOT be used as evidence.
# The harness has been stubbed out. No execution path exists.
#
# Re-enable: Requires full redesign with verified PID ownership
# checks, no broad signals, no fixed display assumptions.
# Until then: UNTRUSTED. Quarantined.

echo "QUARANTINED: harness-g3.sh stub — no execution path." >&2
exit 77
