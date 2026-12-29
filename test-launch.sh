#!/bin/sh
# Launch script for the fixed release built from fix/vulkan-regressions branch.
# Based on user's hi-rwm-build-kjYDcz/client.sh — this is a working copy only.
# DO NOT modify ~/.xinitrc or the active X session.
# User must manually execute:  /home/hi/Projects/rwm-fix-vulkan/test-launch.sh
#
# To launch:
#   1. Ensure no existing rwm process is running
#   2. Source env (or just exec from a tty or separate X session)
#   3. Launch with:  exec /home/hi/Projects/rwm-fix-vulkan/test-launch.sh
#
# Screenshots for visual regression:
#   Use the capture script below AFTER manual launch to capture test regions only.

export XDG_SESSION_TYPE=x11
export DESKTOP_SESSION=dwm
export XCURSOR_THEME=Bibata-Modern-Ice
export XCURSOR_SIZE=22
export GTK_THEME=catppuccin-mocha-teal-standard+default
export QT_QPA_PLATFORMTHEME=qt6ct

xrdb merge ~/.Xresources

# Launch rwm from the fixed build directory with --vulkan flag
exec /home/hi/Projects/rwm-fix-vulkan/target/release/rwm --vulkan
