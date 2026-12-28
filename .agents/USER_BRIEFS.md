# Wiki user briefs (verbatim where available)

Checked `/home/hi/llm-wiki/wiki/index.md`, `wiki/log.md`, and `raw/rwm/*.md` via wiki Query workflow on 2026-12-28. No wiki file contains the current unified-RWM/Phase-1 brief verbatim. Prior user briefs found in raw/ are recorded below verbatim; do not treat them as superseding the current user instructions.

## Raw: `raw/rwm/wayland-compositor-completion-requirements.md` lines 9–15

> Ok good next can you fomplet this project like continue to implement full windows management popup support and systray menu support like xserver and full mouse pointer and make it can run drm mode do the always direct scanout if possible
>
> everything that it have in xserver
>
> and for direct scanout i structly want it work with my gpu if game uncap fps it will stricly uncap and allow tearing vblank event driver base make whatever lowest latency as possible lower the buffer or some low level stuff to low latency if fullscree ( direct scanout )+ no vsync in game
>
> test by your self and save it in wiki what makeing what done what next

Source: `/home/hi/llm-wiki/raw/rwm/wayland-compositor-completion-requirements.md`; article `wiki/rwm/wayland-compositor-completion.md`.

## Raw: `raw/rwm/wayland-effects-port-requirements.md` lines 7–10

> 1 this rwm already have everything setup but for xserver i wnat you to port to wayland when run --wayland-gl
> 2 all bar is implmented now
> 3 next port the compositor effect by see reference config from /home/hi/.config/mango/config.conf and custom effect from my picom patch /home/hi/Projects/picom it have what normal picom dont have
> 4 see in picom.conf and apply effect for bar too like liquidglass but how to match it? > see in xserver code what each bar get class or net atom and see in picom.conf to what each net atom or class get effect and what that effect doing see in my picom patch to rewrite in wayland compositor

Source: `/home/hi/llm-wiki/raw/rwm/wayland-effects-port-requirements.md`; article `wiki/rwm/wayland-effects-port.md`.

Note: current user instructions supersede the old config path for this task: `PICOM_CONFIG_PATH=/home/hi/.config/AnDWM/scripts/picom.conf` (authoritative, supplied 2026-12-28). `PICOM_SOURCE_PATH=/home/hi/Projects/picom`, `SHADER_PATH=none`, `OPTIONAL_REFERENCE_PATHS=none`.
