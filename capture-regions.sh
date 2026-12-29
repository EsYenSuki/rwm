#!/bin/bash
# Screenshot capture helper for visual regression testing.
# CAPTURES ONLY: narrow safe regions of the bar area.
# NO clipboard access, NO media commands, NO sensitive content.
#
# Usage: ./capture-regions.sh <scene>
#   Scenes: finder-open, mpris-playing, mpris-paused, mpris-expanded,
#           clipboard-open, notification-show, notification-history, settled
#
# Saves to: /tmp/rwm-vreg/<scene>/<N>.png  (timestamped sequence)
# Also saves diff pairs if both old and fixed builds exist.

SCENE="${1:-settled}"
BASE="/tmp/rwm-vreg"
NOW=$(date +%Y%m%d_%H%M%S)
OUT="$BASE/${SCENE}/${NOW}"
mkdir -p "$OUT"

# Bar region — adjust coordinates based on your actual screen setup.
# This is a conservative capture of the top bar strip only.
# Modify X,Y,W,H to match your monitor layout.
X=0
Y=0
W=1920
H=76

# Also capture a slightly larger region for centered popups (finder/notification)
X2=200
Y2=0
W2=1200
H2=500

echo "Capturing scene: $SCENE"
echo "Bar region: x=$X y=$Y w=$W h=$H"
echo "Popup region: x=$X2 y=$Y2 w=$W2 h=$H2"
echo "Output: $OUT"

# Capture bar strip
sleep 0.5
# Use import from ImageMagick or xwd/xwd2png — adjust as needed on your system
if command -v import &>/dev/null; then
    import -window root -crop ${W}x${H}+${X}+${Y} "$OUT/bar_${SCENE}.png" 2>/dev/null
    import -window root -crop ${W2}x${H2}+${X2}+${Y2} "$OUT/popup_${SCENE}.png" 2>/dev/null
elif command -v scrot &>/dev/null; then
    scrot -a $X,$Y,$W,$H "$OUT/bar_${SCENE}.png" 2>/dev/null
    scrot -a $X2,$Y2,$W2,$H2 "$OUT/popup_${SCENE}.png" 2>/dev/null
elif command -v grim &>/dev/null; then
    grim -g "${X},${Y},${W},${H}" "$OUT/bar_${SCENE}.png" 2>/dev/null
    grim -g "${X2},${Y2},${W2},${H2}" "$OUT/popup_${SCENE}.png" 2>/dev/null
else
    echo "ERROR: No screenshot tool found (try install imagemagick, scrot, or grim)"
    exit 1
fi

echo "Captured: $OUT/bar_${SCENE}.png $OUT/popup_${SCENE}.png"
echo ""
echo "To trigger repeated captures for flicker analysis, run:"
echo "  for i in $(seq 1 20); do sleep 0.1; bash $0 ${SCENE}_seq_$i; done"
echo ""
echo "When done, compare with:"
echo "  compare -metric AE old_bar_${SCENE}.png fixed_bar_${SCENE}.png diff_${SCENE}.png"
echo "  # or use: identify -verbose old_bar_${SCENE}.png fixed_bar_${SCENE}.png"
