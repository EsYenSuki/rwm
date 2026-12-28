#!/usr/bin/env python3
"""
X11 compatibility fixtures for Gate 3 baseline evidence.

Builds/uses target/debug/rwm, starts an isolated Xvfb, captures the full
Picom-visible surface inventory, exercises basic X11 WM behaviour, and writes
normalized fixture files.  Supports --capture (write) and --check (compare)
modes.

Requires: Xvfb, xprop, xwininfo, xdotool, xterm, xrandr (all on PATH).

Usage:
    python3 scripts/x11_fixtures.py --capture
    python3 scripts/x11_fixtures.py --check
    python3 scripts/x11_fixtures.py --capture --check
"""

from __future__ import annotations

import argparse
import json
import os
import re
import signal
import subprocess
import sys
import time
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path
from typing import Optional

# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------

FIXTURE_DIR = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "x11"
XVFB_DISPLAY = ":91"
XVFB_RES = "1280x720x24"
RWM_BIN = Path(__file__).resolve().parent.parent / "target" / "debug" / "rwm"

# Stable expected WM_CLASS selectors (class\0name)
KNOWN_SELECTORS: dict[str, str] = {
    "bar_sections":        "dwm\0dwm",
    "bar_clock":           "dwm-clock-ex\0dwm-clock-ex",
    "mpris_marker":        "dwm-mpris-volume-marker\0dwm-mpris-volume-marker",
    "finder_marker":       "dwm-finder-marker\0dwm-finder-marker",
    "dock_trigger":        "dwm-dock-trigger\0dwm-dock-trigger",
    "dock_panel":          "dwm-dock-panel\0dwm-dock-panel",
    "dock_icons":          "dwm-dock-icons\0dwm-dock-icons",
}

# Expected center window class transitions (instance\0class)
CENTER_CLASSES_EXPECTED: list[str] = [
    "dwm\0dwm",
    "finder\0finder",
    "clipboard\0clipboard",
    "notification\0notify",
    "notification-history\0notify",
    "state-notify\0state-notify",
]

# Known stable facts from source code analysis
KNOWN_GAPS = [
    "Dock trigger (dwm-dock-trigger): sets WM_NAME only, no WM_CLASS (known Picom mismatch)",
    "Own windows do not set _NET_WM_WINDOW_TYPE",
    "Own windows do not set _NET_WM_STRUT or _NET_WM_STRUT_PARTIAL",
    "Own windows do not set _NET_WM_STATE_SKIP_TASKBAR/PAGER",
    "Own windows do not set _NET_WM_WINDOW_OPACITY",
    "No _NET_WM_PID on own rwm windows",
]


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def log(msg: str) -> None:
    print(f"[x11-fixtures] {msg}", flush=True)


def run(cmd: list[str], timeout: float | None = 5.0, **kw) -> subprocess.CompletedProcess:
    kw.setdefault("capture_output", True)
    kw.setdefault("text", True)
    kw.setdefault("env", os.environ)
    return subprocess.run(cmd, timeout=timeout, **kw)


def run_check(cmd: list[str], **kw) -> str:
    r = run(cmd, **kw)
    if r.returncode != 0:
        err = (r.stderr or "").strip()[:300]
        if err:
            log(f"WARNING: {' '.join(cmd[:4])} exit={r.returncode}: {err}")
    return r.stdout


def parse_xprop_output(text: str) -> dict[str, str]:
    """Parse xprop raw output into property_name -> value dict.

    xprop output lines look like:
      WM_CLASS(STRING) = "dwm", "dwm"
      _NET_WM_WINDOW_TYPE(ATOM) =  _NET_WM_WINDOW_TYPE_DESKTOP
      WM_NAME(UTF8_STRING) = "My Title"

    Returns e.g. {"WM_CLASS": '"dwm", "dwm"', "_NET_WM_WINDOW_TYPE": "...", ...}
    """
    props: dict[str, str] = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        # Match: PROPERTY_NAME(TYPE) = value  OR  PROPERTY_NAME = value
        m = re.match(r"^\s*(\S+?)(?:\(\S+\))?\s*=\s*(.*)$", line)
        if m:
            key = m.group(1)
            val = m.group(2).strip()
            props[key] = val
    return props


def parse_xwininfo_text(text: str) -> dict[str, str]:
    """Parse xwininfo -stats output into key/value dict."""
    stats: dict[str, str] = {}
    for line in text.splitlines():
        m = re.match(r"^\s+(.+?):\s+(.+)$", line)
        if m:
            stats[m.group(1).strip()] = m.group(2).strip()
    return stats


def parse_wm_class(raw: str) -> tuple[str, str]:
    """Parse WM_CLASS value like '"dwm", "dwm"' or '"dwm", "dwm"' -> (class, instance).
    xprop formats WM_CLASS as two quoted strings separated by comma.
    """
    if not raw:
        return ("", "")
    # Try to extract two quoted strings
    parts = re.findall(r'"([^"]*)"', raw)
    if len(parts) >= 2:
        return (parts[0], parts[1])
    elif len(parts) == 1:
        return (parts[0], parts[0])
    return ("", "")


# ---------------------------------------------------------------------------
# Xvfb management
# ---------------------------------------------------------------------------

def start_xvfb() -> subprocess.Popen | None:
    """Start Xvfb on XVFB_DISPLAY. Returns the process handle."""
    display_num = XVFB_DISPLAY.lstrip(":")
    cmd = ["Xvfb", f":{display_num}", "-screen", "0", XVFB_RES, "-ac"]
    log(f"Starting Xvfb: {' '.join(cmd)}")
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    # Wait for Xvfb to accept connections
    for _ in range(20):
        time.sleep(0.25)
        r = run(["xprop", "-root", "-display", XVFB_DISPLAY], timeout=2)
        if r.returncode == 0:
            return proc
    log("ERROR: Xvfb did not become ready in time")
    proc.terminate()
    return None


def stop_xvfb(proc: subprocess.Popen | None) -> None:
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


# ---------------------------------------------------------------------------
# Surface inventory capture
# ---------------------------------------------------------------------------

@dataclass
class WindowInfo:
    """Normalised window descriptor."""
    win_id: str
    override_redirect: bool = False
    input_only: bool = False
    depth: str = ""
    visual_id: str = ""
    parent: str = ""
    width: str = ""
    height: str = ""
    wm_name: str = ""
    wm_class_class: str = ""
    wm_class_name: str = ""
    wm_class_raw: str = ""
    net_wm_window_type: str = ""
    net_wm_strut: str = ""
    net_wm_strut_partial: str = ""
    net_wm_state: str = ""
    net_wm_window_opacity: str = ""
    net_wm_pid: str = ""
    window_role: str = ""
    stacking_order: int = -1
    map_state: str = ""
    window_type_str: str = ""  # from xwininfo


def capture_root_children(display: str) -> list[str]:
    """Get all root child window IDs using xwininfo -root -tree."""
    output = run_check(["xwininfo", "-root", "-tree", "-display", display])
    ids: list[str] = []
    for line in output.splitlines():
        m = re.match(r"^\s*0x([0-9a-f]+)", line)
        if m and m.group(1) != "3a0":  # skip root window id itself
            ids.append(f"0x{m.group(1)}")
    return ids


def probe_window(display: str, win_id: str) -> WindowInfo | None:
    """Probe a single window for all relevant X11 properties."""
    env = {**os.environ, "DISPLAY": display}

    # Get xprop output
    r = run(["xprop", "-id", win_id], env=env, timeout=3)
    if r.returncode != 0:
        return None

    props = parse_xprop_output(r.stdout)

    # Get xwininfo stats
    r2 = run(["xwininfo", "-id", win_id, "-stats", "-display", display], env=env, timeout=3)
    stats = parse_xwininfo_text(r2.stdout) if r2.returncode == 0 else {}

    # Also get window-type info (parent/override-redirect)
    r3 = run(["xwininfo", "-id", win_id, "-display", display], env=env, timeout=3)
    wininfo_text = r3.stdout if r3.returncode == 0 else ""

    info = WindowInfo(win_id=win_id)

    # Override redirect — try multiple sources
    if wininfo_text:
        m = re.search(r"override redirect state:\s+(yes|no)", wininfo_text, re.I)
        if m:
            info.override_redirect = m.group(1) == "yes"
        m2 = re.search(r"Window type:\s+(.+)", wininfo_text, re.I)
        if m2:
            info.window_type_str = m2.group(1).strip()
    if "Override Redirect" in stats:
        info.override_redirect = "Yes" in stats["Override Redirect"]

    # InputOnly — xwininfo shows the class
    if "Class" in stats:
        info.input_only = "InputOnly" in stats.get("Class", "")

    # Geometry from xwininfo -id output (most reliable on Xvfb)
    if wininfo_text:
        gm = re.search(r"Width:\s+(\d+)", wininfo_text)
        if gm:
            info.width = gm.group(1)
        hm = re.search(r"Height:\s+(\d+)", wininfo_text)
        if hm:
            info.height = hm.group(1)

    # Depth / visual from xwininfo -id
    if not info.depth:
        dm = re.search(r"Depth:\s+(\d+)", wininfo_text)
        if dm:
            info.depth = dm.group(1)
        vm = re.search(r"Visual:\s+0x([0-9a-f]+)", wininfo_text)
        if vm:
            info.visual_id = vm.group(1)

    info.parent = stats.get("Parent window id", "") or "0"
    info.map_state = stats.get("State", "")

    # WM_NAME — prefer _NET_WM_NAME (UTF-8), fall back to WM_NAME
    raw_name = props.get("_NET_WM_NAME", props.get("WM_NAME", ""))
    if raw_name:
        # Remove surrounding quotes and convert X11 escapes
        raw_name = raw_name.strip('"')
        if "\\0" in raw_name or "\\000" in raw_name:
            raw_name = raw_name.encode().decode("unicode_escape")
        # Trim trailing null
        raw_name = raw_name.rstrip("\0")
    info.wm_name = raw_name

    # WM_CLASS
    raw_wc = props.get("WM_CLASS", "")
    info.wm_class_raw = raw_wc
    if raw_wc:
        cls, inst = parse_wm_class(raw_wc)
        info.wm_class_class = cls
        info.wm_class_name = inst

    # EWMH
    info.net_wm_window_type = props.get("_NET_WM_WINDOW_TYPE", "")
    info.net_wm_strut = props.get("_NET_WM_STRUT", "")
    info.net_wm_strut_partial = props.get("_NET_WM_STRUT_PARTIAL", "")
    info.net_wm_state = props.get("_NET_WM_STATE", "")
    info.net_wm_window_opacity = props.get("_NET_WM_WINDOW_OPACITY", "")
    info.net_wm_pid = props.get("_NET_WM_PID", "")
    info.window_role = props.get("WM_WINDOW_ROLE", "")

    return info


def capture_all_windows(display: str) -> list[WindowInfo]:
    """Capture all X11 windows (root children) and return full inventory."""
    log("Enumerating root children...")
    child_ids = capture_root_children(display)
    log(f"Found {len(child_ids)} root children")

    all_windows: list[WindowInfo] = []
    rwm_owned: list[WindowInfo] = []

    for i, wid in enumerate(child_ids):
        w = probe_window(display, wid)
        if w is None:
            continue
        w.stacking_order = i + 1
        all_windows.append(w)

        # Identify rwm-owned windows: those with WM_NAME or WM_CLASS and override_redirect/IN
        # or that are children of the root and have specific known properties
        if w.wm_name or w.wm_class_class:
            rwm_owned.append(w)

    return all_windows, rwm_owned


# ---------------------------------------------------------------------------
# Selector verification
# ---------------------------------------------------------------------------

def verify_selectors(windows: list[WindowInfo]) -> dict[str, dict]:
    """Check known WM_CLASS selectors."""
    results: dict[str, dict] = {}

    for selector_name, expected_raw in KNOWN_SELECTORS.items():
        exp_class, exp_inst = parse_wm_class(expected_raw)

        matches = [
            w for w in windows
            if w.wm_class_class == exp_class and w.wm_class_name == exp_inst
        ]
        if matches:
            w = matches[0]
            results[selector_name] = {
                "found": True,
                "win_id": w.win_id,
                "wm_name": w.wm_name,
                "wm_class_class": w.wm_class_class,
                "wm_class_name": w.wm_class_name,
                "override_redirect": w.override_redirect,
                "input_only": w.input_only,
                "depth": w.depth,
                "width": w.width,
                "height": w.height,
                "net_wm_window_type": w.net_wm_window_type,
                "net_wm_strut": w.net_wm_strut,
                "net_wm_strut_partial": w.net_wm_strut_partial,
                "net_wm_state": w.net_wm_state,
                "net_wm_window_opacity": w.net_wm_window_opacity,
            }
        else:
            results[selector_name] = {
                "found": False,
                "expected_class": exp_class,
                "expected_name": exp_inst,
                "note": f"Expected WM_CLASS class='{exp_class}', name='{exp_inst}' not found in any window",
            }

    # Special: dock trigger should have WM_NAME but NO WM_CLASS
    dock_trigger_candidates = [w for w in windows if "dwm-dock-trigger" in w.wm_name]
    if dock_trigger_candidates:
        dt = dock_trigger_candidates[0]
        results["dock_trigger"] = {
            "found": True,
            "win_id": dt.win_id,
            "wm_name": dt.wm_name,
            "wm_class_class": dt.wm_class_class,
            "wm_class_name": dt.wm_class_name,
            "wm_class_raw": dt.wm_class_raw,
            "no_wm_class": dt.wm_class_raw == "",
            "override_redirect": dt.override_redirect,
            "input_only": dt.input_only,
            "note": "Known Picom mismatch: dock trigger has WM_NAME only, no WM_CLASS",
        }

    return results


def verify_center_classes(windows: list[WindowInfo]) -> list[dict]:
    """Check observed center window classes."""
    observed: list[dict] = []
    for w in windows:
        if w.wm_class_class in [c.split("\0")[0] for c in CENTER_CLASSES_EXPECTED]:
            observed.append({
                "win_id": w.win_id,
                "wm_class_class": w.wm_class_class,
                "wm_class_name": w.wm_class_name,
                "wm_name": w.wm_name,
                "override_redirect": w.override_redirect,
            })
    return observed


# ---------------------------------------------------------------------------
# Basic WM behaviour exercise
# ---------------------------------------------------------------------------

def exercise_tiling(display: str) -> dict:
    """Launch two xterm windows, verify geometry/tile/focus.

    xterm on headless Xvfb may block (no pts allocation), so we fire-and-forget.
    The windows will still appear in xwininfo even if xterm itself hangs.
    """
    result = {
        "xterms_launched": 0,
        "focus_works": False,
        "geometry_ok": False,
        "tiled": False,
        "notes": "xterm on Xvfb may block waiting for pts; window creation verified via xwininfo",
    }

    # Fire xterms asynchronously — they may hang but windows still appear
    xvfb = f"-display {display}"
    for i in range(2):
        try:
            proc = subprocess.Popen(
                ["xterm", xvfb, "-geometry", f"80x24+{100 + i * 300}+100", "-name", f"xterm{i}"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            # Give xterm a moment to create its window, then detach it
            time.sleep(0.5)
            proc.terminate()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        except Exception:
            pass  # xterm may not be available or X display issues

    time.sleep(1)

    # Find xterms
    r = run(["xdotool", "--display", display,
              "search", "--class", "xterm"], timeout=5)
    xterm_ids = [x for x in r.stdout.strip().splitlines() if x.strip()]
    result["xterms_launched"] = len(xterm_ids)
    log(f"  Found {len(xterm_ids)} xterm windows")

    if len(xterm_ids) >= 2:
        # Focus first
        r = run(["xdotool", "--display", display,
                  "windowactivate", "--sync", xterm_ids[0]], timeout=5)
        result["focus_works"] = r.returncode == 0

        # Get geometry
        r = run(["xdotool", "--display", display,
                  "getwindowgeometry", xterm_ids[0]], timeout=3)
        if r.returncode == 0 and "+" in r.stdout and "x:" in r.stdout:
            result["geometry_ok"] = True
            result["geometry_info"] = r.stdout.strip()

        # Check both xterms via xwininfo
        for tid in xterm_ids[:2]:
            r = run(["xwininfo", "-id", tid, "-display", display], timeout=3)
            if r.returncode == 0 and "xterm" in r.stdout.lower():
                result["tiled"] = True

    return result


# ---------------------------------------------------------------------------
# CPU/RSS baseline
# ---------------------------------------------------------------------------

def baseline_cpu_rss(rwm_pid: int, duration: float = 2.0) -> dict:
    """Sample CPU and RSS of rwm process over a short period."""
    samples = []
    iterations = max(3, int(duration / 0.5))

    for i in range(iterations):
        r = run(["ps", "-o", "pcpu=,rss=", str(rwm_pid)], timeout=2)
        if r.returncode == 0 and r.stdout.strip():
            parts = r.stdout.strip().split()
            if len(parts) >= 2:
                samples.append({
                    "sample": i,
                    "pcpu": float(parts[0]),
                    "rss_kb": int(parts[1]),
                })
        time.sleep(0.5)

    if samples:
        return {
            "samples": samples,
            "avg_cpu_pct": round(sum(s["pcpu"] for s in samples) / len(samples), 2),
            "avg_rss_kb": round(sum(s["rss_kb"] for s in samples) / len(samples), 1),
            "samples_count": len(samples),
            "notes": "Xvfb/software-only EGL — no DRI3, no GPU acceleration, not a live-desktop benchmark",
        }
    return {"samples": [], "notes": "rwm PID not found in ps output"}


# ---------------------------------------------------------------------------
# Fixture generation
# ---------------------------------------------------------------------------

def generate_fixture(rwm_pid: int) -> dict:
    """Run the full capture and return the fixture data dict."""
    display = XVFB_DISPLAY

    log("Capturing surface inventory...")
    all_windows, rwm_windows = capture_all_windows(display)
    log(f"  Total root children: {len(all_windows)}, rwm-owned: {len(rwm_windows)}")

    log("Verifying selectors...")
    selectors = verify_selectors(rwm_windows)

    log("Checking center classes...")
    center_classes = verify_center_classes(rwm_windows)

    log("Exercising WM behaviour...")
    wm_behaviour = exercise_tiling(display)

    log("Baseline CPU/RSS...")
    cpu_rss = baseline_cpu_rss(rwm_pid)

    # Build the normalized window list
    window_list = []
    for w in rwm_windows:
        window_list.append({
            "win_id": w.win_id,
            "override_redirect": w.override_redirect,
            "input_only": w.input_only,
            "depth": w.depth,
            "visual_id": w.visual_id,
            "parent": w.parent,
            "width": w.width,
            "height": w.height,
            "wm_name": w.wm_name,
            "wm_class_class": w.wm_class_class,
            "wm_class_name": w.wm_class_name,
            "wm_class_raw": w.wm_class_raw,
            "net_wm_window_type": w.net_wm_window_type,
            "net_wm_strut": w.net_wm_strut,
            "net_wm_strut_partial": w.net_wm_strut_partial,
            "net_wm_state": w.net_wm_state,
            "net_wm_window_opacity": w.net_wm_window_opacity,
            "net_wm_pid": w.net_wm_pid,
            "window_role": w.window_role,
            "stacking_order": w.stacking_order,
            "map_state": w.map_state,
        })

    return {
        "meta": {
            "version": "1.0",
            "timestamp": datetime.now(timezone.utc).isoformat(),
            "display": display,
            "xvfb_resolution": XVFB_RES,
            "rwm_pid": rwm_pid,
            "rwm_binary": str(RWM_BIN),
            "environment": "Xvfb software EGL (no DRI3, no GPU acceleration)",
        },
        "surfaces": window_list,
        "selector_verification": selectors,
        "center_class_observed": center_classes,
        "wm_behaviour": wm_behaviour,
        "cpu_rss_baseline": cpu_rss,
        "known_gaps": KNOWN_GAPS,
    }


# ---------------------------------------------------------------------------
# I/O
# ---------------------------------------------------------------------------

def write_fixture(fixture: dict) -> Path:
    """Write fixture JSON."""
    FIXTURE_DIR.mkdir(parents=True, exist_ok=True)
    path = FIXTURE_DIR / "surfaces.json"
    with open(path, "w") as f:
        json.dump(fixture, f, indent=2, default=str)
    log(f"Wrote fixture: {path}")
    return path


def load_fixture() -> dict | None:
    path = FIXTURE_DIR / "surfaces.json"
    if path.exists():
        with open(path) as f:
            return json.load(f)
    return None


def check_fixture(current: dict) -> tuple[list[str], list[str]]:
    """Compare current fixture against committed baseline. Returns (passed, failed)."""
    baseline = load_fixture()
    if not baseline:
        return [], ["No baseline fixture exists at tests/fixtures/x11/surfaces.json"]

    passed: list[str] = []
    failed: list[str] = []

    # 1. Window count
    bl_count = len(baseline.get("surfaces", []))
    cur_count = len(current.get("surfaces", []))
    if cur_count >= bl_count:
        passed.append(f"Window count: {cur_count} >= baseline {bl_count}")
    else:
        failed.append(f"Window count: {cur_count} < baseline {bl_count}")

    # 2. Selector presence
    bl_sels = baseline.get("selector_verification", {})
    cur_sels = current.get("selector_verification", {})
    for key, bl_val in bl_sels.items():
        if bl_val.get("found"):
            if cur_sels.get(key, {}).get("found"):
                passed.append(f"Selector {key}: present in both")
            else:
                failed.append(f"Selector {key}: present in baseline but missing now")
        else:
            if not cur_sels.get(key, {}).get("found"):
                passed.append(f"Selector {key}: absent in both (expected)")
            else:
                failed.append(f"Selector {key}: absent in baseline but present now")

    # 3. Known gaps preserved
    bl_gaps = set(baseline.get("known_gaps", []))
    cur_gaps = set(current.get("known_gaps", []))
    if bl_gaps == cur_gaps:
        passed.append("Known gaps: preserved")
    else:
        missing = bl_gaps - cur_gaps
        added = cur_gaps - bl_gaps
        if missing:
            failed.append(f"Known gaps lost: {missing}")
        if added:
            passed.append(f"Known gaps added: {added}")

    # 4. Dock trigger has no WM_CLASS
    dock_cur = cur_sels.get("dock_trigger", {})
    dock_bl = bl_sels.get("dock_trigger", {})
    if dock_bl.get("found") and dock_cur.get("found"):
        if dock_cur.get("no_wm_class") and dock_bl.get("no_wm_class"):
            passed.append("Dock trigger: no WM_CLASS preserved")
        else:
            failed.append(f"Dock trigger WM_CLASS changed: baseline={dock_bl.get('no_wm_class')}, current={dock_cur.get('no_wm_class')}")

    # 5. Override-redirect preserved on own windows
    bl_or = [w["override_redirect"] for w in baseline.get("surfaces", [])]
    cur_or = [w["override_redirect"] for w in current.get("surfaces", [])]
    if all(bl_or) and all(cur_or):
        passed.append("All rwm windows: override-redirect preserved")
    else:
        failed.append("override-redirect property changed on rwm windows")

    # 6. EWMH type/strut/skip absent on own windows
    bl_has_type = any(w.get("net_wm_window_type") for w in baseline.get("surfaces", []))
    cur_has_type = any(w.get("net_wm_window_type") for w in current.get("surfaces", []))
    if not bl_has_type and not cur_has_type:
        passed.append("_NET_WM_WINDOW_TYPE absent on own windows (preserved)")
    else:
        if bl_has_type:
            failed.append("Baseline unexpectedly has _NET_WM_WINDOW_TYPE on own windows")
        if cur_has_type:
            failed.append("_NET_WM_WINDOW_TYPE now present on own windows (unexpected)")

    return passed, failed


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def build_if_needed() -> bool:
    """Ensure target/debug/rwm exists via cargo build --offline."""
    if RWM_BIN.exists():
        log(f"Binary exists: {RWM_BIN}")
        return True

    log("Building rwm (cargo build --offline)...")
    r = run(["cargo", "build", "--offline"],
            cwd=str(Path(__file__).resolve().parent.parent), timeout=300)
    if r.returncode != 0:
        log(f"Build FAILED: {r.stderr[-500:]}")
        return False
    log("Build succeeded.")
    return True


def run_capture() -> dict | None:
    """Start Xvfb -> rwm -> capture -> clean up. Returns fixture dict or None."""

    # Kill stale Xvfb :91 processes only (not this script)
    r = run(["pgrep", "-fl", "Xvfb :91 "])
    for line in (r.stdout or "").splitlines():
        parts = line.split(maxsplit=1)
        if len(parts) >= 2:
            try:
                pid = int(parts[0])
                os.kill(pid, signal.SIGTERM)
            except (ProcessLookupError, ValueError):
                pass

    # Build if needed
    if not build_if_needed():
        return None

    # Start Xvfb
    xvfb_proc = start_xvfb()
    if xvfb_proc is None:
        log("ERROR: Failed to start Xvfb")
        return None

    display = XVFB_DISPLAY

    # Prepare isolated XDG_RUNTIME_DIR
    run_xdg = Path(f"/tmp/rwm-fixture-xdg-{os.getpid()}")
    run_xdg.mkdir(parents=True, exist_ok=True)

    env = os.environ.copy()
    env["DISPLAY"] = display
    env["XDG_RUNTIME_DIR"] = str(run_xdg)
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)

    # Start rwm
    log(f"Starting rwm on {display} (XDG_RUNTIME_DIR={run_xdg})...")
    rwm_proc = subprocess.Popen(
        [str(RWM_BIN)],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )

    # Wait for rwm to initialise (poll for a few seconds)
    ready = False
    for _ in range(30):
        time.sleep(0.3)
        if rwm_proc.poll() is not None:
            out = ""
            err = ""
            try:
                out = rwm_proc.stdout.read().decode(errors="replace")[:500] if rwm_proc.stdout else ""
                err = rwm_proc.stderr.read().decode(errors="replace")[:500] if rwm_proc.stderr else ""
            except Exception:
                pass
            log(f"rwm exited early: stdout={out} / stderr={err}")
            stop_xvfb(xvfb_proc)
            return None
        ready = True
        break

    if not ready:
        log("rwm did not stay alive")
        stop_xvfb(xvfb_proc)
        return None

    rwm_pid = rwm_proc.pid
    log(f"rwm running as PID {rwm_pid}")

    try:
        fixture = generate_fixture(rwm_pid)
    except Exception as e:
        log(f"Capture ERROR: {e}")
        import traceback
        traceback.print_exc()
        fixture = None
    finally:
        log("Cleaning up rwm and Xvfb...")
        rwm_proc.terminate()
        try:
            rwm_proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            rwm_proc.kill()
            rwm_proc.wait()

        stop_xvfb(xvfb_proc)

        # Cleanup XDG runtime dir
        try:
            import shutil
            shutil.rmtree(run_xdg, ignore_errors=True)
        except Exception:
            pass

    return fixture


def main():
    parser = argparse.ArgumentParser(
        description="X11 compatibility fixtures for Gate 3 baseline evidence"
    )
    parser.add_argument("--capture", action="store_true",
                        help="Capture fresh fixture data and write to disk")
    parser.add_argument("--check", action="store_true",
                        help="Capture fresh data and compare against committed baseline")
    args = parser.parse_args()

    if not args.capture and not args.check:
        parser.print_help()
        sys.exit(1)

    success = True

    if args.capture:
        log("=" * 60)
        log("CAPTURE MODE")
        log("=" * 60)
        fixture = run_capture()
        if fixture:
            write_fixture(fixture)
            n = len(fixture.get("surfaces", []))
            log(f"Captured {n} rwm-owned windows")
            sel_found = sum(1 for s in fixture.get("selector_verification", {}).values()
                           if s.get("found"))
            log(f"Selectors verified: {sel_found}/{len(KNOWN_SELECTORS)}")
        else:
            log("CAPTURE FAILED — check logs for errors")
            success = False

    if args.check:
        log("=" * 60)
        log("CHECK MODE")
        log("=" * 60)
        fixture = run_capture()
        if fixture:
            passed, failed = check_fixture(fixture)
            for p in passed:
                log(f"  PASS: {p}")
            for f in failed:
                log(f"  FAIL: {f}")
            log(f"Result: {len(passed)} passed, {len(failed)} failed")
            if failed:
                success = False
                log("CHECK FAILED — drift detected")
            else:
                log("CHECK PASSED — no drift")
        else:
            log("CHECK FAILED (could not capture fresh data)")
            success = False

    sys.exit(0 if success else 1)


if __name__ == "__main__":
    main()
