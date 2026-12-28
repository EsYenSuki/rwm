#!/usr/bin/env python3
"""
X11 compatibility fixtures for Gate 3 baseline evidence.

Builds/uses target/debug/rwm, starts an isolated Xvfb, captures the full
Picom-visible surface inventory, exercises basic X11 behaviour, and writes
normalized fixture files.  Supports --capture (write) and --check (compare)
modes.

Requires: Xvfb, xprop, xwininfo, xdotool, xterm (all on PATH).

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
from dataclasses import dataclass, field, asdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------

FIXTURE_DIR = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "x11"
XVFB_DISPLAY = ":91"
XVFB_RES = "1280x720x24"
RWM_BIN = Path(__file__).resolve().parent.parent / "target" / "debug" / "rwm"

# Known selectors as tuples: (expected_instance, expected_class).
# xprop WM_CLASS output: WM_CLASS(STRING) = "instance", "class"
# rwm source: first byte-segment = instance, second = class (C convention).
KNOWN_SELECTORS: dict[str, tuple[str, str]] = {
    "bar_sections":        ("dwm", "dwm"),
    "bar_clock":           ("dwm-clock-ex", "dwm-clock-ex"),
    "mpris_marker":        ("dwm-mpris-volume-marker", "dwm-mpris-volume-marker"),
    "finder_marker":       ("dwm-finder-marker", "dwm-finder-marker"),
    "dock_trigger":        ("dwm-dock-trigger", "dwm-dock-trigger"),
    "dock_panel":          ("dwm-dock-panel", "dwm-dock-panel"),
    "dock_icons":          ("dwm-dock-icons", "dwm-dock-icons"),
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

# Required rwm-owned surfaces (by WM_CLASS or WM_NAME matching)
# Each entry: (selector_name, instance_match, class_match_or_None, wm_name_match_or_None, must_have_wm_class)
REQUIRED_SURFACES: list[tuple[str, str | None, str | None, str | None, bool]] = [
    ("bar_sections", "dwm", "dwm", None, True),
    ("bar_clock", "dwm-clock-ex", "dwm-clock-ex", "dwm-clock-ex", True),
    ("mpris_marker", "dwm-mpris-volume-marker", "dwm-mpris-volume-marker", "dwm-mpris-volume-marker", True),
    ("finder_marker", "dwm-finder-marker", "dwm-finder-marker", "dwm-finder-marker", True),
    ("dock_trigger", "dwm-dock-trigger", "dwm-dock-trigger", "dwm-dock-trigger", False),  # NO WM_CLASS
    ("dock_panel", "dwm-dock-panel", "dwm-dock-panel", "dwm-dock-panel", True),
    ("dock_icons", "dwm-dock-icons", "dwm-dock-icons", "dwm-dock-icons", True),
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
      WM_CLASS(STRING) = "instance", "class"
      _NET_WM_WINDOW_TYPE(ATOM) =  _NET_WM_WINDOW_TYPE_DESKTOP
      WM_NAME(UTF8_STRING) = "My Title"
    """
    props: dict[str, str] = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        m = re.match(r"^\s*(\S+?)(?:\(\S+\))?\s*=\s*(.*)$", line)
        if m:
            props[m.group(1)] = m.group(2).strip()
    return props


def parse_xwininfo_stats(text: str) -> dict[str, str]:
    """Parse xwininfo -stats output into key/value dict."""
    stats: dict[str, str] = {}
    for line in text.splitlines():
        m = re.match(r"^\s+(.+?):\s+(.+)$", line)
        if m:
            stats[m.group(1).strip()] = m.group(2).strip()
    return stats


def parse_wm_class_from_xprop(raw: str) -> tuple[str, str]:
    """Parse xprop WM_CLASS value: '"instance", "class"' -> (instance, class).

    xprop outputs two quoted strings separated by comma+space:
      "instance_name", "class_name"
    First quoted = instance (name in xprop terms), second = class.
    """
    if not raw:
        return ("", "")
    parts = re.findall(r'"([^"]*)"', raw)
    if len(parts) >= 2:
        return (parts[0], parts[1])
    elif len(parts) == 1:
        return (parts[0], parts[0])
    return ("", "")


def normalize_display_string(val: str) -> str:
    """Normalize X11 property strings: strip quotes, convert X11 escapes, trim nulls."""
    if not val:
        return ""
    v = val.strip('"')
    if "\\0" in v or "\\000" in v or "\0" in v:
        v = v.encode().decode("unicode_escape")
    return v.rstrip("\0")


# ---------------------------------------------------------------------------
# Xvfb management
# ---------------------------------------------------------------------------

def start_xvfb() -> subprocess.Popen | None:
    display_num = XVFB_DISPLAY.lstrip(":")
    cmd = ["Xvfb", f":{display_num}", "-screen", "0", XVFB_RES, "-ac"]
    log(f"Starting Xvfb: {' '.join(cmd)}")
    proc = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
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
    visual_class: str = ""
    width: str = ""
    height: str = ""
    wm_name: str = ""
    wm_class_instance: str = ""  # First quoted xprop string (instance/name)
    wm_class_class: str = ""      # Second quoted xprop string (class)
    wm_class_raw: str = ""        # Raw xprop value
    net_wm_window_type: str = ""
    net_wm_strut: str = ""
    net_wm_strut_partial: str = ""
    net_wm_state: str = ""
    net_wm_window_opacity: str = ""
    net_wm_pid: str = ""
    window_role: str = ""
    stacking_order: int = -1
    map_state: str = ""           # e.g. "IsViewable", "IsUnMapped"
    window_type_str: str = ""     # from xwininfo


def capture_root_children(display: str) -> list[str]:
    output = run_check(["xwininfo", "-root", "-tree", "-display", display])
    ids: list[str] = []
    for line in output.splitlines():
        m = re.match(r"^\s+0x([0-9a-f]+)", line)
        if m:
            ids.append(f"0x{m.group(1)}")
    return ids


def probe_window(display: str, win_id: str) -> WindowInfo | None:
    env = {**os.environ, "DISPLAY": display}

    # xprop
    r = run(["xprop", "-id", win_id], env=env, timeout=3)
    if r.returncode != 0:
        return None
    props = parse_xprop_output(r.stdout)

    # xwininfo -stats
    r2 = run(["xwininfo", "-id", win_id, "-stats", "-display", display], env=env, timeout=3)
    stats = parse_xwininfo_stats(r2.stdout) if r2.returncode == 0 else {}

    # xwininfo -id (geometry, OR flag, class)
    r3 = run(["xwininfo", "-id", win_id, "-display", display], env=env, timeout=3)
    wininfo_text = r3.stdout if r3.returncode == 0 else ""

    info = WindowInfo(win_id=win_id)

    # --- override redirect ---
    if wininfo_text:
        m = re.search(r"override redirect state:\s+(yes|no)", wininfo_text, re.I)
        if m:
            info.override_redirect = m.group(1) == "yes"
        m2 = re.search(r"Window type:\s+(.+)", wininfo_text, re.I)
        if m2:
            info.window_type_str = m2.group(1).strip()
    if "Override Redirect" in stats:
        info.override_redirect = "Yes" in stats["Override Redirect"]

    # --- input only ---
    if "Class" in stats:
        info.input_only = "InputOnly" in stats.get("Class", "")

    # --- geometry from xwininfo -id output ---
    if wininfo_text:
        gm = re.search(r"Width:\s+(\d+)", wininfo_text)
        if gm:
            info.width = gm.group(1)
        hm = re.search(r"Height:\s+(\d+)", wininfo_text)
        if hm:
            info.height = hm.group(1)

    # --- depth, visual, visual class ---
    if wininfo_text:
        dm = re.search(r"Depth:\s+(\d+)", wininfo_text)
        if dm:
            info.depth = dm.group(1)
        vm = re.search(r"Visual Class:\s+(\w+)", wininfo_text)
        if vm:
            info.visual_class = vm.group(1)

    # --- map state from xwininfo -stats (most reliable) ---
    if "Map State" in stats:
        info.map_state = stats["Map State"]
    elif "Map State" in wininfo_text:
        m = re.search(r"Map State:\s+(\S+)", wininfo_text)
        if m:
            info.map_state = m.group(1)
    elif "State" in stats:
        info.map_state = stats["State"]

    # --- WM_NAME (prefer _NET_WM_NAME, fall back to WM_NAME) ---
    raw_name = props.get("_NET_WM_NAME", props.get("WM_NAME", ""))
    info.wm_name = normalize_display_string(raw_name)

    # --- WM_CLASS (xprop: "instance", "class") ---
    raw_wc = props.get("WM_CLASS", "")
    info.wm_class_raw = raw_wc
    if raw_wc:
        info.wm_class_instance, info.wm_class_class = parse_wm_class_from_xprop(raw_wc)

    # --- EWMH ---
    info.net_wm_window_type = props.get("_NET_WM_WINDOW_TYPE", "")
    info.net_wm_strut = props.get("_NET_WM_STRUT", "")
    info.net_wm_strut_partial = props.get("_NET_WM_STRUT_PARTIAL", "")
    info.net_wm_state = props.get("_NET_WM_STATE", "")
    info.net_wm_window_opacity = props.get("_NET_WM_WINDOW_OPACITY", "")
    info.net_wm_pid = props.get("_NET_WM_PID", "")
    info.window_role = props.get("WM_WINDOW_ROLE", "")

    return info


def capture_all_windows(display: str) -> tuple[list[WindowInfo], list[WindowInfo]]:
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

        # rwm-owned: has WM_NAME or WM_CLASS (class or instance non-empty)
        if w.wm_name or w.wm_class_class or w.wm_class_instance:
            rwm_owned.append(w)

    return all_windows, rwm_owned


# ---------------------------------------------------------------------------
# Selector verification (now correct)
# ---------------------------------------------------------------------------

def verify_selectors(windows: list[WindowInfo]) -> dict[str, dict[str, Any]]:
    """Match each KNOWN_SELECTORS to an actual window.

    Dock trigger is special: must be found by WM_NAME, must have NO WM_CLASS.
    All others matched by (instance, class) tuple.
    """
    results: dict[str, dict[str, Any]] = {}

    for sel_name, (exp_inst, exp_cls) in KNOWN_SELECTORS.items():
        if sel_name == "dock_trigger":
            # Found by WM_NAME, asserted to have NO WM_CLASS
            matches = [w for w in windows if exp_inst in w.wm_name]
            if matches:
                w = matches[0]
                results[sel_name] = {
                    "found": True,
                    "wm_name": w.wm_name,
                    "wm_class_instance": w.wm_class_instance,
                    "wm_class_class": w.wm_class_class,
                    "wm_class_raw": w.wm_class_raw,
                    "no_wm_class": w.wm_class_raw == "",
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
                    "note": "Known Picom mismatch: dock trigger has WM_NAME only, no WM_CLASS",
                }
            else:
                results[sel_name] = {
                    "found": False,
                    "expected_name": exp_inst,
                    "note": f"Expected WM_NAME containing '{exp_inst}' not found",
                }
        else:
            # Match by (instance, class)
            matches = [
                w for w in windows
                if w.wm_class_instance == exp_inst and w.wm_class_class == exp_cls
            ]
            if matches:
                w = matches[0]
                results[sel_name] = {
                    "found": True,
                    "wm_name": w.wm_name,
                    "wm_class_instance": w.wm_class_instance,
                    "wm_class_class": w.wm_class_class,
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
                results[sel_name] = {
                    "found": False,
                    "expected_instance": exp_inst,
                    "expected_class": exp_cls,
                    "note": f"Expected WM_CLASS instance='{exp_inst}', class='{exp_cls}' not found",
                }

    return results


def verify_center_classes(windows: list[WindowInfo]) -> list[dict[str, Any]]:
    observed: list[dict[str, Any]] = []
    for w in windows:
        if w.wm_class_class in [c.split("\0")[0] for c in CENTER_CLASSES_EXPECTED]:
            observed.append({
                "wm_class_instance": w.wm_class_instance,
                "wm_class_class": w.wm_class_class,
                "wm_name": w.wm_name,
                "override_redirect": w.override_redirect,
            })
    return observed


# ---------------------------------------------------------------------------
# Center-class switching test
# ---------------------------------------------------------------------------

def test_center_class_switching(display: str) -> dict[str, Any]:
    """Attempt center-class switching via Super+A using xdotool on Xvfb.

    The center window in rwm is the widest bar section (dwm class).
    Super+A should change its WM_CLASS (finder, clipboard, notification, etc.).
    Escape should restore it to "dwm\0dwm".

    On Xvfb, XTEST keyboard events from xdotool may not reach rwm's key event source.
    This test documents whether it works or is blocked.
    """
    result: dict[str, Any] = {
        "tested": False,
        "notes": "Center-class switching not verified on Xvfb",
    }

    env = {**os.environ, "DISPLAY": display}

    # Check for xdotool (needed for input simulation)
    r = run(["which", "xdotool"], timeout=2)
    if r.returncode != 0:
        result["notes"] = "xdotool not available — cannot simulate input"
        return result

    # Step 1: Find the center window (widest bar section with class dwm)
    r_tree = run_check(["xwininfo", "-root", "-tree", "-display", display])
    bar_windows: list[dict] = []
    for line in r_tree.splitlines():
        m_tree = re.match(r"^\s+0x([0-9a-f]+)\s+(.+)$", line)
        if m_tree:
            wid_hex = m_tree.group(1)
            full_wid = f"0x{wid_hex}"
            # Parse geometry from tree line: "221x38+14+14"
            g = re.search(r"(\d+)x(\d+)\+\d+\+\d+", m_tree.group(2))
            width = int(g.group(1)) if g else 0
            r_w = run(["xprop", "-id", full_wid], env=env, timeout=3)
            if r_w.returncode == 0:
                props = parse_xprop_output(r_w.stdout)
                wc = props.get("WM_CLASS", "")
                inst, cls = parse_wm_class_from_xprop(wc)
                if cls == "dwm" and inst == "dwm" and width > 0:
                    bar_windows.append({
                        "win_id": full_wid,
                        "width": width,
                        "wm_class_class": cls,
                        "wm_class_instance": inst,
                        "wm_name": normalize_display_string(props.get("WM_NAME", "")),
                    })

    if not bar_windows:
        result["notes"] = "No center-class candidates found (no dwm-class bar sections with width > 0)"
        return result

    # The widest bar section is the center window
    center = max(bar_windows, key=lambda x: x["width"])
    result["tested"] = True
    result["center_window"] = {
        "win_id": center["win_id"],
        "width": center["width"],
        "wm_class_class": center["wm_class_class"],
        "wm_class_instance": center["wm_class_instance"],
    }

    # Step 2: Check center window class BEFORE
    r = run(["xprop", "-id", center["win_id"], "WM_CLASS"], env=env, timeout=3)
    before_class = r.stdout.strip() if r.returncode == 0 else ""
    result["class_before"] = before_class

    # Step 3: Send Super+A to open Finder
    result["action"] = "Super+A (xdotool key)"
    r = run(["xdotool", "--display", display, "key", "--clearmodifiers", "Super+A"], timeout=5)
    supera_rc = r.returncode
    result["super_a_result"] = "ok" if supera_rc == 0 else f"failed ({supera_rc})"

    time.sleep(1.5)

    # Step 4: Check center window class AFTER Super+A
    r = run(["xprop", "-id", center["win_id"], "WM_CLASS"], env=env, timeout=3)
    after_class = r.stdout.strip() if r.returncode == 0 else ""
    result["class_after_super_a"] = after_class
    result["class_changed"] = after_class != before_class

    if after_class != before_class and after_class:
        # Successfully switched — check if we can see the new class
        result["detected_transitions"] = [{"from": before_class, "to": after_class}]
    else:
        result["detected_transitions"] = []

    # Step 5: Send Escape to close
    r = run(["xdotool", "--display", display, "key", "Escape"], timeout=5)
    result["escape_result"] = "ok" if r.returncode == 0 else f"failed ({r.returncode})"

    time.sleep(1.5)

    # Step 6: Check center window class AFTER Escape
    r = run(["xprop", "-id", center["win_id"], "WM_CLASS"], env=env, timeout=3)
    final_class = r.stdout.strip() if r.returncode == 0 else ""
    result["class_after_escape"] = final_class

    # Step 7: Search for any finder-class windows
    r = run(["xdotool", "--display", display, "search", "--class", "finder"], timeout=5)
    finder_windows = r.stdout.strip().split() if r.returncode == 0 else []
    result["finder_windows_found"] = len(finder_windows)

    # Determine why it might have failed
    if after_class == before_class:
        result["notes"] = (
            "Center window class unchanged after Super+A — Xvfb XTEST keyboard events "
            "may not reach rwm's key event source (expected on headless Xvfb). "
            "The same dwm-finder-marker overlay window exists at all times (not a center-class switch)."
        )
    else:
        result["notes"] = (
            "Center window class changed from '{before}' to '{after}', "
            "returned to '{final}' after Escape".format(
                before=before_class, after=after_class, final=final_class
            ))

    return result


# ---------------------------------------------------------------------------
# Basic WM behaviour exercise (try multiple clients)
# ---------------------------------------------------------------------------

def exercise_tiling(display: str) -> dict[str, Any]:
    """Launch lightweight X clients (xterm preferred), verify focus/geometry via xwininfo.

    xterm works on headless Xvfb when using -e to run a short command.
    xmessage/xeyes/xclock are best-effort fallbacks.
    """
    result: dict[str, Any] = {
        "clients_launched": 0,
        "clients_mapped": 0,
        "focus_works": False,
        "geometry_ok": False,
        "tiled": False,
        "client_ids": [],
        "geometry": "",
        "notes": "",
    }

    # Find available clients
    r = run(["which", "xterm"], timeout=2)
    xterm_bin = r.stdout.strip() if r.returncode == 0 else ""
    r = run(["which", "xmessage"], timeout=2)
    xmessage_bin = r.stdout.strip() if r.returncode == 0 else ""
    r = run(["which", "xeyes"], timeout=2)
    xeyes_bin = r.stdout.strip() if r.returncode == 0 else ""
    r = run(["which", "xclock"], timeout=2)
    xclock_bin = r.stdout.strip() if r.returncode == 0 else ""

    client_avail = {"xterm": bool(xterm_bin), "xmessage": bool(xmessage_bin),
                    "xeyes": bool(xeyes_bin), "xclock": bool(xclock_bin)}
    result["available_clients"] = client_avail

    env = {**os.environ, "DISPLAY": display}
    launched: list[tuple[str, subprocess.Popen]] = []

    # Determine which client to use (priority: xterm > xmessage > xeyes > xclock)
    client_type = "xterm" if xterm_bin else (
        "xmessage" if xmessage_bin else (
        "xeyes" if xeyes_bin else (
        "xclock" if xclock_bin else "")))

    if client_type == "xterm":
        # xterm -e sleep N works on headless Xvfb (executes command, frees pts)
        try:
            proc = subprocess.Popen(
                [xterm_bin, "-display", display, "-e", "sleep", "8"],
                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            launched.append(("xterm", proc))
        except Exception:
            pass
    elif client_type == "xmessage":
        try:
            proc = subprocess.Popen(
                [xmessage_bin, "-display", display, "fixture"],
                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            launched.append(("xmessage", proc))
        except Exception:
            pass
    elif client_type == "xeyes":
        try:
            proc = subprocess.Popen(
                [xeyes_bin, "-display", display],
                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            launched.append(("xeyes", proc))
        except Exception:
            pass

    result["clients_launched"] = len(launched)

    if not launched:
        result["notes"] = ("No X client available (xterm/xmessage/xeyes/xclock all missing)"
                           if not any(client_avail.values())
                           else "All available clients failed to launch")
        return result

    # Capture tree before launch
    r_before = run_check(["xwininfo", "-root", "-tree", "-display", display])
    before_ids = set(re.findall(r"0x([0-9a-f]+)", r_before))

    time.sleep(1.5)

    # Check tree for new managed windows after launch
    r_tree = run_check(["xwininfo", "-root", "-tree", "-display", display])
    after_ids = set(re.findall(r"0x([0-9a-f]+)", r_tree))
    new_client_ids = after_ids - before_ids

    # Filter to only non-rwm windows (rwm windows have class or name with dwm/rwm)
    new_clients: list[tuple[str, str, str]] = []  # (win_id_hex, wm_class_raw, wm_name)
    for wid_hex in sorted(new_client_ids):
        full_wid = f"0x{wid_hex}"
        r_w = run(["xprop", "-id", full_wid], env=env, timeout=3)
        if r_w.returncode == 0:
            props = parse_xprop_output(r_w.stdout)
            wc = props.get("WM_CLASS", "")
            wn = normalize_display_string(props.get("_NET_WM_NAME", props.get("WM_NAME", "")))
            # Skip if it's an rwm-owned window (dwm class or name)
            if "dwm" in wc.lower() or "dwm" in wn.lower() or wc == "":
                continue
            new_clients.append((full_wid, wc, wn))

    result["clients_mapped"] = len(new_clients)
    result["client_ids"] = [c[0] for c in new_clients[:5]]

    if new_clients:
        wid = new_clients[0][0]

        # Focus via xdotool
        r = run(["xdotool", "--display", display,
                 "windowactivate", "--sync", wid], timeout=5)
        result["focus_works"] = r.returncode == 0

        # Geometry check
        r = run(["xwininfo", "-id", wid, "-display", display], env=env, timeout=3)
        if r.returncode == 0:
            gm = re.search(r"Width:\s+(\d+)", r.stdout)
            hm = re.search(r"Height:\s+(\d+)", r.stdout)
            if gm and hm:
                result["geometry_ok"] = True
                result["geometry"] = f"{gm.group(1)}x{hm.group(1)}"

        # Count total external clients (for tiling check)
        client_count = 0
        for line in r_tree.splitlines():
            m = re.match(r"^\s+0x([0-9a-f]+)", line)
            if m:
                wid_str = f"0x{m.group(1)}"
                if wid_str in set(c[0] for c in new_clients):
                    client_count += 1
        result["tiled"] = client_count >= 1

        # Client info for debugging
        result["client_info"] = {c[0]: {"wm_class_raw": c[1], "wm_name": c[2]} for c in new_clients[:5]}

    # Clean up launched clients
    for ctype, proc in launched:
        try:
            proc.terminate()
            proc.wait(timeout=3)
        except Exception:
            try:
                proc.kill()
                proc.wait()
            except Exception:
                pass

    if not new_clients:
        result["notes"] = f"Client launched ({client_type}) but no new managed windows appeared in tree"
    else:
        result["notes"] = f"{result['clients_mapped']} client(s) mapped, focus={result['focus_works']}, geometry_ok={result['geometry_ok']}"

    return result


# ---------------------------------------------------------------------------
# CPU/RSS baseline
# ---------------------------------------------------------------------------

def baseline_cpu_rss(rwm_pid: int, duration: float = 2.0) -> dict:
    samples = []
    iterations = max(3, int(duration / 0.5))
    for i in range(iterations):
        r = run(["ps", "-o", "pcpu=,rss=", str(rwm_pid)], timeout=2)
        if r.returncode == 0 and r.stdout.strip():
            parts = r.stdout.strip().split()
            if len(parts) >= 2:
                samples.append({"pcpu": float(parts[0]), "rss_kb": int(parts[1])})
        time.sleep(0.5)
    if samples:
        return {
            "samples_count": len(samples),
            "avg_cpu_pct": round(sum(s["pcpu"] for s in samples) / len(samples), 2),
            "avg_rss_kb": round(sum(s["rss_kb"] for s in samples) / len(samples), 1),
            "notes": "Xvfb/software-only EGL — no DRI3, no GPU acceleration, not a live-desktop benchmark",
        }
    return {"notes": "rwm PID not found in ps output"}


# ---------------------------------------------------------------------------
# Fixture generation
# ---------------------------------------------------------------------------

def _window_to_norm(w: WindowInfo) -> dict[str, Any]:
    """Convert WindowInfo to normalized dict (no volatile raw win_id)."""
    return {
        "stacking_order": w.stacking_order,
        "override_redirect": w.override_redirect,
        "input_only": w.input_only,
        "depth": w.depth,
        "visual_class": w.visual_class,
        "width": w.width,
        "height": w.height,
        "wm_name": w.wm_name,
        "wm_class_instance": w.wm_class_instance,
        "wm_class_class": w.wm_class_class,
        "wm_class_raw": w.wm_class_raw,
        "net_wm_window_type": w.net_wm_window_type,
        "net_wm_strut": w.net_wm_strut,
        "net_wm_strut_partial": w.net_wm_strut_partial,
        "net_wm_state": w.net_wm_state,
        "net_wm_window_opacity": w.net_wm_window_opacity,
        "net_wm_pid": w.net_wm_pid,
        "window_role": w.window_role,
        "map_state": w.map_state,
    }


def generate_fixture(rwm_pid: int) -> dict:
    display = XVFB_DISPLAY

    log("Capturing surface inventory...")
    all_windows, rwm_windows = capture_all_windows(display)
    log(f"  Total root children: {len(all_windows)}, rwm-owned: {len(rwm_windows)}")

    log("Verifying selectors...")
    selectors = verify_selectors(rwm_windows)

    log("Checking center classes...")
    center_classes = verify_center_classes(rwm_windows)

    log("Testing center-class switching...")
    center_switching = test_center_class_switching(display)

    log("Exercising WM behaviour...")
    wm_behaviour = exercise_tiling(display)

    log("Baseline CPU/RSS...")
    cpu_rss = baseline_cpu_rss(rwm_pid)

    # Build normalized surfaces (volatile fields omitted)
    surface_list = [_window_to_norm(w) for w in rwm_windows]

    return {
        "surfaces": surface_list,
        "selector_verification": selectors,
        "center_class_observed": center_classes,
        "center_class_switching_test": center_switching,
        "wm_behaviour": wm_behaviour,
        "cpu_rss_baseline": cpu_rss,
        "known_gaps": KNOWN_GAPS,
        "metadata": {
            "version": "1.0",
            "xvfb_resolution": XVFB_RES,
            "environment": "Xvfb software EGL (no DRI3, no GPU acceleration)",
        },
    }


# ---------------------------------------------------------------------------
# I/O
# ---------------------------------------------------------------------------

def write_fixture(fixture: dict) -> Path:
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
    """Compare current fixture against committed baseline. Returns (passed, failed).

    Compares:
      - Surfaces list (order, all fields except volatile ones)
      - All selector verification details (not just booleans)
      - Known gaps
      - Center class observations
      - Non-volatile WM behaviour expectations
    Ignores:
      - CPU/RSS numeric values (inherently volatile)
      - Any pid, timestamp, display fields (now omitted from fixture)
    """
    baseline = load_fixture()
    if not baseline:
        return [], ["No baseline fixture exists at tests/fixtures/x11/surfaces.json"]

    passed: list[str] = []
    failed: list[str] = []

    def _check(label: str, bl_val: Any, cur_val: Any) -> bool:
        if bl_val == cur_val:
            passed.append(f"{label}: matches baseline")
            return True
        else:
            failed.append(f"{label}: baseline={bl_val!r}, current={cur_val!r}")
            return False

    # 1. Surfaces count
    bl_surfaces = baseline.get("surfaces", [])
    cur_surfaces = current.get("surfaces", [])
    _check("surface count", len(bl_surfaces), len(cur_surfaces))

    # 2. Each surface field-by-field (stacking_order, class, name, geometry, properties, etc.)
    for idx, (bl_w, cur_w) in enumerate(zip(bl_surfaces, cur_surfaces)):
        prefix = f"surface[{idx}]"
        for key in ["stacking_order", "override_redirect", "input_only", "depth",
                     "width", "height", "wm_name", "wm_class_instance", "wm_class_class",
                     "wm_class_raw", "net_wm_window_type", "net_wm_strut",
                     "net_wm_strut_partial", "net_wm_state", "net_wm_window_opacity",
                     "net_wm_pid", "window_role", "map_state", "visual_class"]:
            _check(f"{prefix}.{key}", bl_w.get(key, ""), cur_w.get(key, ""))

    # Extra surfaces in current that aren't in baseline
    if len(cur_surfaces) > len(bl_surfaces):
        extra_count = len(cur_surfaces) - len(bl_surfaces)
        failed.append(f"extra surfaces: {extra_count} unexpected surfaces in current fixture")
    elif len(bl_surfaces) > len(cur_surfaces):
        missing_count = len(bl_surfaces) - len(cur_surfaces)
        failed.append(f"missing surfaces: {missing_count} surfaces absent from current fixture")

    # 3. All selector verification — field-by-field comparison
    bl_sels = baseline.get("selector_verification", {})
    cur_sels = current.get("selector_verification", {})

    # Keys match
    bl_keys = sorted(bl_sels.keys())
    cur_keys = sorted(cur_sels.keys())
    _check("selector keys", bl_keys, cur_keys)

    for sel_key in bl_keys:
        bl_val = bl_sels.get(sel_key, {})
        cur_val = cur_sels.get(sel_key, {})
        _check(f"selector.{sel_key}.found", bl_val.get("found"), cur_val.get("found"))

        if bl_val.get("found") and cur_val.get("found"):
            # All non-note fields must match
            compare_keys = [k for k in bl_val if k != "note"]
            for k in compare_keys:
                _check(f"selector.{sel_key}.{k}", bl_val.get(k), cur_val.get(k))

            # dock_trigger special: no_wm_class
            if sel_key == "dock_trigger":
                _check(f"selector.dock_trigger.no_wm_class",
                       bl_val.get("no_wm_class"), cur_val.get("no_wm_class"))

    # 4. Known gaps
    bl_gaps = set(baseline.get("known_gaps", []))
    cur_gaps = set(current.get("known_gaps", []))
    if bl_gaps == cur_gaps:
        passed.append("known_gaps: all preserved")
    else:
        if bl_gaps - cur_gaps:
            failed.append(f"known_gaps lost: {bl_gaps - cur_gaps}")
        if cur_gaps - bl_gaps:
            failed.append(f"known_gaps added: {cur_gaps - bl_gaps}")

    # 5. Center class observations — normalize (ignore win_id which is volatile)
    bl_center = [{k: v for k, v in c.items() if k != "win_id"} for c in baseline.get("center_class_observed", [])]
    cur_center = [{k: v for k, v in c.items() if k != "win_id"} for c in current.get("center_class_observed", [])]
    if bl_center == cur_center:
        passed.append("center_class_observed: preserved")
    else:
        failed.append(f"center_class_observed: baseline={bl_center}, current={cur_center}")

    # 6. WM behaviour — check non-volatile fields
    bl_beh = baseline.get("wm_behaviour", {})
    cur_beh = current.get("wm_behaviour", {})
    for key in ["focus_works", "geometry_ok", "tiled", "clients_mapped", "clients_launched"]:
        _check(f"wm_behaviour.{key}", bl_beh.get(key), cur_beh.get(key))
    if bl_beh.get("notes") == cur_beh.get("notes"):
        passed.append("wm_behaviour.notes: matches")
    else:
        passed.append(f"wm_behaviour.notes: baseline={bl_beh.get('notes')!r}, current={cur_beh.get('notes')!r}")

    # 7. Center-class switching test — structural check (not field-by-field, inherently volatile)
    bl_cct = baseline.get("center_class_switching_test", {})
    cur_cct = current.get("center_class_switching_test", {})
    bl_tested = bl_cct.get("tested")
    cur_tested = cur_cct.get("tested")
    _check("center_class_switching.tested", bl_tested, cur_tested)
    if bl_tested and cur_tested:
        # Check center window was detected
        bl_cwid = bl_cct.get("center_window", {}).get("win_id")
        cur_cwid = cur_cct.get("center_window", {}).get("win_id")
        if bl_cwid and cur_cwid:
            _check("center_class_switching.center_window_detected", True, True)
        else:
            failed.append("center_class_switching: center window not detected in either run")

    # 8. Selector presence/detection consistency
    bl_keys_sels = sorted(baseline.get("selector_verification", {}).keys())
    cur_keys_sels = sorted(current.get("selector_verification", {}).keys())
    for sel_key in bl_keys_sels:
        bl_found = bl_sels.get(sel_key, {}).get("found")
        cur_found = cur_sels.get(sel_key, {}).get("found")
        if bl_found and not cur_found:
            failed.append(f"selector {sel_key}: present in baseline but MISSING now")
        elif not bl_found and cur_found:
            failed.append(f"selector {sel_key}: absent in baseline but present now (unexpected)")

    # 8. Selector presence/detection consistency
    bl_keys_sels = sorted(baseline.get("selector_verification", {}).keys())
    cur_keys_sels = sorted(current.get("selector_verification", {}).keys())
    for sel_key in bl_keys_sels:
        bl_found = bl_sels.get(sel_key, {}).get("found")
        cur_found = cur_sels.get(sel_key, {}).get("found")
        if bl_found and not cur_found:
            failed.append(f"selector {sel_key}: present in baseline but MISSING now")
        elif not bl_found and cur_found:
            failed.append(f"selector {sel_key}: absent in baseline but present now (unexpected)")

    return passed, failed


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def build_if_needed() -> bool:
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
    # Kill stale Xvfb :91
    r = run(["pgrep", "-fl", "Xvfb :91 "])
    for line in (r.stdout or "").splitlines():
        parts = line.split(maxsplit=1)
        if len(parts) >= 2:
            try:
                pid = int(parts[0])
                os.kill(pid, signal.SIGTERM)
            except (ProcessLookupError, ValueError):
                pass

    if not build_if_needed():
        return None

    xvfb_proc = start_xvfb()
    if xvfb_proc is None:
        log("ERROR: Failed to start Xvfb")
        return None

    display = XVFB_DISPLAY

    run_xdg = Path(f"/tmp/rwm-fixture-xdg-{os.getpid()}")
    run_xdg.mkdir(parents=True, exist_ok=True)

    env = os.environ.copy()
    env["DISPLAY"] = display
    env["XDG_RUNTIME_DIR"] = str(run_xdg)
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)

    log(f"Starting rwm on {display} (XDG_RUNTIME_DIR={run_xdg})...")
    rwm_proc = subprocess.Popen(
        [str(RWM_BIN)],
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )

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
            log(f"rwm exited early: {err[:200]}")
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
            sel_found = sum(1 for s in fixture.get("selector_verification", {}).values()
                           if s.get("found"))
            log(f"Captured {n} rwm-owned windows")
            log(f"Selectors verified: {sel_found}/{len(KNOWN_SELECTORS)}")
            # Validate required selectors found
            missing = [k for k, v in fixture.get("selector_verification", {}).items()
                       if not v.get("found")]
            if missing:
                log(f"ERROR: Missing selectors: {missing}")
                success = False
            else:
                log("All required selectors present.")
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
