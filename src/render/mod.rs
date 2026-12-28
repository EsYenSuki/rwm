//! Renderer-neutral rendering contracts.
#![allow(dead_code)]
//!
//! Backends (X11 XRender/GL/Vulkan today, native Wayland GLES later) translate
//! these ordered commands, measurements, damage regions, and effect
//! descriptions into native operations. Nothing in this module may depend on
//! X11, Wayland, EGL, Vulkan, Xft, or native window handles.

pub mod commands;
pub mod damage;
pub mod effects;
pub mod text;

#[allow(unused_imports)]
pub use commands::{Color, Command, Frame, ResourceId};
#[allow(unused_imports)]
pub use damage::{DamageExpansion, DamageRegion};
#[allow(unused_imports)]
pub use effects::{
    BlurMethod, BlurSpec, CubicBezier, EffectDescription, EffectGraph, EffectKind, EffectStage,
    LiquidGlassParams, SurfaceId,
};
#[allow(unused_imports)]
pub use text::{TextExtent, TextMeasure};
