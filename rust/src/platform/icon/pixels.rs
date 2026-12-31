use super::Icon;
use image::{GenericImageView, Rgba, imageops};

/// Legacy icons can occupy only a 32/48 px patch of an otherwise empty jumbo
/// cell. Prefer the extra-large list to shrinking that whole cell to fit.
pub(super) fn usable_jumbo(icon: &Icon) -> bool {
    let (mut left, mut top, mut right, mut bottom) = (icon.width, icon.height, 0, 0);
    for (i, p) in icon.bgra.chunks_exact(4).enumerate() {
        if p[3] == 0 {
            continue;
        }
        let (x, y) = (i as u32 % icon.width, i as u32 / icon.width);
        left = left.min(x);
        right = right.max(x + 1);
        top = top.min(y);
        bottom = bottom.max(y + 1);
    }
    right.saturating_sub(left) > icon.width / 2 || bottom.saturating_sub(top) > icon.height / 2
}

// Provide premultiplied samples lazily: a 4096² custom icon would otherwise
// require another 256 MiB per worker. Filtering is channel-wise, so keep BGRA
// order even though image calls the four-channel pixel type Rgba.
struct Premultiplied<'a>(&'a Icon);

impl GenericImageView for Premultiplied<'_> {
    type Pixel = Rgba<f32>;

    fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let i = ((y * self.0.width + x) * 4) as usize;
        let p = &self.0.bgra[i..i + 4];
        let a = f32::from(p[3]) / 255.0;
        let scale = a / 255.0;
        Rgba([
            p[0] as f32 * scale,
            p[1] as f32 * scale,
            p[2] as f32 * scale,
            a,
        ])
    }
}

pub(super) fn fit(mut icon: Icon, size: u32) -> Icon {
    let longest = icon.width.max(icon.height);
    if longest != size {
        let scale = |n: u32| ((n * size + longest / 2) / longest).max(1);
        let (width, height) = (scale(icon.width), scale(icon.height));
        // A positive kernel avoids ringing outside the silhouette. Unmultiply
        // before quantizing so even faint, saturated edges keep their color.
        let samples = imageops::resize(
            &Premultiplied(&icon),
            width,
            height,
            imageops::FilterType::Triangle,
        );
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        for &Rgba([b, g, r, a]) in samples.pixels() {
            let alpha = (a * 255.0).round() as u8;
            if alpha == 0 {
                bgra.extend_from_slice(&[0; 4]);
            } else {
                let straight = |c: f32| (c * 255.0 / a).round() as u8;
                bgra.extend_from_slice(&[straight(b), straight(g), straight(r), alpha]);
            }
        }
        icon = Icon { width, height, bgra };
    }
    bleed(&mut icon);
    icon
}

/// GPUI samples straight BGRA bilinearly before blending. Extend visible RGB
/// by one texel (including diagonals) without changing coverage or shadows.
/// Only nonzero-alpha pixels contribute, so the pass is safe to run in place.
fn bleed(icon: &mut Icon) {
    let (width, height) = (icon.width as usize, icon.height as usize);
    for y in 0..height {
        for x in 0..width {
            let i = (y * width + x) * 4;
            if icon.bgra[i + 3] != 0 {
                continue;
            }
            let mut rgb = [0u32; 3];
            let mut weight = 0;
            for row in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for col in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let j = (row * width + col) * 4;
                    let a = u32::from(icon.bgra[j + 3]);
                    if a == 0 {
                        continue;
                    }
                    weight += a;
                    for (channel, sum) in rgb.iter_mut().enumerate() {
                        *sum += u32::from(icon.bgra[j + channel]) * a;
                    }
                }
            }
            if weight != 0 {
                let color = rgb.map(|sum| ((sum + weight / 2) / weight) as u8);
                icon.bgra[i..i + 3].copy_from_slice(&color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsampling_weights_straight_bgra_by_alpha() {
        let icon = Icon {
            width: 2,
            height: 1,
            bgra: vec![255, 0, 0, 64, 0, 0, 255, 192],
        };
        assert_eq!(fit(icon, 1).bgra, [64, 0, 191, 128]);
    }

    #[test]
    fn transparent_matte_does_not_tint_faint_pixels() {
        let icon = Icon {
            width: 1,
            height: 2,
            bgra: vec![0, 255, 0, 0, 23, 7, 241, 2],
        };
        assert_eq!(fit(icon, 1).bgra, [23, 7, 241, 1]);
    }

    #[test]
    fn upscale_keeps_aspect_ratio_and_color_through_the_edge() {
        let icon = Icon {
            width: 2,
            height: 1,
            bgra: vec![0, 0, 0, 0, 60, 100, 255, 128],
        };
        let scaled = fit(icon, 4);
        assert_eq!((scaled.width, scaled.height), (4, 2));
        for row in scaled.bgra.chunks_exact(16) {
            for (pixel, alpha) in row.chunks_exact(4).zip([0, 32, 96, 128]) {
                assert_eq!(pixel, [60, 100, 255, alpha]);
            }
        }
    }

    #[test]
    fn native_size_bleeds_diagonally_but_does_not_expand_coverage() {
        let mut icon = Icon { width: 3, height: 3, bgra: vec![0; 36] };
        icon.bgra[16..20].copy_from_slice(&[10, 180, 200, 47]);
        let result = fit(icon, 3);
        for (i, pixel) in result.bgra.chunks_exact(4).enumerate() {
            assert_eq!(pixel, [10, 180, 200, if i == 4 { 47 } else { 0 }]);
        }
    }

    #[test]
    fn rejects_small_artwork_in_a_jumbo_cell() {
        let mut icon = Icon { width: 256, height: 256, bgra: vec![0; 256 * 256 * 4] };
        for y in 0..48 {
            for x in 0..48 {
                icon.bgra[(y * 256 + x) * 4 + 3] = 255;
            }
        }
        assert!(!usable_jumbo(&icon));
        icon.bgra.fill(255);
        assert!(usable_jumbo(&icon));
    }
}
