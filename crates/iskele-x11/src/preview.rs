//! `XComposite` live window thumbnail capture.

use crate::monitors::map_x11_err;
use iskele_core::{IskeleError, PreviewImage, Result, WindowId};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{self, ConnectionExt as CompositeExt};
use x11rb::protocol::xproto::{ConnectionExt as XprotoExt, ImageFormat, Window};

/// Converts X11 `ZPixmap` BGRA8888 bytes into a scaled RGBA8888 [`PreviewImage`].
pub fn bgra_to_rgba_scaled(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    max_w: u32,
    max_h: u32,
) -> PreviewImage {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return PreviewImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
    }

    let expected_len = (src_w as usize)
        .saturating_mul(src_h as usize)
        .saturating_mul(4);
    if src.len() < expected_len {
        return PreviewImage {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
    }

    let scale_w = f64::from(max_w) / f64::from(src_w);
    let scale_h = f64::from(max_h) / f64::from(src_h);
    let scale = scale_w.min(scale_h).min(1.0);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).max(1);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).max(1);

    let mut rgba = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
    for dy in 0..dst_h {
        let sy = ((u64::from(dy) * u64::from(src_h)) / u64::from(dst_h)).min(u64::from(src_h - 1))
            as usize;
        for dx in 0..dst_w {
            let sx = ((u64::from(dx) * u64::from(src_w)) / u64::from(dst_w))
                .min(u64::from(src_w - 1)) as usize;
            let idx = (sy * (src_w as usize) + sx) * 4;
            let b = src[idx];
            let g = src[idx + 1];
            let r = src[idx + 2];
            // X11 24-bit windows often report alpha byte 0 in ZPixmap.
            let a = if src[idx + 3] == 0 { 255 } else { src[idx + 3] };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }

    PreviewImage {
        width: dst_w,
        height: dst_h,
        rgba,
    }
}

/// Captures a scaled thumbnail of `window` via `XCompositeNameWindowPixmap`.
///
/// Minimized/unmapped windows cannot produce a backing pixmap and return an error.
pub fn capture_window_preview<C: Connection>(
    conn: &C,
    window: WindowId,
    max_width: u32,
    max_height: u32,
) -> Result<PreviewImage> {
    let win: Window = window.0;
    let geom = conn
        .get_geometry(win)
        .map_err(|e| map_x11_err("get_geometry", e))?
        .reply()
        .map_err(|e| map_x11_err("get_geometry reply", e))?;

    let w = u32::from(geom.width);
    let h = u32::from(geom.height);
    if w == 0 || h == 0 {
        return Err(IskeleError::Platform("window has zero geometry".to_owned()));
    }

    // Ensure composite redirection is active (automatic keeps Muffin in charge).
    let _ = conn.composite_redirect_window(win, composite::Redirect::AUTOMATIC);

    let pixmap = conn
        .generate_id()
        .map_err(|e| map_x11_err("generate_id", e))?;
    if let Err(err) = conn
        .composite_name_window_pixmap(win, pixmap)
        .map_err(|e| map_x11_err("composite_name_window_pixmap", e))?
        .check()
    {
        return Err(IskeleError::Platform(format!(
            "window {win} has no composite pixmap (minimized or unmapped): {err}"
        )));
    }

    let img_res = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            0,
            0,
            geom.width,
            geom.height,
            u32::MAX,
        )
        .map_err(|e| map_x11_err("get_image", e))
        .and_then(|cookie| {
            cookie
                .reply()
                .map_err(|e| map_x11_err("get_image reply", e))
        });

    let _ = conn.free_pixmap(pixmap);
    let _ = conn.flush();

    let img = img_res?;
    if img.depth < 24 {
        return Err(IskeleError::Platform(format!(
            "unsupported preview color depth: {}",
            img.depth
        )));
    }

    Ok(bgra_to_rgba_scaled(&img.data, w, h, max_width, max_height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_to_rgba_scales_preserving_aspect_and_swaps_channels() {
        // 4x2 BGRA image: red top-left, blue bottom-right
        let mut src = vec![0_u8; 4 * 2 * 4];
        // pixel (0,0) = BGRA(10, 20, 250, 0) -> RGBA(250, 20, 10, 255)
        src[0..4].copy_from_slice(&[10, 20, 250, 0]);
        // pixel (3,1) = BGRA(240, 30, 40, 128) -> RGBA(40, 30, 240, 128)
        let last = (4 + 3) * 4;
        src[last..last + 4].copy_from_slice(&[240, 30, 40, 128]);

        let out = bgra_to_rgba_scaled(&src, 4, 2, 2, 2);
        assert_eq!(out.width, 2);
        assert_eq!(out.height, 1);
        assert_eq!(&out.rgba[0..4], &[250, 20, 10, 255]);
    }

    #[test]
    fn handles_zero_and_short_buffers_safely() {
        let empty = bgra_to_rgba_scaled(&[], 10, 10, 100, 100);
        assert_eq!(empty.width, 0);
        assert_eq!(empty.rgba, Vec::<u8>::new());
    }
}
