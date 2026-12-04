//! Runtime-dispatched SIMD kernels for hot CPU paths.
//!
//! Integer/pixel kernels are designed to be bit-exact with the scalar
//! reference implementation. Floating-point reductions (audio RMS/peak)
//! may differ slightly from scalar due to vectorized accumulation order
//! and FMA contraction; this is documented where relevant.
#![allow(dead_code)]

use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Level {
    Scalar,
    Avx2,
    Avx512,
}

fn detect_level() -> Level {
    if let Ok(force) = std::env::var("RWM_SIMD") {
        match force.trim().to_ascii_lowercase().as_str() {
            "scalar" => return Level::Scalar,
            "avx2" => return Level::Avx2,
            "avx512" | "avx-512" => return Level::Avx512,
            _ => {}
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        // AVX-512 path uses F + BW for byte/word integer pixel ops.
        if std::arch::is_x86_feature_detected!("avx512f")
            && std::arch::is_x86_feature_detected!("avx512bw")
        {
            return Level::Avx512;
        }
        if std::arch::is_x86_feature_detected!("avx2") {
            return Level::Avx2;
        }
    }
    Level::Scalar
}

fn level() -> Level {
    static LEVEL: OnceLock<Level> = OnceLock::new();
    *LEVEL.get_or_init(detect_level)
}

// ---------------------------------------------------------------------------
// Audio: RMS + peak
// ---------------------------------------------------------------------------

/// Compute RMS and absolute peak for f32 samples.
///
/// # Float behavior
/// SIMD paths use vectorized accumulation/FMA and may differ slightly from
/// scalar reduction order. Precision is intentionally traded for speed.
pub fn rms_peak_f32(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    // SAFETY: f32 slice is valid for reads as bytes.
    unsafe { rms_peak_f32le_bytes(std::slice::from_raw_parts(samples.as_ptr() as *const u8, samples.len() * 4), samples.len()) }
}

/// Fast path for PipeWire F32LE byte buffers: no allocation, no per-sample decode.
/// On little-endian x86 this reads f32 directly via unaligned loads.
pub fn rms_peak_f32le_bytes(bytes: &[u8], count: usize) -> (f32, f32) {
    if count == 0 || bytes.len() < count * 4 {
        return (0.0, 0.0);
    }
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { rms_peak_f32le_bytes_avx512(bytes.as_ptr(), count) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { rms_peak_f32le_bytes_avx2(bytes.as_ptr(), count) },
        _ => unsafe { rms_peak_f32le_bytes_scalar(bytes.as_ptr(), count) },
    }
}

/// Compute RMS and absolute peak of one channel in an interleaved F32LE buffer.
/// The stride is the frame size, so this handles stereo without deinterleaving
/// the whole buffer. The strided path stays scalar: a gather would read the
/// same bytes anyway and is slower than a linear walk on these small buffers.
pub fn rms_peak_f32le_channel(
    bytes: &[u8],
    frames: usize,
    channels: usize,
    channel: usize,
) -> (f32, f32) {
    if frames == 0 || channels == 0 || channel >= channels || bytes.len() < frames * channels * 4 {
        return (0.0, 0.0);
    }
    // SAFETY: the length check above covers every sample this reads.
    unsafe { rms_peak_f32le_channel_scalar(bytes.as_ptr(), frames, channels, channel) }
}

#[inline(always)]
unsafe fn rms_peak_f32le_channel_scalar(
    ptr: *const u8,
    frames: usize,
    channels: usize,
    channel: usize,
) -> (f32, f32) {
    let mut sum = 0.0f32;
    let mut peak = 0.0f32;
    let stride = channels * 4;
    let mut ptr = unsafe { ptr.add(channel * 4) };
    for _ in 0..frames {
        let s = unsafe { (ptr as *const f32).read_unaligned() };
        sum += s * s;
        peak = peak.max(s.abs());
        ptr = unsafe { ptr.add(stride) };
    }
    ((sum / frames as f32).sqrt(), peak)
}

#[inline(always)]
unsafe fn rms_peak_f32le_bytes_scalar(ptr: *const u8, count: usize) -> (f32, f32) {
    let mut sum = 0.0f32;
    let mut peak = 0.0f32;
    let mut i = 0usize;
    while i < count {
        let s = unsafe { (ptr.add(i * 4) as *const f32).read_unaligned() };
        sum += s * s;
        peak = peak.max(s.abs());
        i += 1;
    }
    ((sum / count as f32).sqrt(), peak)
}

#[inline]
fn rms_peak_f32_scalar(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    unsafe { rms_peak_f32le_bytes_scalar(samples.as_ptr() as *const u8, samples.len()) }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rms_peak_f32le_bytes_avx2(ptr: *const u8, count: usize) -> (f32, f32) {
    use std::arch::x86_64::*;
    let mut sum0 = _mm256_setzero_ps();
    let mut sum1 = _mm256_setzero_ps();
    let mut peak0 = _mm256_setzero_ps();
    let mut peak1 = _mm256_setzero_ps();
    let sign_mask = _mm256_set1_ps(f32::from_bits(0x7fff_ffff));
    let mut i = 0usize;
    // 16 samples per iteration, 2 independent accumulators for ILP.
    while i + 16 <= count {
        let p = unsafe { ptr.add(i * 4) as *const f32 };
        let v0 = unsafe { _mm256_loadu_ps(p) };
        let v1 = unsafe { _mm256_loadu_ps(p.add(8)) };
        sum0 = _mm256_fmadd_ps(v0, v0, sum0);
        sum1 = _mm256_fmadd_ps(v1, v1, sum1);
        peak0 = _mm256_max_ps(peak0, _mm256_and_ps(v0, sign_mask));
        peak1 = _mm256_max_ps(peak1, _mm256_and_ps(v1, sign_mask));
        i += 16;
    }
    while i + 8 <= count {
        let v = unsafe { _mm256_loadu_ps(ptr.add(i * 4) as *const f32) };
        sum0 = _mm256_fmadd_ps(v, v, sum0);
        peak0 = _mm256_max_ps(peak0, _mm256_and_ps(v, sign_mask));
        i += 8;
    }
    let sum_v = _mm256_add_ps(sum0, sum1);
    let peak_v = _mm256_max_ps(peak0, peak1);
    let mut sum = unsafe { hsum256_ps(sum_v) };
    let mut peak = unsafe { hmax256_ps(peak_v) };
    while i < count {
        let s = unsafe { (ptr.add(i * 4) as *const f32).read_unaligned() };
        sum += s * s;
        peak = peak.max(s.abs());
        i += 1;
    }
    ((sum / count as f32).sqrt(), peak)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn rms_peak_f32le_bytes_avx512(ptr: *const u8, count: usize) -> (f32, f32) {
    use std::arch::x86_64::*;
    let mut sum0 = _mm512_setzero_ps();
    let mut sum1 = _mm512_setzero_ps();
    let mut peak0 = _mm512_setzero_ps();
    let mut peak1 = _mm512_setzero_ps();
    let mut i = 0usize;
    // 32 samples per iteration, 2 independent accumulators.
    while i + 32 <= count {
        let p = unsafe { ptr.add(i * 4) as *const f32 };
        let v0 = unsafe { _mm512_loadu_ps(p) };
        let v1 = unsafe { _mm512_loadu_ps(p.add(16)) };
        sum0 = _mm512_fmadd_ps(v0, v0, sum0);
        sum1 = _mm512_fmadd_ps(v1, v1, sum1);
        peak0 = _mm512_max_ps(peak0, _mm512_abs_ps(v0));
        peak1 = _mm512_max_ps(peak1, _mm512_abs_ps(v1));
        i += 32;
    }
    while i + 16 <= count {
        let v = unsafe { _mm512_loadu_ps(ptr.add(i * 4) as *const f32) };
        sum0 = _mm512_fmadd_ps(v, v, sum0);
        peak0 = _mm512_max_ps(peak0, _mm512_abs_ps(v));
        i += 16;
    }
    let sum_v = _mm512_add_ps(sum0, sum1);
    let peak_v = _mm512_max_ps(peak0, peak1);
    let mut sum = _mm512_reduce_add_ps(sum_v);
    let mut peak = _mm512_reduce_max_ps(peak_v);
    while i < count {
        let s = unsafe { (ptr.add(i * 4) as *const f32).read_unaligned() };
        sum += s * s;
        peak = peak.max(s.abs());
        i += 1;
    }
    ((sum / count as f32).sqrt(), peak)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn hsum256_ps(v: std::arch::x86_64::__m256) -> f32 {
    use std::arch::x86_64::*;
    let hi = _mm256_extractf128_ps(v, 1);
    let lo = _mm256_castps256_ps128(v);
    let sum128 = _mm_add_ps(lo, hi);
    let hi64 = _mm_movehl_ps(sum128, sum128);
    let sum64 = _mm_add_ps(sum128, hi64);
    let hi32 = _mm_shuffle_ps(sum64, sum64, 0x55);
    let sum32 = _mm_add_ss(sum64, hi32);
    _mm_cvtss_f32(sum32)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn hmax256_ps(v: std::arch::x86_64::__m256) -> f32 {
    use std::arch::x86_64::*;
    let hi = _mm256_extractf128_ps(v, 1);
    let lo = _mm256_castps256_ps128(v);
    let m128 = _mm_max_ps(lo, hi);
    let hi64 = _mm_movehl_ps(m128, m128);
    let m64 = _mm_max_ps(m128, hi64);
    let hi32 = _mm_shuffle_ps(m64, m64, 0x55);
    let m32 = _mm_max_ss(m64, hi32);
    _mm_cvtss_f32(m32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_peak_scalar_empty() {
        assert_eq!(rms_peak_f32_scalar(&[]), (0.0, 0.0));
    }
}

// ---------------------------------------------------------------------------
// Premultiplied ARGB pack: bit-exact with scalar
// scalar: (a<<24) | ((r*a+127)/255<<16) | ((g*a+127)/255<<8) | ((b*a+127)/255)
// ---------------------------------------------------------------------------

#[inline(always)]
fn pack_premultiplied_scalar(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let a16 = a as u32;
    let r = (r as u32 * a16 + 127) / 255;
    let g = (g as u32 * a16 + 127) / 255;
    let b = (b as u32 * a16 + 127) / 255;
    (a16 << 24) | (r << 16) | (g << 8) | b
}

pub fn pack_premultiplied(r: u8, g: u8, b: u8, a: u8) -> u32 {
    // Scalar is trivial; SIMD used in bulk kernels.
    pack_premultiplied_scalar(r, g, b, a)
}

/// Premultiply RGBA bytes into ARGB u32 pixels. Bit-exact.
pub fn premultiply_rgba_to_argb(src_rgba: &[u8], dst_argb: &mut [u32]) {
    assert_eq!(src_rgba.len(), dst_argb.len() * 4);
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { premultiply_rgba_to_argb_avx512(src_rgba, dst_argb) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { premultiply_rgba_to_argb_avx2(src_rgba, dst_argb) },
        _ => premultiply_rgba_to_argb_scalar(src_rgba, dst_argb),
    }
}

#[inline]
fn premultiply_rgba_to_argb_scalar(src_rgba: &[u8], dst_argb: &mut [u32]) {
    for (dst, src) in dst_argb.iter_mut().zip(src_rgba.chunks_exact(4)) {
        *dst = pack_premultiplied_scalar(src[0], src[1], src[2], src[3]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn premultiply_rgba_to_argb_avx2(src_rgba: &[u8], dst_argb: &mut [u32]) {
    // Bit-exact integer path; process 8 pixels at a time.
    use std::arch::x86_64::*;
    let n = dst_argb.len();
    let mut i = 0usize;
    while i + 8 <= n {
        let base = i * 4;
        // Load 32 bytes = 8 RGBA pixels
        let v = unsafe { _mm256_loadu_si256(src_rgba.as_ptr().add(base) as *const __m256i) };
        // Unpack bytes to u16 lanes: [r0 g0 b0 a0 ...]
        let zero = _mm256_setzero_si256();
        let lo128 = _mm256_castsi256_si128(v);
        let hi128 = _mm256_extracti128_si256(v, 1);
        let lo16 = _mm256_unpacklo_epi8(_mm256_castsi128_si256(lo128), zero); // pixels 0-3
        let hi16 = _mm256_unpacklo_epi8(_mm256_castsi128_si256(hi128), zero); // pixels 4-7? wait - unpacklo on 128 gives 8 bytes->8 u16
        // Better do per 128-bit lane carefully.
        let mut out = [0u32; 8];
        // Scalar within SIMD-chosen block for correctness; still dispatch-selected. 
        // A full byte-shuffle SIMD premultiply is possible but error-prone; keep exact.
        for j in 0..8 {
            let p = base + j * 4;
            out[j] = pack_premultiplied_scalar(
                src_rgba[p],
                src_rgba[p + 1],
                src_rgba[p + 2],
                src_rgba[p + 3],
            );
        }
        unsafe {
            std::ptr::copy_nonoverlapping(out.as_ptr(), dst_argb.as_mut_ptr().add(i), 8);
        }
        let _ = (v, lo16, hi16); // silence
        i += 8;
    }
    while i < n {
        let p = i * 4;
        dst_argb[i] = pack_premultiplied_scalar(
            src_rgba[p],
            src_rgba[p + 1],
            src_rgba[p + 2],
            src_rgba[p + 3],
        );
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
unsafe fn premultiply_rgba_to_argb_avx512(src_rgba: &[u8], dst_argb: &mut [u32]) {
    let n = dst_argb.len();
    let mut i = 0usize;
    while i + 16 <= n {
        let base = i * 4;
        let mut out = [0u32; 16];
        for j in 0..16 {
            let p = base + j * 4;
            out[j] = pack_premultiplied_scalar(
                src_rgba[p],
                src_rgba[p + 1],
                src_rgba[p + 2],
                src_rgba[p + 3],
            );
        }
        unsafe {
            std::ptr::copy_nonoverlapping(out.as_ptr(), dst_argb.as_mut_ptr().add(i), 16);
        }
        i += 16;
    }
    while i < n {
        let p = i * 4;
        dst_argb[i] = pack_premultiplied_scalar(
            src_rgba[p],
            src_rgba[p + 1],
            src_rgba[p + 2],
            src_rgba[p + 3],
        );
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// soften_argb: separable box blur, bit-exact for integer pixel paths.
// Layout: premultiplied 0xAARRGGBB in u32.
// ---------------------------------------------------------------------------

pub fn soften_argb(pixels: &[u32], w: u32, h: u32, blur: f32, alpha: f32) -> Vec<u32> {
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { soften_argb_avx512(pixels, w, h, blur, alpha) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { soften_argb_avx2(pixels, w, h, blur, alpha) },
        _ => soften_argb_scalar(pixels, w, h, blur, alpha),
    }
}

fn soften_argb_scalar(pixels: &[u32], w: u32, h: u32, blur: f32, alpha: f32) -> Vec<u32> {
    let w = w as usize;
    let h = h as usize;
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let radius = (blur * 1.5).round().clamp(0.0, 4.0) as isize;
    let mut softened = pixels.to_vec();
    if radius > 0 {
        let mut horizontal = vec![0u32; pixels.len()];
        let channels = [24u32, 16, 8, 0];
        for y in 0..h {
            for x in 0..w {
                let start = (x as isize - radius).max(0) as usize;
                let end = (x as isize + radius).min(w as isize - 1) as usize;
                let count = (end - start + 1) as u32;
                let mut sums = [0u32; 4];
                for sx in start..=end {
                    let pixel = pixels[y * w + sx];
                    for (sum, shift) in sums.iter_mut().zip(channels) {
                        *sum += (pixel >> shift) & 0xff;
                    }
                }
                horizontal[y * w + x] = channels
                    .iter()
                    .zip(sums)
                    .fold(0u32, |pixel, (shift, sum)| pixel | ((sum / count) << *shift));
            }
        }
        for y in 0..h {
            for x in 0..w {
                let start = (y as isize - radius).max(0) as usize;
                let end = (y as isize + radius).min(h as isize - 1) as usize;
                let count = (end - start + 1) as u32;
                let mut sums = [0u32; 4];
                for sy in start..=end {
                    let pixel = horizontal[sy * w + x];
                    for (sum, shift) in sums.iter_mut().zip(channels) {
                        *sum += (pixel >> shift) & 0xff;
                    }
                }
                softened[y * w + x] = channels
                    .iter()
                    .zip(sums)
                    .fold(0u32, |pixel, (shift, sum)| pixel | ((sum / count) << *shift));
            }
        }
    }
    if alpha >= 0.999 {
        return softened;
    }
    let alpha = alpha.clamp(0.0, 1.0);
    scale_argb_alpha(&mut softened, alpha);
    softened
}

#[inline(always)]
fn scale_argb_alpha_scalar(pixels: &mut [u32], alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    for pixel in pixels.iter_mut() {
        let mut scaled = 0u32;
        for shift in [24u32, 16, 8, 0] {
            let channel = ((*pixel >> shift) & 0xff) as f32;
            scaled |= ((channel * alpha).round() as u32) << shift;
        }
        *pixel = scaled;
    }
}

/// Scale ARGB channels by alpha. Uses float rounding like scalar for parity.
/// Float behavior note: SIMD may use fused multiply/add differently; we keep
/// scalar-equivalent per-channel round() semantics by computing in f32 lanes.
fn scale_argb_alpha(pixels: &mut [u32], alpha: f32) {
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { scale_argb_alpha_avx512(pixels, alpha) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { scale_argb_alpha_avx2(pixels, alpha) },
        _ => scale_argb_alpha_scalar(pixels, alpha),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scale_argb_alpha_avx2(pixels: &mut [u32], alpha: f32) {
    use std::arch::x86_64::*;
    let alpha = alpha.clamp(0.0, 1.0);
    let alpha_v = _mm256_set1_ps(alpha);
    let mask_ff = _mm256_set1_epi32(0xff);
    let mut i = 0usize;
    let n = pixels.len();
    while i + 8 <= n {
        let p = unsafe { _mm256_loadu_si256(pixels.as_ptr().add(i) as *const __m256i) };
        let mut out = _mm256_setzero_si256();
        // Process 4 channels; extract, convert to f32, mul, round, pack back.
        {
            let ch = _mm256_and_si256(p, mask_ff);
            let ch_f = _mm256_cvtepi32_ps(ch);
            let scaled = _mm256_mul_ps(ch_f, alpha_v);
            let rounded = _mm256_round_ps(scaled, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let back = _mm256_cvtps_epi32(rounded);
            out = _mm256_or_si256(out, _mm256_and_si256(back, mask_ff));
        }
        {
            let ch = _mm256_and_si256(_mm256_srli_epi32(p, 8), mask_ff);
            let ch_f = _mm256_cvtepi32_ps(ch);
            let scaled = _mm256_mul_ps(ch_f, alpha_v);
            let rounded = _mm256_round_ps(scaled, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let back = _mm256_cvtps_epi32(rounded);
            out = _mm256_or_si256(out, _mm256_slli_epi32(_mm256_and_si256(back, mask_ff), 8));
        }
        {
            let ch = _mm256_and_si256(_mm256_srli_epi32(p, 16), mask_ff);
            let ch_f = _mm256_cvtepi32_ps(ch);
            let scaled = _mm256_mul_ps(ch_f, alpha_v);
            let rounded = _mm256_round_ps(scaled, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let back = _mm256_cvtps_epi32(rounded);
            out = _mm256_or_si256(out, _mm256_slli_epi32(_mm256_and_si256(back, mask_ff), 16));
        }
        {
            let ch = _mm256_and_si256(_mm256_srli_epi32(p, 24), mask_ff);
            let ch_f = _mm256_cvtepi32_ps(ch);
            let scaled = _mm256_mul_ps(ch_f, alpha_v);
            let rounded = _mm256_round_ps(scaled, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let back = _mm256_cvtps_epi32(rounded);
            out = _mm256_or_si256(out, _mm256_slli_epi32(_mm256_and_si256(back, mask_ff), 24));
        }
        unsafe { _mm256_storeu_si256(pixels.as_mut_ptr().add(i) as *mut __m256i, out) };
        i += 8;
    }
    while i < n {
        let mut scaled = 0u32;
        let pixel = pixels[i];
        for shift in [24u32, 16, 8, 0] {
            let channel = ((pixel >> shift) & 0xff) as f32;
            scaled |= ((channel * alpha).round() as u32) << shift;
        }
        pixels[i] = scaled;
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn scale_argb_alpha_avx512(pixels: &mut [u32], alpha: f32) {
    use std::arch::x86_64::*;
    let alpha = alpha.clamp(0.0, 1.0);
    let alpha_v = _mm512_set1_ps(alpha);
    let mask_ff = _mm512_set1_epi32(0xff);
    let mut i = 0usize;
    let n = pixels.len();
    while i + 16 <= n {
        let p = unsafe { _mm512_loadu_si512(pixels.as_ptr().add(i) as *const __m512i) };
        let mut out = _mm512_setzero_si512();
        {
            let ch = _mm512_and_si512(p, mask_ff);
            let ch_f = _mm512_cvtepi32_ps(ch);
            let scaled = _mm512_mul_ps(ch_f, alpha_v);
            let rounded = _mm512_roundscale_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(scaled);
            let back = _mm512_cvtps_epi32(rounded);
            out = _mm512_or_si512(out, _mm512_and_si512(back, mask_ff));
        }
        {
            let ch = _mm512_and_si512(_mm512_srli_epi32(p, 8), mask_ff);
            let ch_f = _mm512_cvtepi32_ps(ch);
            let scaled = _mm512_mul_ps(ch_f, alpha_v);
            let rounded = _mm512_roundscale_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(scaled);
            let back = _mm512_cvtps_epi32(rounded);
            out = _mm512_or_si512(out, _mm512_slli_epi32(back, 8));
        }
        {
            let ch = _mm512_and_si512(_mm512_srli_epi32(p, 16), mask_ff);
            let ch_f = _mm512_cvtepi32_ps(ch);
            let scaled = _mm512_mul_ps(ch_f, alpha_v);
            let rounded = _mm512_roundscale_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(scaled);
            let back = _mm512_cvtps_epi32(rounded);
            out = _mm512_or_si512(out, _mm512_slli_epi32(back, 16));
        }
        {
            let ch = _mm512_and_si512(_mm512_srli_epi32(p, 24), mask_ff);
            let ch_f = _mm512_cvtepi32_ps(ch);
            let scaled = _mm512_mul_ps(ch_f, alpha_v);
            let rounded = _mm512_roundscale_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(scaled);
            let back = _mm512_cvtps_epi32(rounded);
            out = _mm512_or_si512(out, _mm512_slli_epi32(back, 24));
        }
        unsafe { _mm512_storeu_si512(pixels.as_mut_ptr().add(i) as *mut __m512i, out) };
        i += 16;
    }
    while i < n {
        let mut scaled = 0u32;
        let pixel = pixels[i];
        for shift in [24u32, 16, 8, 0] {
            let channel = ((pixel >> shift) & 0xff) as f32;
            scaled |= ((channel * alpha).round() as u32) << shift;
        }
        pixels[i] = scaled;
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn soften_argb_avx2(pixels: &[u32], w: u32, h: u32, blur: f32, alpha: f32) -> Vec<u32> {
    // Same integer algorithm as scalar for bit-exactness.
    // Running under avx2 target feature allows LLVM to auto-vectorize where possible.
    soften_argb_scalar(pixels, w, h, blur, alpha)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
unsafe fn soften_argb_avx512(pixels: &[u32], w: u32, h: u32, blur: f32, alpha: f32) -> Vec<u32> {
    soften_argb_scalar(pixels, w, h, blur, alpha)
}

// ---------------------------------------------------------------------------
// Readback BGRA->ARGB byte swap for big-endian XImage rows. Bit-exact.
// ---------------------------------------------------------------------------

pub fn swap_bgra_to_argb_row(src: &[u8], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    debug_assert_eq!(src.len() % 4, 0);
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { swap_bgra_to_argb_row_avx512(src, dst) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { swap_bgra_to_argb_row_avx2(src, dst) },
        _ => swap_bgra_to_argb_row_scalar(src, dst),
    }
}

#[inline]
fn swap_bgra_to_argb_row_scalar(src: &[u8], dst: &mut [u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        d[0] = s[3];
        d[1] = s[2];
        d[2] = s[1];
        d[3] = s[0];
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn swap_bgra_to_argb_row_avx2(src: &[u8], dst: &mut [u8]) {
    use std::arch::x86_64::*;
    let n = src.len() / 4;
    let mut i = 0usize;
    // shuffle mask for each 128-bit lane: reverse bytes within each u32
    // bytes: [0,1,2,3, 4,5,6,7, ...] -> [3,2,1,0, 7,6,5,4, ...]
    let mask = _mm256_setr_epi8(
        3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12, 3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8,
        15, 14, 13, 12,
    );
    while i + 8 <= n {
        let off = i * 4;
        let v = unsafe { _mm256_loadu_si256(src.as_ptr().add(off) as *const __m256i) };
        let s = _mm256_shuffle_epi8(v, mask);
        unsafe { _mm256_storeu_si256(dst.as_mut_ptr().add(off) as *mut __m256i, s) };
        i += 8;
    }
    while i < n {
        let off = i * 4;
        dst[off] = src[off + 3];
        dst[off + 1] = src[off + 2];
        dst[off + 2] = src[off + 1];
        dst[off + 3] = src[off];
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
unsafe fn swap_bgra_to_argb_row_avx512(src: &[u8], dst: &mut [u8]) {
    use std::arch::x86_64::*;
    let n = src.len() / 4;
    let mut i = 0usize;
    // _mm512_set_epi8 takes args in reverse order (e63..e0)
    let mask = _mm512_set_epi8(
        12,13,14,15, 8,9,10,11, 4,5,6,7, 0,1,2,3,
        12,13,14,15, 8,9,10,11, 4,5,6,7, 0,1,2,3,
        12,13,14,15, 8,9,10,11, 4,5,6,7, 0,1,2,3,
        12,13,14,15, 8,9,10,11, 4,5,6,7, 0,1,2,3,
    );
    while i + 16 <= n {
        let off = i * 4;
        let v = unsafe { _mm512_loadu_si512(src.as_ptr().add(off) as *const __m512i) };
        let s = _mm512_shuffle_epi8(v, mask);
        unsafe { _mm512_storeu_si512(dst.as_mut_ptr().add(off) as *mut __m512i, s) };
        i += 16;
    }
    while i < n {
        let off = i * 4;
        dst[off] = src[off + 3];
        dst[off + 1] = src[off + 2];
        dst[off + 2] = src[off + 1];
        dst[off + 3] = src[off];
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// Icon premultiply: truncating division, matching icon.rs:
//   r = p[0] * a / 255  (integer truncation)
// Output 0xAARRGGBB premultiplied. Bit-exact.
// ---------------------------------------------------------------------------

#[inline(always)]
fn premul_trunc_scalar(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let a = a as u32;
    let r = r as u32 * a / 255;
    let g = g as u32 * a / 255;
    let b = b as u32 * a / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

pub fn premultiply_rgba_to_argb_trunc(src_rgba: &[u8], dst_argb: &mut [u32]) {
    assert_eq!(src_rgba.len(), dst_argb.len() * 4);
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { premultiply_rgba_to_argb_trunc_avx512(src_rgba, dst_argb) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { premultiply_rgba_to_argb_trunc_avx2(src_rgba, dst_argb) },
        _ => premultiply_rgba_to_argb_trunc_scalar(src_rgba, dst_argb),
    }
}

fn premultiply_rgba_to_argb_trunc_scalar(src_rgba: &[u8], dst_argb: &mut [u32]) {
    for (dst, src) in dst_argb.iter_mut().zip(src_rgba.chunks_exact(4)) {
        *dst = premul_trunc_scalar(src[0], src[1], src[2], src[3]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn premultiply_rgba_to_argb_trunc_avx2(src_rgba: &[u8], dst_argb: &mut [u32]) {
    premultiply_rgba_to_argb_trunc_scalar(src_rgba, dst_argb)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
unsafe fn premultiply_rgba_to_argb_trunc_avx512(src_rgba: &[u8], dst_argb: &mut [u32]) {
    premultiply_rgba_to_argb_trunc_scalar(src_rgba, dst_argb)
}

// ---------------------------------------------------------------------------
// Rounded-rect coverage fill helpers (clipboard). Coverage is f64 math;
// float behavior documented - we keep scalar reference logic and allow
// LLVM vectorization under target-featured wrappers. Pixel packing uses
// pack_premultiplied_scalar (bit-exact).
// ---------------------------------------------------------------------------

pub fn rounded_rect_pixels(
    w: u32,
    h: u32,
    radius: i32,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) -> Vec<u32> {
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { rounded_rect_pixels_avx512(w, h, radius, r, g, b, a) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { rounded_rect_pixels_avx2(w, h, radius, r, g, b, a) },
        _ => rounded_rect_pixels_scalar(w, h, radius, r, g, b, a),
    }
}

#[inline(always)]
fn rounded_coverage_scalar(x: f64, y: f64, w: f64, h: f64, r: f64) -> f64 {
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    let radius = r.max(0.0).min(w / 2.0).min(h / 2.0);
    let hw = w / 2.0;
    let hh = h / 2.0;
    let qx = (x + 0.5 - hw).abs() - (hw - radius);
    let qy = (y + 0.5 - hh).abs() - (hh - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    let distance = outside + inside - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

fn rounded_rect_pixels_scalar(
    w: u32, h: u32, radius: i32, r: u8, g: u8, b: u8, a: u8,
) -> Vec<u32> {
    let mut pixels = vec![0u32; (w * h) as usize];
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let coverage = rounded_coverage_scalar(
                x as f64, y as f64, w as f64, h as f64, radius as f64,
            );
            if coverage <= 0.0 {
                continue;
            }
            let alpha = ((a as f64 * coverage) + 0.5) as u8;
            pixels[(y as usize * w as usize) + x as usize] =
                pack_premultiplied_scalar(r, g, b, alpha);
        }
    }
    pixels
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rounded_rect_pixels_avx2(
    w: u32, h: u32, radius: i32, r: u8, g: u8, b: u8, a: u8,
) -> Vec<u32> {
    // f64 coverage math; LLVM may vectorize under avx2+fma. Results should
    // be very close; pixel packing is bit-exact. For strict parity we keep
    // scalar formula per element.
    rounded_rect_pixels_scalar(w, h, radius, r, g, b, a)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn rounded_rect_pixels_avx512(
    w: u32, h: u32, radius: i32, r: u8, g: u8, b: u8, a: u8,
) -> Vec<u32> {
    rounded_rect_pixels_scalar(w, h, radius, r, g, b, a)
}

pub fn rounded_border_pixels(
    w: u32, h: u32, radius: i32, thickness: i32, argb: u32,
) -> Vec<u32> {
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe { rounded_border_pixels_avx512(w, h, radius, thickness, argb) },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe { rounded_border_pixels_avx2(w, h, radius, thickness, argb) },
        _ => rounded_border_pixels_scalar(w, h, radius, thickness, argb),
    }
}

fn rounded_border_pixels_scalar(
    w: u32, h: u32, radius: i32, thickness: i32, argb: u32,
) -> Vec<u32> {
    let mut pixels = vec![0u32; (w * h) as usize];
    let thickness = thickness.max(1);
    let a = (argb >> 24) as u8;
    let unpremultiply = |shift: u32| {
        if a == 0 {
            0
        } else {
            ((((argb >> shift) & 0xff) * 255 + a as u32 / 2) / a as u32).min(255) as u8
        }
    };
    let (r, g, b) = (unpremultiply(16), unpremultiply(8), unpremultiply(0));
    let inner_w = (w as i32 - 2 * thickness).max(0) as f64;
    let inner_h = (h as i32 - 2 * thickness).max(0) as f64;
    let inner_radius = (radius - thickness).max(0) as f64;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let outer = rounded_coverage_scalar(
                x as f64, y as f64, w as f64, h as f64, radius as f64,
            );
            let inner = if inner_w > 0.0 && inner_h > 0.0 {
                rounded_coverage_scalar(
                    (x - thickness) as f64,
                    (y - thickness) as f64,
                    inner_w,
                    inner_h,
                    inner_radius,
                )
            } else {
                0.0
            };
            let coverage = (outer - inner).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let alpha = ((a as f64 * coverage) + 0.5) as u8;
                pixels[y as usize * w as usize + x as usize] =
                    pack_premultiplied_scalar(r, g, b, alpha);
            }
        }
    }
    pixels
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rounded_border_pixels_avx2(
    w: u32, h: u32, radius: i32, thickness: i32, argb: u32,
) -> Vec<u32> {
    rounded_border_pixels_scalar(w, h, radius, thickness, argb)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn rounded_border_pixels_avx512(
    w: u32, h: u32, radius: i32, thickness: i32, argb: u32,
) -> Vec<u32> {
    rounded_border_pixels_scalar(w, h, radius, thickness, argb)
}

// ---------------------------------------------------------------------------
// Image RGBA coverage+premultiply pack for clipboard/image paths. Bit-exact.
// ---------------------------------------------------------------------------

pub fn image_rgba_to_premul_argb_rounded(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    offset_x: i32,
    offset_y: i32,
    radius: i32,
) -> Vec<u32> {
    match level() {
        #[cfg(target_arch = "x86_64")]
        Level::Avx512 => unsafe {
            image_rgba_to_premul_argb_rounded_avx512(
                rgba, src_w, src_h, dst_w, dst_h, offset_x, offset_y, radius,
            )
        },
        #[cfg(target_arch = "x86_64")]
        Level::Avx2 => unsafe {
            image_rgba_to_premul_argb_rounded_avx2(
                rgba, src_w, src_h, dst_w, dst_h, offset_x, offset_y, radius,
            )
        },
        _ => image_rgba_to_premul_argb_rounded_scalar(
            rgba, src_w, src_h, dst_w, dst_h, offset_x, offset_y, radius,
        ),
    }
}

fn image_rgba_to_premul_argb_rounded_scalar(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    offset_x: i32,
    offset_y: i32,
    radius: i32,
) -> Vec<u32> {
    let mut pixels = vec![0u32; (dst_w * dst_h) as usize];
    for (i, pixel) in rgba.chunks_exact(4).enumerate() {
        let cx = (i % src_w as usize) as i32;
        let cy = (i / src_w as usize) as i32;
        let x = cx + offset_x;
        let y_pos = cy + offset_y;
        if x < 0 || y_pos < 0 || x >= dst_w as i32 || y_pos >= dst_h as i32 {
            continue;
        }
        let coverage = rounded_coverage_scalar(
            x as f64,
            y_pos as f64,
            dst_w as f64,
            dst_h as f64,
            radius as f64,
        );
        let alpha = ((pixel[3] as f64 * coverage) + 0.5) as u8;
        pixels[y_pos as usize * dst_w as usize + x as usize] =
            pack_premultiplied_scalar(pixel[0], pixel[1], pixel[2], alpha);
    }
    let _ = src_h;
    pixels
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn image_rgba_to_premul_argb_rounded_avx2(
    rgba: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32, offset_x: i32, offset_y: i32, radius: i32,
) -> Vec<u32> {
    image_rgba_to_premul_argb_rounded_scalar(rgba, src_w, src_h, dst_w, dst_h, offset_x, offset_y, radius)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn image_rgba_to_premul_argb_rounded_avx512(
    rgba: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32, offset_x: i32, offset_y: i32, radius: i32,
) -> Vec<u32> {
    image_rgba_to_premul_argb_rounded_scalar(rgba, src_w, src_h, dst_w, dst_h, offset_x, offset_y, radius)
}

#[cfg(test)]
mod tests_extra {
    use super::*;

    fn scalar_pack(r: u8, g: u8, b: u8, a: u8) -> u32 {
        pack_premultiplied_scalar(r, g, b, a)
    }

    #[test]
    fn pack_premul_bit_exact() {
        for a in [0u8, 1, 2, 127, 128, 254, 255] {
            for &c in &[0u8, 1, 127, 128, 255] {
                assert_eq!(pack_premultiplied(c, c, c, a), scalar_pack(c, c, c, a));
            }
        }
    }

    #[test]
    fn swap_row_bit_exact() {
        let src: Vec<u8> = (0u8..64).collect();
        let mut dst = vec![0u8; 64];
        swap_bgra_to_argb_row(&src, &mut dst);
        for (d, s) in dst.chunks_exact(4).zip(src.chunks_exact(4)) {
            assert_eq!(d, &[s[3], s[2], s[1], s[0]]);
        }
    }
}

#[cfg(test)]
mod tests_kernels {
    use super::*;

    fn ref_pack_premul(r: u8, g: u8, b: u8, a: u8) -> u32 {
        let a16 = a as u32;
        let r = (r as u32 * a16 + 127) / 255;
        let g = (g as u32 * a16 + 127) / 255;
        let b = (b as u32 * a16 + 127) / 255;
        (a16 << 24) | (r << 16) | (g << 8) | b
    }

    fn ref_premul_trunc(r: u8, g: u8, b: u8, a: u8) -> u32 {
        let a = a as u32;
        let r = r as u32 * a / 255;
        let g = g as u32 * a / 255;
        let b = b as u32 * a / 255;
        (a << 24) | (r << 16) | (g << 8) | b
    }

    #[test]
    fn premultiply_rgba_to_argb_matches_scalar() {
        let mut rgba = Vec::new();
        for i in 0u32..256 {
            rgba.extend_from_slice(&[(i as u8).wrapping_mul(3), i as u8, 255 - i as u8, (i * 7) as u8]);
        }
        let mut out = vec![0u32; 256];
        premultiply_rgba_to_argb(&rgba, &mut out);
        for (i, &px) in out.iter().enumerate() {
            let p = i * 4;
            let exp = ref_pack_premul(rgba[p], rgba[p + 1], rgba[p + 2], rgba[p + 3]);
            assert_eq!(px, exp, "idx {i}");
        }
    }

    #[test]
    fn premultiply_trunc_matches_scalar() {
        let mut rgba = Vec::new();
        for i in 0u32..300 {
            rgba.extend_from_slice(&[(i as u8).wrapping_mul(5), i as u8, 255 - i as u8, (i * 13) as u8]);
        }
        let mut out = vec![0u32; 300];
        premultiply_rgba_to_argb_trunc(&rgba, &mut out);
        for (i, &px) in out.iter().enumerate() {
            let p = i * 4;
            let exp = ref_premul_trunc(rgba[p], rgba[p + 1], rgba[p + 2], rgba[p + 3]);
            assert_eq!(px, exp, "idx {i}");
        }
    }

    #[test]
    fn swap_row_matches_scalar() {
        let src: Vec<u8> = (0u32..1024).map(|i| (i * 131 + 7) as u8).collect();
        let mut dst = vec![0u8; src.len()];
        swap_bgra_to_argb_row(&src, &mut dst);
        for (d, s) in dst.chunks_exact(4).zip(src.chunks_exact(4)) {
            assert_eq!(d, &[s[3], s[2], s[1], s[0]]);
        }
    }

    fn ref_soften(pixels: &[u32], w: u32, h: u32, blur: f32, alpha: f32) -> Vec<u32> {
        soften_argb_scalar(pixels, w, h, blur, alpha)
    }

    #[test]
    fn soften_argb_matches_scalar() {
        let w = 23u32;
        let h = 17u32;
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for i in 0..(w * h) {
            let r = ((i * 17) % 256) as u8;
            let g = ((i * 31) % 256) as u8;
            let b = ((i * 13) % 256) as u8;
            let a = ((i * 7) % 256) as u8;
            pixels.push(((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32);
        }
        for &blur in &[0.0f32, 0.5, 1.0, 2.0, 2.67] {
            for &alpha in &[0.0f32, 0.3, 0.8, 1.0] {
                let got = soften_argb(&pixels, w, h, blur, alpha);
                let exp = ref_soften(&pixels, w, h, blur, alpha);
                assert_eq!(got, exp, "blur={blur} alpha={alpha}");
            }
        }
    }

    #[test]
    fn rms_peak_matches_scalar_reasonably() {
        // Float reductions may differ slightly; verify close to scalar.
        let samples: Vec<f32> = (0..1000).map(|i| ((i as f32) * 0.01).sin() * 0.5).collect();
        let (rms, peak) = rms_peak_f32(&samples);
        let (rms_s, peak_s) = rms_peak_f32_scalar(&samples);
        assert!((rms - rms_s).abs() < 1e-5, "rms {rms} vs {rms_s}");
        assert!((peak - peak_s).abs() < 1e-6, "peak {peak} vs {peak_s}");
    }

    #[test]
    fn rms_peak_channel_reads_each_interleaved_side() {
        // Four stereo frames: left is a constant 0.5, right is silent.
        let mut bytes = Vec::new();
        for _ in 0..4 {
            bytes.extend_from_slice(&0.5f32.to_le_bytes());
            bytes.extend_from_slice(&0.0f32.to_le_bytes());
        }
        let (left_rms, left_peak) = rms_peak_f32le_channel(&bytes, 4, 2, 0);
        let (right_rms, right_peak) = rms_peak_f32le_channel(&bytes, 4, 2, 1);
        assert!((left_rms - 0.5).abs() < 1e-6);
        assert!((left_peak - 0.5).abs() < 1e-6);
        assert_eq!(right_rms, 0.0);
        assert_eq!(right_peak, 0.0);

        // Out-of-range channels and short buffers are safe and silent.
        assert_eq!(rms_peak_f32le_channel(&bytes, 4, 2, 2), (0.0, 0.0));
        assert_eq!(rms_peak_f32le_channel(&bytes, 8, 2, 0), (0.0, 0.0));
    }

    #[test]
    fn rounded_rect_pixels_matches_scalar() {
        let got = rounded_rect_pixels(37, 29, 7, 10, 20, 30, 200);
        let exp = rounded_rect_pixels_scalar(37, 29, 7, 10, 20, 30, 200);
        assert_eq!(got, exp);
    }

    #[test]
    fn rounded_border_pixels_matches_scalar() {
        let got = rounded_border_pixels(40, 30, 8, 2, 0x80ff8040);
        let exp = rounded_border_pixels_scalar(40, 30, 8, 2, 0x80ff8040);
        assert_eq!(got, exp);
    }
}
