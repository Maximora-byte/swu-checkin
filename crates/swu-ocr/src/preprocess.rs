//! Image validation, Lanczos3 resizing, and Pillow-equivalent grayscale preprocessing.

use std::f64::consts::PI;
use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

use crate::OcrError;

/// Maximum accepted raw input image size (1 MiB).
pub const MAX_IMAGE_BYTES: usize = 1024 * 1024;
/// Maximum accepted decoded pixel count (width * height).
pub const MAX_IMAGE_PIXELS: u64 = 2_000_000;
/// Fixed model input height required by `common_old.onnx`.
pub const TARGET_HEIGHT: u32 = 64;

const MAX_RESIZED_WIDTH: u32 = 65_536;
const MAX_DECODE_ALLOC_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreprocessedImage {
    pub(crate) width: u32,
    pub(crate) data: Vec<f32>,
}

pub(crate) fn preprocess_image(image_bytes: &[u8]) -> Result<PreprocessedImage, OcrError> {
    if image_bytes.is_empty() || image_bytes.len() > MAX_IMAGE_BYTES {
        return Err(OcrError::InvalidImage);
    }

    let mut reader = ImageReader::new(Cursor::new(image_bytes))
        .with_guessed_format()
        .map_err(|_| OcrError::InvalidImage)?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let decoder = reader.into_decoder().map_err(|_| OcrError::InvalidImage)?;
    let (orig_w, orig_h) = decoder.dimensions();
    let total_pixels = u64::from(orig_w).saturating_mul(u64::from(orig_h));
    if orig_w == 0 || orig_h == 0 || total_pixels > MAX_IMAGE_PIXELS {
        return Err(OcrError::InvalidImage);
    }

    let decoded = DynamicImage::from_decoder(decoder).map_err(|_| OcrError::InvalidImage)?;
    let (w, h) = (decoded.width(), decoded.height());
    if w == 0 || h == 0 || u64::from(w).saturating_mul(u64::from(h)) > MAX_IMAGE_PIXELS {
        return Err(OcrError::InvalidImage);
    }

    let scaled = (f64::from(w) * (f64::from(TARGET_HEIGHT) / f64::from(h))) as u64;
    let target_width = u32::try_from(scaled.max(1)).map_err(|_| OcrError::InvalidImage)?;
    if target_width > MAX_RESIZED_WIDTH {
        return Err(OcrError::InvalidImage);
    }

    let nearest = is_palette_image(image_bytes);
    let data = resize_and_normalize(decoded, target_width, nearest)?;
    Ok(PreprocessedImage {
        width: target_width,
        data,
    })
}

fn is_palette_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 26
            && &bytes[..8] == b"\x89PNG\r\n\x1a\n"
            && &bytes[12..16] == b"IHDR"
            && bytes[25] == 3)
}

fn to_canonical_8bit(image: DynamicImage) -> DynamicImage {
    match image {
        DynamicImage::ImageLuma8(_)
        | DynamicImage::ImageLumaA8(_)
        | DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgba8(_) => image,
        other => {
            let color = other.color();
            match (color.has_color(), color.has_alpha()) {
                (true, true) => DynamicImage::ImageRgba8(other.into_rgba8()),
                (false, true) => DynamicImage::ImageLumaA8(other.into_luma_alpha8()),
                (true, false) => DynamicImage::ImageRgb8(other.into_rgb8()),
                (false, false) => DynamicImage::ImageLuma8(other.into_luma8()),
            }
        }
    }
}

fn resize_and_normalize(
    image: DynamicImage,
    target_width: u32,
    nearest: bool,
) -> Result<Vec<f32>, OcrError> {
    let expected_len = (TARGET_HEIGHT as usize)
        .checked_mul(target_width as usize)
        .ok_or(OcrError::InvalidImage)?;
    let (w, h) = (image.width(), image.height());
    let mut out = Vec::with_capacity(expected_len);

    match to_canonical_8bit(image) {
        DynamicImage::ImageLuma8(gray) => {
            let resized =
                resize_planes::<1>(gray.as_raw(), w, h, target_width, TARGET_HEIGHT, nearest);
            out.extend(resized.into_iter().map(|v| f32::from(v) / 255.0));
        }
        DynamicImage::ImageLumaA8(mut la) => {
            if !nearest {
                premultiply_alpha_channels::<2>(la.as_mut());
            }
            let mut resized =
                resize_planes::<2>(la.as_raw(), w, h, target_width, TARGET_HEIGHT, nearest);
            if !nearest {
                unpremultiply_alpha_channels::<2>(&mut resized);
            }
            out.extend(
                resized
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|px| f32::from(px[0]) / 255.0),
            );
        }
        DynamicImage::ImageRgb8(rgb) => {
            let resized =
                resize_planes::<3>(rgb.as_raw(), w, h, target_width, TARGET_HEIGHT, nearest);
            out.extend(
                resized
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|px| f32::from(pillow_rgb_to_luma(px[0], px[1], px[2])) / 255.0),
            );
        }
        DynamicImage::ImageRgba8(mut rgba) => {
            if !nearest {
                premultiply_alpha_channels::<4>(rgba.as_mut());
            }
            let mut resized =
                resize_planes::<4>(rgba.as_raw(), w, h, target_width, TARGET_HEIGHT, nearest);
            if !nearest {
                unpremultiply_alpha_channels::<4>(&mut resized);
            }
            out.extend(
                resized
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|px| f32::from(pillow_rgb_to_luma(px[0], px[1], px[2])) / 255.0),
            );
        }
        _ => return Err(OcrError::InvalidImage),
    }

    if out.len() != expected_len {
        return Err(OcrError::InvalidImage);
    }
    Ok(out)
}

/// Exact Pillow `Image.convert('L')` ITU-R 601 fixed-point coefficients.
#[inline]
fn pillow_rgb_to_luma(r: u8, g: u8, b: u8) -> u8 {
    ((u32::from(r) * 19_595 + u32::from(g) * 38_470 + u32::from(b) * 7_471 + 0x8000) >> 16) as u8
}

#[inline]
fn premultiply_u8(channel: u8, alpha: u8) -> u8 {
    ((u32::from(channel) * u32::from(alpha) + 127) / 255) as u8
}

#[inline]
fn unpremultiply_u8(channel: u8, alpha: u8) -> u8 {
    if alpha == 0 {
        // Matches Pillow's RGBa -> RGBA LUT which leaves zero-alpha channels unchanged.
        channel
    } else {
        ((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8
    }
}

fn premultiply_alpha_channels<const C: usize>(buf: &mut [u8]) {
    let alpha_idx = C - 1;
    for px in buf.as_chunks_mut::<C>().0 {
        let a = px[alpha_idx];
        if a < 255 {
            for ch in &mut px[..alpha_idx] {
                *ch = premultiply_u8(*ch, a);
            }
        }
    }
}

fn unpremultiply_alpha_channels<const C: usize>(buf: &mut [u8]) {
    let alpha_idx = C - 1;
    for px in buf.as_chunks_mut::<C>().0 {
        let a = px[alpha_idx];
        if a > 0 && a < 255 {
            for ch in &mut px[..alpha_idx] {
                *ch = unpremultiply_u8(*ch, a);
            }
        }
    }
}

fn resize_planes<const C: usize>(
    src: &[u8],
    w: u32,
    h: u32,
    nw: u32,
    nh: u32,
    nearest: bool,
) -> Vec<u8> {
    if nearest {
        resize_nearest::<C>(src, w, h, nw, nh)
    } else {
        resize_lanczos3_hv::<C>(src, w, h, nw, nh)
    }
}

fn resize_nearest<const C: usize>(src: &[u8], w: u32, h: u32, nw: u32, nh: u32) -> Vec<u8> {
    let w_us = w as usize;
    let h_us = h as usize;
    let nw_us = nw as usize;
    let nh_us = nh as usize;
    let rx = f64::from(w) / f64::from(nw);
    let ry = f64::from(h) / f64::from(nh);
    let xs: Vec<usize> = (0..nw)
        .map(|ox| ((((f64::from(ox) + 0.5) * rx) as usize).min(w_us - 1)) * C)
        .collect();
    let mut out = Vec::with_capacity(nh_us * nw_us * C);
    for oy in 0..nh {
        let sy = (((f64::from(oy) + 0.5) * ry) as usize).min(h_us - 1);
        let row = &src[sy * w_us * C..];
        for &sx_off in &xs {
            out.extend_from_slice(&row[sx_off..sx_off + C]);
        }
    }
    out
}

/// Pillow-equivalent two-pass Lanczos3 resize: horizontal (`u8`-rounded) followed by vertical.
fn resize_lanczos3_hv<const C: usize>(src: &[u8], w: u32, h: u32, nw: u32, nh: u32) -> Vec<u8> {
    let mid = if nw == w {
        src.to_vec()
    } else {
        resize_horizontal_lanczos3::<C>(src, w, h, nw)
    };
    if nh == h {
        mid
    } else {
        resize_vertical_lanczos3::<C>(&mid, nw, h, nh)
    }
}

#[inline]
fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let px = PI * x;
        px.sin() / px
    }
}

#[inline]
fn lanczos3_weight(x: f64) -> f64 {
    if x.abs() >= 3.0 {
        0.0
    } else {
        sinc(x) * sinc(x / 3.0)
    }
}

fn build_lanczos3_taps(old_len: u32, new_len: u32) -> Vec<(usize, Vec<f64>)> {
    let old_f = f64::from(old_len);
    let ratio = old_f / f64::from(new_len);
    let sratio = ratio.max(1.0);
    let support = 3.0 * sratio;
    (0..new_len)
        .map(|out_idx| {
            let center = (f64::from(out_idx) + 0.5) * ratio;
            let left = (center - support).floor().clamp(0.0, old_f - 1.0) as usize;
            let right = (center + support).ceil().clamp((left + 1) as f64, old_f) as usize;
            let mut weights: Vec<f64> = (left..right)
                .map(|i| lanczos3_weight((i as f64 + 0.5 - center) / sratio))
                .collect();
            let sum: f64 = weights.iter().sum();
            if sum != 0.0 {
                for w in &mut weights {
                    *w /= sum;
                }
            }
            (left, weights)
        })
        .collect()
}

#[inline]
fn clamp_round_u8(val: f64) -> u8 {
    (val + 0.5).floor().clamp(0.0, 255.0) as u8
}

fn resize_horizontal_lanczos3<const C: usize>(src: &[u8], w: u32, h: u32, nw: u32) -> Vec<u8> {
    let taps = build_lanczos3_taps(w, nw);
    let row_in_stride = (w as usize) * C;
    let mut out = Vec::with_capacity((h as usize) * (nw as usize) * C);
    for y in 0..h as usize {
        let row = &src[y * row_in_stride..(y + 1) * row_in_stride];
        for (left, weights) in &taps {
            let mut acc = [0.0_f64; C];
            for (k, &weight) in weights.iter().enumerate() {
                let px = &row[(left + k) * C..(left + k + 1) * C];
                for c in 0..C {
                    acc[c] += f64::from(px[c]) * weight;
                }
            }
            for val in acc {
                out.push(clamp_round_u8(val));
            }
        }
    }
    out
}

fn resize_vertical_lanczos3<const C: usize>(src: &[u8], w: u32, h: u32, nh: u32) -> Vec<u8> {
    let taps = build_lanczos3_taps(h, nh);
    let row_stride = (w as usize) * C;
    let mut out = vec![0_u8; (nh as usize) * row_stride];
    for (oy, (top, weights)) in taps.iter().enumerate() {
        let out_row = &mut out[oy * row_stride..(oy + 1) * row_stride];
        for x in 0..w as usize {
            let mut acc = [0.0_f64; C];
            let x_off = x * C;
            for (k, &weight) in weights.iter().enumerate() {
                let px_off = (top + k) * row_stride + x_off;
                let px = &src[px_off..px_off + C];
                for c in 0..C {
                    acc[c] += f64::from(px[c]) * weight;
                }
            }
            for c in 0..C {
                out_row[x_off + c] = clamp_round_u8(acc[c]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    #[test]
    fn preprocess_normalizes_zero_to_one_and_uses_itu601_weights() {
        // 128x64 avoids resizing so pixel values map 1:1 through Pillow L conversion.
        let rgb = RgbImage::from_pixel(128, 64, Rgb([100, 150, 200]));
        let mut buf = Vec::new();
        DynamicImage::ImageRgb8(rgb)
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();

        let out = preprocess_image(&buf).unwrap();
        assert_eq!(out.width, 128);
        assert_eq!(out.data.len(), 64 * 128);
        // Pillow convert('L'): (100*19595 + 150*38470 + 200*7471 + 0x8000) >> 16 == 141
        let expected = 141.0_f32 / 255.0;
        assert!((out.data[0] - expected).abs() < 1e-6);
        assert!(out.data.iter().all(|&v| (0.0..=1.0).contains(&v)));
    }

    #[test]
    fn preprocess_drops_alpha_on_rgba_after_premultiplied_resize() {
        let rgba = RgbaImage::from_pixel(100, 40, Rgba([235, 240, 245, 0]));
        let mut buf = Vec::new();
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();

        let out = preprocess_image(&buf).unwrap();
        assert_eq!(out.width, 160);
        assert_eq!(out.data.len(), 64 * 160);
        assert_eq!(out.data[0], 0.0);
    }
}
