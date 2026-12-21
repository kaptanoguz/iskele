//! Cinnamon wallpaper loader and CPU separable box-blur for pseudo-frosted glass.

use gtk4::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use iskele_core::Rect;
use std::path::PathBuf;
use std::process::Command;

/// Parses a `file://` URI (with percent-encoding) into a local [`PathBuf`].
pub fn parse_file_uri(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('\'').trim_matches('"');
    let rest = trimmed.strip_prefix("file://")?;
    let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path_part.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path_part);
    Some(PathBuf::from(decoded))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Applies a fast 3-pass separable box blur in-place on an RGBA8888 buffer.
pub fn box_blur_rgba(rgba: &mut [u8], width: usize, height: usize, radius: usize) {
    if width == 0 || height == 0 || radius == 0 || rgba.len() < width * height * 4 {
        return;
    }
    let r = radius.min(48);
    let mut scratch = vec![0_u8; width * height * 4];
    for _ in 0..3 {
        box_blur_h(rgba, &mut scratch, width, height, r);
        box_blur_v(&scratch, rgba, width, height, r);
    }
}

fn box_blur_h(src: &[u8], dst: &mut [u8], width: usize, height: usize, r: usize) {
    let win = (2 * r + 1) as u32;
    for y in 0..height {
        let row = y * width * 4;
        let mut sum = [0_u32; 4];
        for dx in 0..=r {
            let sx = dx.min(width - 1);
            let count = if dx == 0 { r + 1 } else { 1 } as u32;
            let idx = row + sx * 4;
            for c in 0..4 {
                sum[c] += u32::from(src[idx + c]) * count;
            }
        }
        for x in 0..width {
            let out_idx = row + x * 4;
            for c in 0..4 {
                dst[out_idx + c] = (sum[c] / win) as u8;
            }
            let add_x = (x + r + 1).min(width - 1);
            let sub_x = x.saturating_sub(r);
            let add_idx = row + add_x * 4;
            let sub_idx = row + sub_x * 4;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[add_idx + c]) - u32::from(src[sub_idx + c]);
            }
        }
    }
}

fn box_blur_v(src: &[u8], dst: &mut [u8], width: usize, height: usize, r: usize) {
    let win = (2 * r + 1) as u32;
    for x in 0..width {
        let mut sum = [0_u32; 4];
        for dy in 0..=r {
            let sy = dy.min(height - 1);
            let count = if dy == 0 { r + 1 } else { 1 } as u32;
            let idx = (sy * width + x) * 4;
            for c in 0..4 {
                sum[c] += u32::from(src[idx + c]) * count;
            }
        }
        for y in 0..height {
            let out_idx = (y * width + x) * 4;
            for c in 0..4 {
                dst[out_idx + c] = (sum[c] / win) as u8;
            }
            let add_y = (y + r + 1).min(height - 1);
            let sub_y = y.saturating_sub(r);
            let add_idx = (add_y * width + x) * 4;
            let sub_idx = (sub_y * width + x) * 4;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[add_idx + c]) - u32::from(src[sub_idx + c]);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    uri: String,
    monitor_geom: Rect,
    dock_rect: Rect,
    blur_radius: u32,
}

/// Boosts color saturation on an RGBA8888 buffer in-place for vibrant glass rendering.
pub fn boost_saturation_rgba(rgba: &mut [u8], factor: f32) {
    if (factor - 1.0).abs() < 1e-3 {
        return;
    }
    for px in rgba.as_chunks_mut::<4>().0 {
        let r = f32::from(px[0]);
        let g = f32::from(px[1]);
        let b = f32::from(px[2]);
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        px[0] = (lum + (r - lum) * factor).round().clamp(0.0, 255.0) as u8;
        px[1] = (lum + (g - lum) * factor).round().clamp(0.0, 255.0) as u8;
        px[2] = (lum + (b - lum) * factor).round().clamp(0.0, 255.0) as u8;
    }
}

/// Caches blurred wallpaper crop pixbufs for [`iskele_core::GlassMode::Glass`].
#[derive(Default)]
pub struct WallpaperGlassCache {
    cached_key: Option<CacheKey>,
    cached_pixbuf: Option<Pixbuf>,
}

impl WallpaperGlassCache {
    /// Returns a blurred wallpaper [`Pixbuf`] aligned with `dock_rect` inside `monitor_geom`.
    pub fn pixbuf_for(
        &mut self,
        monitor_geom: Rect,
        dock_rect: Rect,
        blur_radius: u32,
    ) -> Option<Pixbuf> {
        if dock_rect.width == 0 || dock_rect.height == 0 {
            return None;
        }
        let uri = read_cinnamon_wallpaper_uri()?;
        let key = CacheKey {
            uri: uri.clone(),
            monitor_geom,
            dock_rect,
            blur_radius,
        };
        if self.cached_key.as_ref() == Some(&key) {
            return self.cached_pixbuf.clone();
        }

        let pb = build_blurred_crop(&uri, monitor_geom, dock_rect, blur_radius);
        self.cached_key = Some(key);
        self.cached_pixbuf.clone_from(&pb);
        pb
    }

    pub fn invalidate(&mut self) {
        self.cached_key = None;
        self.cached_pixbuf = None;
    }
}

fn read_cinnamon_wallpaper_uri() -> Option<String> {
    let out = Command::new("gsettings")
        .args(["get", "org.cinnamon.desktop.background", "picture-uri"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if val.is_empty() || val == "''" {
        None
    } else {
        Some(val)
    }
}

fn build_blurred_crop(
    uri: &str,
    monitor_geom: Rect,
    dock_rect: Rect,
    blur_radius: u32,
) -> Option<Pixbuf> {
    let path = parse_file_uri(uri)?;
    let pixbuf = Pixbuf::from_file(&path).ok()?;
    let mw = i32::try_from(monitor_geom.width).ok()?.max(1);
    let mh = i32::try_from(monitor_geom.height).ok()?.max(1);

    // Zoom/cover scale to match Cinnamon's default `zoom` mode.
    let src_w = f64::from(pixbuf.width().max(1));
    let src_h = f64::from(pixbuf.height().max(1));
    let scale = (f64::from(mw) / src_w).max(f64::from(mh) / src_h);
    let scaled_w = (src_w * scale).round() as i32;
    let scaled_h = (src_h * scale).round() as i32;

    let scaled = pixbuf.scale_simple(scaled_w.max(1), scaled_h.max(1), InterpType::Bilinear)?;
    let crop_x =
        ((scaled_w - mw) / 2 + (dock_rect.x - monitor_geom.x)).clamp(0, (scaled_w - 1).max(0));
    let crop_y =
        ((scaled_h - mh) / 2 + (dock_rect.y - monitor_geom.y)).clamp(0, (scaled_h - 1).max(0));
    let crop_w = i32::try_from(dock_rect.width)
        .ok()?
        .min(scaled_w - crop_x)
        .max(1);
    let crop_h = i32::try_from(dock_rect.height)
        .ok()?
        .min(scaled_h - crop_y)
        .max(1);

    let sub = scaled.new_subpixbuf(crop_x, crop_y, crop_w, crop_h);
    // Downscale by 2x for fast blur, then upscale back to dock dimensions smoothly.
    let bw = (crop_w / 2).max(1);
    let bh = (crop_h / 2).max(1);
    let small = sub.scale_simple(bw, bh, InterpType::Bilinear)?;
    let rgba_pb = if small.has_alpha() && small.colorspace() == Colorspace::Rgb {
        small
    } else {
        small.add_alpha(false, 0, 0, 0).ok()?
    };

    let rowstride = usize::try_from(rgba_pb.rowstride()).ok()?;
    let w_usize = usize::try_from(bw).ok()?;
    let h_usize = usize::try_from(bh).ok()?;
    let raw = rgba_pb.read_pixel_bytes();
    let mut tight = vec![0_u8; w_usize * h_usize * 4];
    for y in 0..h_usize {
        let src_off = y * rowstride;
        let dst_off = y * w_usize * 4;
        tight[dst_off..dst_off + w_usize * 4].copy_from_slice(&raw[src_off..src_off + w_usize * 4]);
    }

    box_blur_rgba(
        &mut tight,
        w_usize,
        h_usize,
        (blur_radius as usize / 2).max(1),
    );
    boost_saturation_rgba(&mut tight, 1.14);
    let blurred_small = Pixbuf::from_bytes(
        &gtk4::glib::Bytes::from_owned(tight),
        Colorspace::Rgb,
        true,
        8,
        bw,
        bh,
        bw * 4,
    );
    blurred_small.scale_simple(crop_w, crop_h, InterpType::Bilinear)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_percent_encoded_file_uris() {
        assert_eq!(
            parse_file_uri("'file:///usr/share/backgrounds/My%20Wall.png'"),
            Some(PathBuf::from("/usr/share/backgrounds/My Wall.png"))
        );
        assert_eq!(parse_file_uri("http://example.com/a.png"), None);
    }

    #[test]
    fn box_blur_smooths_impulse_without_panicking() {
        let mut buf = vec![0_u8; 8 * 8 * 4];
        let center = (4 * 8 + 4) * 4;
        buf[center..center + 4].copy_from_slice(&[255, 255, 255, 255]);
        box_blur_rgba(&mut buf, 8, 8, 2);
        assert!(buf[center] < 255);
        assert!(buf[center] > 0);
        assert!(buf[(4 * 8 + 3) * 4] > 0);
    }

    #[test]
    fn boost_saturation_increases_chroma_and_preserves_gray() {
        let mut buf = vec![
            180, 100, 80, 255, // colored
            128, 128, 128, 255, // gray
        ];
        let orig_spread = i32::from(buf[0]) - i32::from(buf[2]);
        boost_saturation_rgba(&mut buf, 1.25);
        let new_spread = i32::from(buf[0]) - i32::from(buf[2]);
        assert!(new_spread > orig_spread);
        assert_eq!(&buf[4..8], &[128, 128, 128, 255]);
    }
}
