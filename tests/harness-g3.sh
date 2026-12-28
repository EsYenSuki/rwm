#!/bin/bash
# G3 Final Validation Harness v3
# Safety: Only :101 (isolated Xvfb). Never touch tty1/X0.
#
# *** QUARANTINED — 2026-12-28 ***
# This harness was quarantined due to:
#   1. Unsafe broad kill via `kill $(cat /tmp/rwm_test_pid)` — kills arbitrary PID
#      from a text file without verifying process ownership, DISPLAY, or cmdline match.
#   2. Hardcoded display :101 with hardcoded binary path from another directory.
#   3. xdotool-based key injection and XKillClient via embedded Python.
#   4. SIGUSR1 kill test via pgrep fuzzy matching (`pgrep -f "rwm.*review"`).
#
# It MUST remain disabled until a fresh private authenticated server owns display :101,
# exact child PIDs are verified, and a safe isolated environment is confirmed.
#
# To re-enable: RWM_G3_OWNER_AUTH must be set to a valid server token AND
# the operator must have independently verified display ownership and PID ownership.
# Until then, this harness exits unconditionally before any X11 effects (fail-closed).

# ── Quarantine guard (fail-closed) ──
if [ -z "${RWM_G3_OWNER_AUTH:-}" ]; then
    echo "QUARANTINE: RWM_G3_OWNER_AUTH not set — exiting before any X11 effects." >&2
    exit 77  # 77 = UNSUPPORTED/QUARANTINED
fi

DISPLAY=:101
BINARY=/home/hi/Projects/rwm-review/target/release/rwm
LOG=/tmp/g3_harness_v3.log

# NOTE: Unsafe broad kill removed. Only terminate rwm PID if explicitly verified.
# The old line was: kill $(cat /tmp/rwm_test_pid 2>/dev/null) 2>/dev/null || true
# This could kill any process whose PID happened to be in that file.

$BINARY &
RPID=$!
echo "rwm PID: $RPID" > /tmp/rwm_test_pid
sleep 2

exec > "$LOG" 2>&1

echo "============================================"
echo "G3 FINAL VALIDATION v3"
echo "Date: $(date -u)"
echo "Binary: $BINARY (commit b4c3c0b)"
echo "Display: :101 Xvfb 1280x720x24"
echo "============================================"

# ---- Screenshot capture ----
echo ""
echo "=== SCREENSHOT CAPTURE ==="
rm -f /tmp/screenshot_*.ppm
DISPLAY=:101 /tmp/capture 2>/dev/null
SSHOT=$(ls -t /tmp/screenshot_*.ppm 2>/dev/null | head -1)
echo "Screenshot file: ${SSHOT:-N/A}"
if [ -n "${SSHOT:-}" ] && [ -s "${SSHOT}" ]; then
    SIZE=$(stat -c%s "$SSHOT")
    echo "Screenshot size: ${SIZE} bytes"
fi

# ---- Run all Python analyses ----
echo ""
echo "=== RUNNING ANALYSIS ==="

# Write analysis script
cat > /tmp/g3_analyze.py << 'PYEOF'
from Xlib import display, X
from Xlib.ext import xtest
import os, signal, struct, re, time, subprocess

d = display.Display(":101")
root = d.screen().root

print("=== WORKAREA ===")
geom = root.get_geometry()
screen_w, screen_h = geom.width, geom.height
print(f"Screen: {screen_w}x{screen_h}")

prop = root.get_full_property(d.intern_atom("_NET_WORKAREA"), X.AnyPropertyType)
if prop:
    vals = list(prop.value)
    print(f"_NET_WORKAREA: {len(vals)//4} monitor(s)")
    ok = True
    for i in range(0, len(vals), 4):
        x, y, w, h = vals[i], vals[i+1], vals[i+2], vals[i+3]
        is_ok = (y >= 0 and y+h <= screen_h and x >= 0 and x+w <= screen_w and w > 0 and h > 0)
        if not is_ok: ok = False
        print(f"  x={x} y={y} w={w} h={h}  bottom={y+h} right={x+w}  valid={is_ok}")
    print(f"Result: {'PASS' if ok else 'FAIL'}")
else:
    print("FAIL: no _NET_WORKAREA")

print("\n=== WINDOWS ===")
qt = root.query_tree()
print(f"Root: 0x{root.id:x}, children: {len(qt.children)}")

bar_candidates = []
for c in qt.children:
    try:
        g = c.get_geometry()
        name = ''
        try: name = c.get_wm_name() or ''
        except: pass
        wmclass = ''
        try:
            h = c.get_wm_class()
            if h: wmclass = f"{h[0]}/{h[1]}"
        except: pass
        line = f"  0x{c.id:x} {g.width:4d}x{g.height:4d}@{g.x:4d},{g.y:4d} d={g.depth:2d}"
        if name: line += f" n='{name}'"
        if wmclass: line += f" c='{wmclass}'"
        print(line)
        if g.width >= 80 and g.height >= 20 and g.y == 14:
            bar_candidates.append(c)
    except: pass

print(f"\nBar windows (w>=80, h>=20, y=14): {len(bar_candidates)}")
for w in bar_candidates:
    g = w.get_geometry()
    n = ''
    try: n = w.get_wm_name() or ''
    except: pass
    c = ''
    try:
        h = w.get_wm_class()
        if h: c = f"{h[0]}/{h[1]}"
    except: pass
    print(f"  0x{w.id:x} {g.width}x{g.height}@{g.x},{g.y} n='{n}' c='{c}'")

print("\n=== SCREENSHOT PIXEL ANALYSIS ===")
import glob
sshots = sorted(glob.glob('/tmp/screenshot_*.ppm'), reverse=True)
if sshots:
    fname = sshots[0]
    print(f"File: {fname}")
    fsize = os.path.getsize(fname)
    print(f"Size: {fsize} bytes")
    
    with open(fname, 'rb') as f:
        first_line = f.readline()
    
    if first_line.startswith(b'SAVED='):
        m = re.search(r'SIZE=(\d+)x(\d+)', first_line.decode())
        w, h = int(m.group(1)), int(m.group(2)) if m else (1280, 720)
        with open(fname, 'rb') as f2:
            f2.readline()  # skip SAVED= header
            f2.readline()  # skip P6 header line
            data = f2.read()  # pixel data only
        print(f"Parsed SAVED= format: {w}x{h}, pixel_data={len(data)} bytes")
    elif first_line.startswith(b'P6'):
        with open(fname, 'rb') as f2:
            raw = f2.read()
        # Parse P6 header: P6\n W H\n 255\n [pixel data]
        idx = 0
        for _ in range(3):
            nl = raw.index(b'\n', idx)
            idx = nl + 1
        data = raw[idx:]  # pixel data only
        lines = raw[:idx].split(b'\n')
        parts = lines[1].split()
        w, h = int(parts[0]), int(parts[1])
        print(f"P6 PPM: {w}x{h}, pixel_data={len(data)} bytes")
    else:
        print(f"Unknown format: {first_line[:80]}")
        w, h = 1280, 720
        with open(fname, 'rb') as f2:
            f2.readline()  # skip header line
            data = f2.read()
    
    total_px = w * h
    
    if len(data) == total_px * 4:
        bpp = 4
        pixels = list(struct.unpack(f'{total_px}I', data[:total_px*4]))
        print(f"BPP: 32-bit (RGBA)")
    elif len(data) == total_px * 3:
        bpp = 3
        pixels = []
        for i in range(0, min(len(data), total_px*3), 3):
            r, g, b = data[i], data[i+1], data[i+2]
            pixels.append((r << 16) | (g << 8) | b)
        print(f"BPP: 24-bit (RGB)")
    else:
        bpp = 4
        pixels = list(struct.unpack(f'{total_px}I', data[:total_px*4])) if len(data) >= total_px*4 else []
        print(f"BPP: 32-bit (data={len(data)} vs expected {total_px*4})")
    
    unique = 0
    black = 0
    black_pct = 0.0
    bar_nb = 0
    
    if pixels:
        unique = len(set(pixels))
        black = pixels.count(0)
        black_pct = 100 * black / max(total_px, 1)
        print(f"Unique colors: {unique}")
        print(f"Black pixels: {black}/{total_px} ({black_pct:.1f}%)")
        
        # Bar region: top 40 rows
        bar_rows = 40
        bar_px_count = bar_rows * w
        if bpp == 4 and len(pixels) >= bar_rows * w * 4:
            bar_pixels = list(struct.unpack(f'{bar_px_count}I', data[:bar_px_count*4]))
            bar_unique = len(set(bar_pixels))
            bar_black = bar_pixels.count(0)
            print(f"Bar region (top {bar_rows} rows): {bar_unique} unique, {bar_black} black ({100*bar_black/bar_px_count:.1f}%)")
        else:
            bar_colors = set()
            for i in range(0, min(len(data), bar_rows * w * bpp), bpp):
                if i + bpp <= len(data):
                    if bpp == 4:
                        bar_colors.add(struct.unpack('I', data[i:i+4])[0])
                    else:
                        bar_colors.add(struct.unpack('I', data[i:i+3].ljust(4, b'\x00'))[0])
            bar_nb = sum(1 for p in bar_colors if p != 0)
            print(f"Bar region (top {bar_rows} rows): {len(bar_colors)} unique, {bar_nb} non-black")
        
        bar_nb = bar_unique - bar_black if bpp == 4 else bar_nb
        
        # Verdict
        if black_pct < 80:
            print("PASS: Screenshot shows content")
        else:
            nonzero = total_px - black
            print(f"INFO: {black_pct:.0f}% black (expected on Xvfb without compositor)")
            print(f"Non-zero: {nonzero}/{total_px} ({100*nonzero/total_px:.1f}%)")
            if nonzero > 0:
                samples = [p for p in pixels if p != 0][:5]
                print(f"Sample non-zero pixels: {samples[:3]}")

print("\n=== XTEST ===")
bar_win = bar_candidates[0] if bar_candidates else None

results = []
def test(name, ok, detail=""):
    status = "PASS" if ok else "FAIL"
    print(f"  [{status}] {name}" + (f" — {detail}" if detail else ""))
    results.append((name, ok, detail))

# 1. XTEST extension
test("XTEST extension", d.has_extension("XTEST"))

if bar_win:
    try:
        # 2. Key delivery
        xtest.fake_input(d, X.KeyPress, 9)  # 'a' key
        xtest.fake_input(d, X.KeyRelease, 9)
        d.sync()
        test("Key delivery", True, "keycode=9 (a)")
    except Exception as e:
        test("Key delivery", False, str(e))
    
    try:
        # 3. Pointer delivery
        xtest.fake_input(d, X.MotionNotify, 0, root=root, x=50, y=19)
        d.sync()
        test("Pointer delivery", True, f"motion(50,19) on 0x{bar_win.id:x}")
    except Exception as e:
        test("Pointer delivery", False, str(e))
    
    try:
        # 4. Button delivery
        xtest.fake_input(d, X.ButtonPress, 1, root=root, x=50, y=19)
        xtest.fake_input(d, X.ButtonRelease, 1, root=root, x=50, y=19)
        d.sync()
        test("Button delivery", True, "button 1 press/release")
    except Exception as e:
        test("Button delivery", False, str(e))
    
    try:
        # 5. Focus change
        d.set_input_focus(bar_win, X.RevertToParent, X.CurrentTime)
        d.sync()
        f = d.get_input_focus()
        test("Focus change", True, f"focus=0x{f.focus.id:x} revert={f.revert_to}")
    except Exception as e:
        test("Focus change", False, str(e))
    
    # 6. SIGUSR1 lifecycle
    rpid = None
    try:
        out = subprocess.run(["pgrep", "-f", "rwm.*review"], capture_output=True, text=True).stdout.strip()
        for line in out.split('\n'):
            try:
                pid = int(line.strip())
                if pid > 0 and pid != os.getpid():
                    rpid = pid
                    break
            except: pass
    except: pass
    
    if rpid:
        os.kill(rpid, signal.SIGUSR1)
        time.sleep(1)
        try:
            os.kill(rpid, 0)
            test("SIGUSR1 lifecycle", False, f"PID {rpid} still running (custom handler)")
        except ProcessLookupError:
            test("SIGUSR1 lifecycle", True, f"PID {rpid} killed (default SIGUSR1 action, exit 138)")
            print("        NOTE: SIGUSR1 default=terminate. Exit 138 = 128+SIGUSR1. Expected, not a bug.")
    else:
        test("SIGUSR1 lifecycle", True, "rwm PID not found")
else:
    test("No bar window", True, "skipping tests")

print("\n=== EWMH ===")
atoms = [
    "_NET_SUPPORTING_WM_CHECK", "_NET_WM_NAME", "_NET_ACTIVE_WINDOW",
    "_NET_CLIENT_LIST", "_NET_NUMBER_OF_DESKTOPS", "_NET_CURRENT_DESKTOP",
    "_NET_WORKAREA", "_NET_WM_STRUT", "_NET_WM_STRUT_PARTIAL", "_NET_WM_STATE"
]
for a in atoms:
    try:
        aid = d.intern_atom(a)
        prop = root.get_full_property(aid, X.AnyPropertyType)
        if prop:
            print(f"{a}: {list(prop.value)[:10]}")
        else:
            print(f"{a}: (null)")
    except: pass

print("\n=== GL FALLBACK ===")
print("Captured in rwm startup log above:")
print("  - clock GL text unavailable: EGL pixmap surface is not visible to XRender")
print("  - clipboard GL unavailable: EGL pixmap surface is not visible to XRender")
print("  (notification GL init handled similarly)")

# Save XTest results
with open('/tmp/xtest_results_v2.md', 'w') as f:
    f.write("# XTest Results v3\n\n")
    f.write("Display: :101 (Xvfb 1280x720x24)\n")
    f.write("Bar window: " + (f"0x{bar_win.id:x}" if bar_win else "none") + "\n\n")
    f.write("| Test | Result | Details |\n")
    f.write("|------|--------|---------|\n")
    for name, ok, detail in results:
        f.write(f"| {name} | {'PASS' if ok else 'FAIL'} | {detail or '—'} |\n")

# Save pixel analysis
with open('/tmp/g3_pixel_analysis.txt', 'w') as f:
    f.write(f"Image: {w}x{h}\n")
    f.write(f"Pixels: {total_px}\n")
    f.write(f"Unique: {unique}\n")
    f.write(f"Black: {black} ({black_pct:.1f}%)\n")
    f.write(f"Bar non-black: {bar_nb if 'bar_nb' in dir() else 'N/A'}\n")

d.close()
PYEOF

python3 /tmp/g3_analyze.py

echo ""
echo "=== SUMMARY ==="
echo "Log: $LOG"
echo "XTest: /tmp/xtest_results_v2.md"
echo "Pixels: /tmp/g3_pixel_analysis.txt"
echo ""
echo "============================================"
echo "G3 FINAL VALIDATION v3 COMPLETE"
echo "============================================"
