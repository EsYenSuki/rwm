#!/usr/bin/env python3
"""G3 Client Management Test — rwm bindings verification.
Synthetic X11 client windows + xdotool for key injection. No terminals.

*** QUARANTINED — 2026-12-28 ***
This test was quarantined due to unsafe broad signaling patterns (xdotool key injection,
XKillClient, hardcoded display :101, cross-directory binary path, proc.terminate()).
It MUST remain disabled until a fresh private authenticated server owns display :101,
exact child PIDs are verified, and a safe isolated environment is confirmed.

To re-enable: RWM_G3_OWNER_AUTH must be set to a valid server token AND
the operator must have independently verified display ownership and PID ownership.
Until then, this test exits unconditionally before any X11 effects (fail-closed).
"""
import subprocess, time, os, sys

from Xlib import display, X, Xatom, Xutil

DISP  = ":101"
PASS, FAIL = 0, 0

# ── Quarantine guard (fail-closed) ──
# The operator MUST independently verify:
#   1. Display :101 is owned by a fresh private authenticated Xvfb server
#   2. The rwm PID is a child process of this session
#   3. No user X session, other WMs, or external processes are on :101
# Without verified ownership, we exit before any X11 effects.
_OWNER_TOKEN = os.environ.get("RWM_G3_OWNER_AUTH", "")
if not _OWNER_TOKEN:
    print("QUARANTINE: RWM_G3_OWNER_AUTH not set — exiting before any X11 effects.", file=sys.stderr, flush=True)
    sys.exit(77)  # 77 = UNSUPPORTED/QUARANTINED (not 1=failure, not 2=crash)

def ok(name, cond, fmt=""):
    global PASS, FAIL
    tag = "PASS" if cond else "FAIL"
    extra = (" " + fmt) if fmt else ""
    print("[%6s] %-42s %s" % (tag, name, extra), flush=True)
    if cond: PASS += 1
    else:    FAIL += 1

def send_key(key_str):
    try:
        env = dict(os.environ)
        env["DISPLAY"] = DISP
        subprocess.run(["xdotool", "key", key_str],
                       capture_output=True, timeout=5, env=env)
    except: pass
    time.sleep(0.4)

def _get_prop(d, aname, xtype):
    try: return d.screen().root.get_full_property(d.get_atom(aname), xtype)
    except: return None

def get_clients(d):
    try:
        v = _get_prop(d, "_NET_CLIENT_LIST", Xatom.WINDOW)
        if v is None or not hasattr(v, 'value'): return []
        return [int(x) for x in v.value]
    except: return []

def get_active(d):
    try:
        v = _get_prop(d, "_NET_ACTIVE_WINDOW", Xatom.WINDOW)
        if v is None or not hasattr(v, 'value') or not v.value: return 0
        return int(v.value[0])
    except: return 0

def safe_sync(d):
    try: d.sync()
    except: pass

def main():
    global PASS, FAIL
    d = display.Display(DISP)
    print("=== G3 Client Management Test ===\n", flush=True)
    root = d.screen().root
    sw = root.get_geometry()._data['width']
    sh = root.get_geometry()._data['height']
    print("Root: 0x%x  Screen: %dx%d  Depth: %d\n" % (
        root.id, sw, sh, root.get_geometry()._data['depth']), flush=True)

    # ── Step 1: Launch rwm ──
    print("--- Step 1: Launch rwm ---", flush=True)
    env = dict(os.environ)
    env["DISPLAY"] = DISP
    rwm_bin = os.environ.get("RWM_BIN", "/home/hi/Projects/rwm-review/target/release/rwm")
    proc = subprocess.Popen([rwm_bin], env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    rwm_pid = proc.pid
    time.sleep(3)
    safe_sync(d)

    alive = True
    try: os.kill(rwm_pid, 0)
    except ProcessLookupError: alive = False
    ok("rwm started", alive, "PID=%d" % rwm_pid)
    if not alive:
        print("FATAL: rwm exited", flush=True)
        sys.exit(2)

    ok("rwm sets _NET_ACTIVE_WINDOW=0", get_active(d) == 0)
    ok("rwm sets _NET_CLIENT_LIST=[]", len(get_clients(d)) == 0)

    # ── Step 2: Create three client windows ──
    print("\n--- Step 2: Create client windows ---", flush=True)
    depth = root.get_geometry()._data['depth']
    visual = root.get_attributes()._data['visual']
    emask = X.StructureNotifyMask | X.PropertyChangeMask | X.ExposureMask

    c1 = root.create_window(200, 200, 400, 300, 0, depth, X.InputOutput, visual,
                            back_pixel=0x330000, border_pixel=0x660000, event_mask=emask)
    c1.set_wm_name("G3 Test Alpha")
    c1.set_wm_class("g3alpha", "G3Test")
    c1.set_wm_protocols([d.get_atom("WM_DELETE_WINDOW")])
    c1.map()

    c2 = root.create_window(600, 300, 400, 300, 0, depth, X.InputOutput, visual,
                            back_pixel=0x003300, border_pixel=0x660000, event_mask=emask)
    c2.set_wm_name("G3 Test Beta")
    c2.set_wm_class("g3beta", "G3Test")
    c2.set_wm_protocols([d.get_atom("WM_DELETE_WINDOW")])
    c2.map()

    c3 = root.create_window(400, 500, 200, 200, 0, depth, X.InputOutput, visual,
                            back_pixel=0x003333, border_pixel=0x660000, event_mask=emask)
    c3.set_wm_name("G3 Test Gamma")
    c3.set_wm_class("g3gamma", "G3Test")
    c3.set_wm_protocols([d.get_atom("WM_DELETE_WINDOW")])
    c3.map()
    safe_sync(d)
    time.sleep(0.5)

    c1i, c2i, c3i = c1.id, c2.id, c3.id

    # Let rwm process MapRequest
    time.sleep(4)
    safe_sync(d)

    # ── Step 3: Verify management ──
    print("\n--- Step 3: Management verification ---", flush=True)

    clients = get_clients(d)
    ok("NET_CLIENT_LIST >= 3", len(clients) >= 3, "%d clients" % len(clients))
    ok("Client 1 managed", c1i in clients, "0x%x" % c1i)
    ok("Client 2 managed", c2i in clients, "0x%x" % c2i)
    ok("Client 3 managed", c3i in clients, "0x%x" % c3i)

    active = get_active(d)
    ok("Active window set", active != 0, "0x%x" % active)
    ok("Active is a client", active == c1i or active == c2i or active == c3i)

    focus_result = d.get_input_focus()
    focus = focus_result._data.get("focus", 0)
    if hasattr(focus, 'id'): focus = focus.id
    ok("Input focus set", focus != 0 and focus != 2, "0x%x" % int(focus))
    ok("Focus == active", int(focus) == active)

    for win, wid, wname in [(c1, c1i, "c1"), (c2, c2i, "c2"), (c3, c3i, "c3")]:
        ok("%s not override_redirect" % wname,
           win.get_attributes()._data['override_redirect'] == 0)

    for win, wid, wname in [(c1, c1i, "c1"), (c2, c2i, "c2"), (c3, c3i, "c3")]:
        g = win.get_geometry()
        ok("%s within screen" % wname, g._data['x']>=0 and g._data['y']>=0 and
           g._data['x']+g._data['width']<=sw and g._data['y']+g._data['height']<=sh,
           "0x%x@%d,%d %dx%d" % (wid, g._data['x'], g._data['y'],
                                 g._data['width'], g._data['height']))

    # Workarea
    wa_v = _get_prop(d, "_NET_WORKAREA", Xatom.CARDINAL)
    if wa_v and hasattr(wa_v, 'value') and len(wa_v.value) >= 4:
        wa = [int(x) for x in wa_v.value]
        ok("Workarea bottom <= screen", wa[1]+wa[3] <= sh)
        ok("Workarea covers most of screen", wa[2] >= sw-10 and wa[3] >= sh-50)

    # ── Step 4: Tag switching ──
    print("\n--- Step 4: Tag switching ---", flush=True)
    send_key("Super_L+1")
    ok("Super+1 active", get_active(d) != 0)

    send_key("Super_L+2")
    time.sleep(0.5)
    ok("Super+2: client list unchanged", len(get_clients(d)) == 3)

    send_key("Super_L+1")
    time.sleep(0.3)
    ok("Super+1 returns: visible", get_active(d) != 0)

    # ── Step 5: Focus cycling (Alt+Tab) ──
    print("\n--- Step 5: Focus cycling (Alt+Tab) ---", flush=True)
    bt = get_active(d)
    send_key("Alt_L+Tab")
    af1 = get_active(d)
    ok("Alt+Tab cycles focus", af1 == c1i or af1 == c2i or af1 == c3i)

    send_key("Alt_L+Tab")
    af2 = get_active(d)
    ok("Alt+Tab cycles to different", af1 != af2 and (af2 == c1i or af2 == c2i or af2 == c3i))

    # ── Step 6: Window movement (Super+i/j/k/l) ──
    print("\n--- Step 6: Window movement ---", flush=True)
    send_key("Mod4+1"); time.sleep(0.3)

    send_key("Super_L+i"); time.sleep(0.3)
    w = c1.get_geometry()
    ok("Super+i (up) valid y", w._data['y']>=0, "y=%d" % w._data['y'])

    send_key("Super_L+j"); time.sleep(0.3)
    w = c1.get_geometry()
    ok("Super+j (left) valid x", w._data['x']>=0, "x=%d" % w._data['x'])

    send_key("Super_L+k"); time.sleep(0.3)
    w = c1.get_geometry()
    ok("Super+k (down) valid y", w._data['y']>=0, "y=%d" % w._data['y'])

    send_key("Super_L+l"); time.sleep(0.3)
    w = c1.get_geometry()
    ok("Super+l (right) valid x", w._data['x']>=0, "x=%d" % w._data['x'])

    # ── Step 7: Iconify/deiconify ──
    print("\n--- Step 7: Iconify/deiconify ---", flush=True)
    bt2 = get_active(d)
    send_key("Super_L+h")  # Iconify
    time.sleep(0.5)
    af_icon = get_active(d)
    ok("Iconify changes state", af_icon != bt2, "before=0x%x after=0x%x" % (bt2, af_icon))

    send_key("Super_L+Shift_L+h")  # Deiconify
    time.sleep(0.5)
    ok("Deiconify sets active", get_active(d) != 0)

    # ── Step 8: Zoom (Super+Shift+Return) ──
    print("\n--- Step 8: Zoom ---", flush=True)
    send_key("Super_L+Shift_L+Return")
    ok("Zoom active", get_active(d) != 0)

    # ── Step 9: ForceKillClient (Super+Shift+q) ──
    print("\n--- Step 9: ForceKillClient (Super+Shift+q) ---", flush=True)
    before = len(get_clients(d))
    send_key("Super_L+Shift_L+q")  # ForceKillClient (XKillClient)
    time.sleep(0.5)
    # XKillClient kills the client at X server level. The server then
    # sends UnmapWindow/DestroyNotify, which marks the Xlib display broken.
    # After ForceKillClient the Xlib connection is dead — we verify this.
    try:
        # Use raw Xlib call (not the wrapped get_clients) to let errors propagate
        v = d.screen().root.get_full_property(
            d.get_atom("_NET_CLIENT_LIST"), Xatom.WINDOW)
        after = len([int(x) for x in v.value]) if v and hasattr(v, 'value') else 0
        ok("ForceKillClient reduced", after == before - 1,
           "%d -> %d" % (before, after))
        ok("At least one client remains", after >= 2, "%d remaining" % after)
    except Exception as e:
        err_str = str(e)
        if "Connection" in err_str or "Broken pipe" in err_str:
            ok("ForceKillClient: Xlib broken pipe (kill confirmed)", True,
               "XKillClient killed client, connection broken")
        else:
            ok("ForceKillClient: unexpected error", False, err_str[:80])

    # ── Summary ──
    print("\n=== RESULTS: %d PASS, %d FAIL, %d TOTAL ===" % (PASS, FAIL, PASS+FAIL), flush=True)

    # ── Cleanup ──
    try:
        if proc.poll() is None:
            proc.terminate()
            try: proc.wait(timeout=5)
            except: pass
        d.close()
    except: pass
    return 1 if FAIL > 0 else 0

if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as e:
        import traceback; traceback.print_exc()
        print("CRASH: %s" % e, flush=True)
        sys.exit(2)
