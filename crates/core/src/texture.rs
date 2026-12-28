//! Image textures (RGBA8) and HDRI environment maps (linear RGB float) stored in a scene.

use crate::command::to_linear;
use rayon::prelude::*;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

/// Maximum texture dimension kept on CPU/GPU so memory stays light on 16 GB / 8 GB VRAM hardware.
pub const MAX_IMAGE_DIM: u32 = 2048;
/// Maximum equirectangular HDRI width kept in memory (height = width / 2).
pub const MAX_HDRI_W: u32 = 1024;

/// A 2D RGBA8 texture image (row-major, top row first, matching standard image files).
#[derive(Clone, Debug)]
pub struct ImageData {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` RGBA8 bytes.
    pub pixels: Arc<Vec<u8>>,
    /// True for colour/emission images (sRGB encoded); false for data maps (normal, roughness, metallic, AO, alpha).
    pub srgb: bool,
}

impl PartialEq for ImageData {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.width == other.width
            && self.height == other.height
            && self.srgb == other.srgb
            && (Arc::ptr_eq(&self.pixels, &other.pixels) || self.pixels == other.pixels)
    }
}

/// An equirectangular linear-RGB HDRI environment map (row-major, top row = +Z zenith).
#[derive(Clone, Debug)]
pub struct HdriData {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// `width * height` linear RGB triplets.
    pub rgb: Arc<Vec<[f32; 3]>>,
}

impl PartialEq for HdriData {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.width == other.width
            && self.height == other.height
            && (Arc::ptr_eq(&self.rgb, &other.rgb) || self.rgb == other.rgb)
    }
}

/// Loads a PNG or JPEG image from disk.
pub fn load_image(path: &Path, name: Option<&str>, srgb: bool) -> Result<ImageData, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let label = name
        .map(str::to_owned)
        .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Image".into());
    load_image_bytes(&label, &bytes, srgb)
}

/// Decodes PNG or JPEG bytes into an [`ImageData`], downsampling cleanly if larger than [`MAX_IMAGE_DIM`].
pub fn load_image_bytes(name: &str, bytes: &[u8], srgb: bool) -> Result<ImageData, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("can't decode image \"{name}\": {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return Err(format!("image \"{name}\" is empty"));
    }
    let raw = rgba.into_raw();
    if w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        let scale = (MAX_IMAGE_DIM as f32 / w.max(h) as f32).min(1.0);
        let nw = ((w as f32 * scale).round() as u32).max(1);
        let nh = ((h as f32 * scale).round() as u32).max(1);
        let resized = resize_rgba(&raw, w, h, nw, nh);
        return Ok(ImageData { name: name.into(), width: nw, height: nh, pixels: Arc::new(resized), srgb });
    }
    Ok(ImageData { name: name.into(), width: w, height: h, pixels: Arc::new(raw), srgb })
}

/// Creates a solid-colour image canvas (for texture painting or decal baking).
#[must_use]
pub fn blank_image(name: &str, width: u32, height: u32, rgba: [u8; 4], srgb: bool) -> ImageData {
    let w = width.clamp(1, MAX_IMAGE_DIM);
    let h = height.clamp(1, MAX_IMAGE_DIM);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        pixels.extend_from_slice(&rgba);
    }
    ImageData { name: name.into(), width: w, height: h, pixels: Arc::new(pixels), srgb }
}

/// Encodes an [`ImageData`] as PNG bytes (for `.glb` export or `.rooter` storage).
pub fn encode_png(img: &ImageData) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&img.pixels).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// Extracts a single channel (0=R, 1=G, 2=B, 3=A) into a grayscale RGBA8 image (e.g. glTF metallicRoughness).
#[must_use]
pub fn extract_channel(src: &ImageData, channel: usize, name: &str) -> ImageData {
    let ch = channel.min(3);
    let mut out = vec![0u8; src.pixels.len()];
    for (dst, px) in out.chunks_exact_mut(4).zip(src.pixels.chunks_exact(4)) {
        let v = px[ch];
        dst[0] = v;
        dst[1] = v;
        dst[2] = v;
        dst[3] = 255;
    }
    ImageData { name: name.into(), width: src.width, height: src.height, pixels: Arc::new(out), srgb: false }
}

/// Fast bilinear resize of RGBA8 pixel data (used for GPU texture array packing and downsampling).
#[must_use]
pub fn resize_rgba(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let dw_f = dw as f32;
    let dh_f = dh as f32;
    dst.par_chunks_exact_mut((dw * 4) as usize).enumerate().for_each(|(y, row)| {
        let sy = ((y as f32 + 0.5) * sh_f / dh_f - 0.5).clamp(0.0, sh_f - 1.0);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sw_f / dw_f - 0.5).clamp(0.0, sw_f - 1.0);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let at = |ix: u32, iy: u32| ((iy * sw + ix) * 4) as usize;
            let (i00, i10, i01, i11) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            let base = (x * 4) as usize;
            for c in 0..4 {
                let top = f32::from(src[i00 + c]) * (1.0 - fx) + f32::from(src[i10 + c]) * fx;
                let bot = f32::from(src[i01 + c]) * (1.0 - fx) + f32::from(src[i11 + c]) * fx;
                row[base + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    });
    dst
}

/// Loads a Radiance `.hdr` file (or regular PNG/JPEG equirectangular image) into linear HDRI RGB.
pub fn load_hdri(path: &Path, name: Option<&str>) -> Result<HdriData, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let label = name
        .map(str::to_owned)
        .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "HDRI".into());
    load_hdri_bytes(&label, &bytes)
}

/// Decodes Radiance `.hdr` bytes (or falls back to PNG/JPG equirectangular image) into [`HdriData`].
pub fn load_hdri_bytes(name: &str, bytes: &[u8]) -> Result<HdriData, String> {
    let (w, h, rgb) = if bytes.starts_with(b"#?RADIANCE") || bytes.starts_with(b"#?RGBE") {
        use image::ImageDecoder;
        let dec = image::codecs::hdr::HdrDecoder::new(Cursor::new(bytes))
            .map_err(|e| format!("can't read HDRI \"{name}\": {e}"))?;
        let (w, h) = dec.dimensions();
        let total = dec.total_bytes() as usize;
        let mut raw = vec![0u8; total];
        dec.read_image(&mut raw).map_err(|e| format!("can't decode HDRI \"{name}\": {e}"))?;
        // image 0.25 HdrDecoder outputs Rgb32F (12 bytes per pixel: 3 x f32 LE).
        let rgb: Vec<[f32; 3]> = raw
            .chunks_exact(12)
            .map(|c| {
                let r = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                let g = f32::from_le_bytes([c[4], c[5], c[6], c[7]]);
                let b = f32::from_le_bytes([c[8], c[9], c[10], c[11]]);
                [r, g, b].map(|v| if v.is_finite() { v.clamp(0.0, 65000.0) } else { 0.0 })
            })
            .collect();
        (w, h, rgb)
    } else {
        // Fallback: regular PNG/JPG panorama converted from sRGB to linear light.
        let img = image::load_from_memory(bytes).map_err(|e| format!("can't decode environment \"{name}\": {e}"))?;
        let rgb8 = img.to_rgb8();
        let (w, h) = rgb8.dimensions();
        let rgb: Vec<[f32; 3]> = rgb8
            .pixels()
            .map(|p| [p[0], p[1], p[2]].map(|v| to_linear(f32::from(v) / 255.0)))
            .collect();
        (w, h, rgb)
    };
    if w == 0 || h == 0 || rgb.len() != (w * h) as usize {
        return Err(format!("environment \"{name}\" is empty or damaged"));
    }
    if w > MAX_HDRI_W {
        let nw = MAX_HDRI_W;
        let nh = ((h as f32 * (nw as f32 / w as f32)).round() as u32).max(1);
        let resized = resize_rgb_f32(&rgb, w, h, nw, nh);
        return Ok(HdriData { name: name.into(), width: nw, height: nh, rgb: Arc::new(resized) });
    }
    Ok(HdriData { name: name.into(), width: w, height: h, rgb: Arc::new(rgb) })
}

fn resize_rgb_f32(src: &[[f32; 3]], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<[f32; 3]> {
    let mut dst = vec![[0.0f32; 3]; (dw * dh) as usize];
    let (sw_f, sh_f, dw_f, dh_f) = (sw as f32, sh as f32, dw as f32, dh as f32);
    dst.par_chunks_exact_mut(dw as usize).enumerate().for_each(|(y, row)| {
        let sy = ((y as f32 + 0.5) * sh_f / dh_f - 0.5).clamp(0.0, sh_f - 1.0);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sw_f / dw_f - 0.5).clamp(0.0, sw_f - 1.0);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let p00 = src[(y0 * sw + x0) as usize];
            let p10 = src[(y0 * sw + x1) as usize];
            let p01 = src[(y1 * sw + x0) as usize];
            let p11 = src[(y1 * sw + x1) as usize];
            let mut out = [0.0f32; 3];
            for c in 0..3 {
                let top = p00[c] * (1.0 - fx) + p10[c] * fx;
                let bot = p01[c] * (1.0 - fx) + p11[c] * fx;
                out[c] = top * (1.0 - fy) + bot * fy;
            }
            row[x as usize] = out;
        }
    });
    dst
}

/// Paints a soft circular dab onto an [`ImageData`] at UV `(u, v)` (where `v = 0` is bottom, `1` is top).
pub fn paint_uv_dab(
    img: &mut ImageData,
    uv: [f32; 2],
    radius_uv: f32,
    rgba: [u8; 4],
    strength: f32,
    hardness: f32,
) {
    let w = img.width as i32;
    let h = img.height as i32;
    let cx = uv[0].rem_euclid(1.0) * w as f32;
    // Flip V: UV origin is bottom-left, pixel row 0 is top.
    let cy = (1.0 - uv[1].rem_euclid(1.0)) * h as f32;
    let rx = (radius_uv * w as f32).max(1.0);
    let ry = (radius_uv * h as f32).max(1.0);
    let r_max = rx.max(ry).ceil() as i32;
    let strength = strength.clamp(0.0, 1.0);
    let hard = hardness.clamp(0.0, 0.99);
    let px = Arc::make_mut(&mut img.pixels);
    for dy in -r_max..=r_max {
        let py = (cy.floor() as i32 + dy).rem_euclid(h);
        for dx in -r_max..=r_max {
            let pxi = (cx.floor() as i32 + dx).rem_euclid(w);
            let nx = (pxi as f32 + 0.5 - cx) / rx;
            let ny = (py as f32 + 0.5 - cy) / ry;
            let d = (nx * nx + ny * ny).sqrt();
            if d >= 1.0 {
                continue;
            }
            let fall = if d <= hard {
                1.0
            } else {
                let t = (d - hard) / (1.0 - hard);
                1.0 - t * t * (3.0 - 2.0 * t)
            };
            let a = (fall * strength * (f32::from(rgba[3]) / 255.0)).clamp(0.0, 1.0);
            let idx = ((py * w + pxi) * 4) as usize;
            for c in 0..3 {
                let dst = f32::from(px[idx + c]);
                let src = f32::from(rgba[c]);
                px[idx + c] = (dst * (1.0 - a) + src * a).round().clamp(0.0, 255.0) as u8;
            }
            px[idx + 3] = 255;
        }
    }
}

/// Stamps a decal image onto a target canvas image centered at `uv` with size `[w_uv, h_uv]` and rotation.
pub fn stamp_decal(
    canvas: &mut ImageData,
    decal: &ImageData,
    uv: [f32; 2],
    size_uv: [f32; 2],
    rotate_deg: f32,
    opacity: f32,
) {
    let cw = canvas.width as i32;
    let ch = canvas.height as i32;
    let (dw, dh) = (decal.width as f32, decal.height as f32);
    let (sin_r, cos_r) = rotate_deg.to_radians().sin_cos();
    let half_w = size_uv[0].max(1e-4) * 0.5;
    let half_h = size_uv[1].max(1e-4) * 0.5;
    let bound = (half_w * half_w + half_h * half_h).sqrt();
    let x0 = (((uv[0] - bound) * cw as f32).floor() as i32).clamp(0, cw - 1);
    let x1 = (((uv[0] + bound) * cw as f32).ceil() as i32).clamp(0, cw - 1);
    let v_center = 1.0 - uv[1];
    let y0 = (((v_center - bound) * ch as f32).floor() as i32).clamp(0, ch - 1);
    let y1 = (((v_center + bound) * ch as f32).ceil() as i32).clamp(0, ch - 1);
    let dst = Arc::make_mut(&mut canvas.pixels);
    let op = opacity.clamp(0.0, 1.0);
    for py in y0..=y1 {
        let v = 1.0 - (py as f32 + 0.5) / ch as f32;
        for px in x0..=x1 {
            let u = (px as f32 + 0.5) / cw as f32;
            let du = u - uv[0];
            let dv = v - uv[1];
            let lu = (du * cos_r + dv * sin_r) / size_uv[0] + 0.5;
            let lv = (-du * sin_r + dv * cos_r) / size_uv[1] + 0.5;
            if !(0.0..=1.0).contains(&lu) || !(0.0..=1.0).contains(&lv) {
                continue;
            }
            let sx = ((lu * dw).floor() as u32).min(decal.width - 1);
            let sy = (((1.0 - lv) * dh).floor() as u32).min(decal.height - 1);
            let si = ((sy * decal.width + sx) * 4) as usize;
            let a = (f32::from(decal.pixels[si + 3]) / 255.0) * op;
            if a <= 0.001 {
                continue;
            }
            let di = ((py * cw + px) * 4) as usize;
            for c in 0..3 {
                let d = f32::from(dst[di + c]);
                let s = f32::from(decal.pixels[si + c]);
                dst[di + c] = (d * (1.0 - a) + s * a).round().clamp(0.0, 255.0) as u8;
            }
            dst[di + 3] = 255;
        }
    }
}

/// Generates seamless realistic micro-pore skin PBR maps (Normal + Roughness + subtle organic Albedo).
#[must_use]
pub fn generate_skin_pbr(prefix: &str, base_srgb: [u8; 3], size: u32) -> (ImageData, ImageData, ImageData) {
    let n = size.clamp(128, 1024);
    let nf = n as f32;
    // Tileable value hash in [0, 1]
    let hash = |x: i32, y: i32, seed: u32, period: i32| -> f32 {
        let mut v = ((x.rem_euclid(period) as u32).wrapping_mul(374_761_393))
            ^ ((y.rem_euclid(period) as u32).wrapping_mul(668_265_263))
            ^ seed.wrapping_mul(1_442_695_041);
        v = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
        ((v ^ (v >> 16)) & 0xffff) as f32 / 65535.0
    };
    let smooth_noise = |u: f32, v: f32, freq: i32, seed: u32| -> f32 {
        let x = u * freq as f32;
        let y = v * freq as f32;
        let ix = x.floor() as i32;
        let iy = y.floor() as i32;
        let fx = x - ix as f32;
        let fy = y - iy as f32;
        let sx = fx * fx * (3.0 - 2.0 * fx);
        let sy = fy * fy * (3.0 - 2.0 * fy);
        let a = hash(ix, iy, seed, freq);
        let b = hash(ix + 1, iy, seed, freq);
        let c = hash(ix, iy + 1, seed, freq);
        let d = hash(ix + 1, iy + 1, seed, freq);
        (a * (1.0 - sx) + b * sx) * (1.0 - sy) + (c * (1.0 - sx) + d * sx) * sy
    };

    // Height field combining multi-scale skin pores + micro-creases
    let mut height = vec![0.0f32; (n * n) as usize];
    height.par_chunks_exact_mut(n as usize).enumerate().for_each(|(y, row)| {
        let v = y as f32 / nf;
        for (x, h) in row.iter_mut().enumerate() {
            let u = x as f32 / nf;
            let macro_var = smooth_noise(u, v, 12, 1) * 0.45;
            let mid_grain = smooth_noise(u, v, 36, 2) * 0.30;
            // Cellular pore dimples via sharp high-frequency peaks inverted
            let pore_raw = smooth_noise(u, v, 96, 3);
            let pores = -(pore_raw * pore_raw * pore_raw) * 0.55;
            let micro = smooth_noise(u, v, 160, 4) * 0.12;
            *h = macro_var + mid_grain + pores + micro;
        }
    });

    let mut albedo = vec![0u8; (n * n * 4) as usize];
    let mut normal = vec![0u8; (n * n * 4) as usize];
    let mut rough = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        let ym = (y + n - 1) % n;
        let yp = (y + 1) % n;
        let v = y as f32 / nf;
        for x in 0..n {
            let xm = (x + n - 1) % n;
            let xp = (x + 1) % n;
            let u = x as f32 / nf;
            let idx = (y * n + x) as usize;
            let p4 = idx * 4;

            // Subtle warm/cool vascular mottling + tiny freckle hints
            let blotch = smooth_noise(u, v, 10, 7) - 0.5;
            let pore_h = height[idx];
            let r = (f32::from(base_srgb[0]) * (1.0 + blotch * 0.08) + (pore_h - 0.3) * 10.0).clamp(0.0, 255.0) as u8;
            let g = (f32::from(base_srgb[1]) * (1.0 - blotch * 0.05) + (pore_h - 0.3) * 8.0).clamp(0.0, 255.0) as u8;
            let b = (f32::from(base_srgb[2]) * (1.0 - blotch * 0.07) + (pore_h - 0.3) * 7.0).clamp(0.0, 255.0) as u8;
            albedo[p4..p4 + 4].copy_from_slice(&[r, g, b, 255]);

            // Tangent-space normal map from central differences
            let dx = (height[(y * n + xp) as usize] - height[(y * n + xm) as usize]) * 2.2;
            let dy = (height[(yp * n + x) as usize] - height[(ym * n + x) as usize]) * 2.2;
            let len = (dx * dx + dy * dy + 1.0).sqrt();
            let nx = (-dx / len * 0.5 + 0.5).clamp(0.0, 1.0);
            let ny = (dy / len * 0.5 + 0.5).clamp(0.0, 1.0);
            let nz = (1.0 / len * 0.5 + 0.5).clamp(0.0, 1.0);
            normal[p4..p4 + 4].copy_from_slice(&[(nx * 255.0) as u8, (ny * 255.0) as u8, (nz * 255.0) as u8, 255]);

            // Roughness map: oily skin micro-variation (0.36..0.56)
            let rv = (0.44 + (0.4 - pore_h) * 0.16 + blotch * 0.06).clamp(0.32, 0.62);
            let rb = (rv * 255.0).round() as u8;
            rough[p4..p4 + 4].copy_from_slice(&[rb, rb, rb, 255]);
        }
    }

    (
        ImageData { name: format!("{prefix}_albedo"), width: n, height: n, pixels: Arc::new(albedo), srgb: true },
        ImageData { name: format!("{prefix}_normal"), width: n, height: n, pixels: Arc::new(normal), srgb: false },
        ImageData { name: format!("{prefix}_roughness"), width: n, height: n, pixels: Arc::new(rough), srgb: false },
    )
}
