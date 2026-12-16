//! Native GPU Donut/Pie chart element for GPUI using `canvas()` + `PathBuilder`.

use std::f32::consts::TAU;

use gpui::{Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled, canvas, point, px};

/// One slice of a donut/pie chart.
#[derive(Debug, Clone)]
pub struct DonutSlice {
    pub value: f32,
    pub color: Hsla,
}

/// Build a GPU-painted ring (donut) chart with rounded gap spacing between slices.
pub fn donut_chart(
    slices: Vec<DonutSlice>,
    track_color: Hsla,
    size_px: f32,
    thickness_px: f32,
) -> impl IntoElement {
    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds: Bounds<Pixels>, _state, window, _cx| {
            let bw = f32::from(bounds.size.width);
            let bh = f32::from(bounds.size.height);
            let cx = f32::from(bounds.origin.x) + bw * 0.5;
            let cy = f32::from(bounds.origin.y) + bh * 0.5;
            let outer_r = (bw.min(bh) * 0.5 - 1.0).max(4.0);
            let inner_r = (outer_r - thickness_px).max(2.0);

            let total: f32 = slices.iter().map(|s| s.value.max(0.0)).sum();
            if total <= 0.0 {
                if let Some(path) = ring_arc_path(cx, cy, outer_r, inner_r, 0.0, TAU - 0.001, 48) {
                    window.paint_path(path, track_color);
                }
                return;
            }

            let non_zero = slices.iter().filter(|s| s.value > 0.0).count();
            let gap = if non_zero > 1 { 0.055 } else { 0.0 };
            let mut angle = -std::f32::consts::FRAC_PI_2;

            for slice in &slices {
                if slice.value <= 0.0 {
                    continue;
                }
                let sweep = (slice.value / total) * TAU;
                let a0 = angle + gap * 0.5;
                let a1 = (angle + sweep - gap * 0.5).max(a0 + 0.02);
                let segs = ((sweep / TAU) * 56.0).ceil().clamp(6.0, 56.0) as usize;
                if let Some(path) = ring_arc_path(cx, cy, outer_r, inner_r, a0, a1, segs) {
                    window.paint_path(path, slice.color);
                }
                angle += sweep;
            }
        },
    )
    .size(px(size_px))
    .flex_shrink_0()
}

fn ring_arc_path(
    cx: f32,
    cy: f32,
    outer_r: f32,
    inner_r: f32,
    start: f32,
    end: f32,
    steps: usize,
) -> Option<gpui::Path<Pixels>> {
    let mut b = PathBuilder::fill();
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start + (end - start) * t;
        let pt = point(px(cx + outer_r * a.cos()), px(cy + outer_r * a.sin()));
        if i == 0 {
            b.move_to(pt);
        } else {
            b.line_to(pt);
        }
    }
    for i in (0..=steps).rev() {
        let t = i as f32 / steps as f32;
        let a = start + (end - start) * t;
        let pt = point(px(cx + inner_r * a.cos()), px(cy + inner_r * a.sin()));
        b.line_to(pt);
    }
    b.close();
    b.build().ok()
}

/// Render a 2x HiDPI anti-aliased RGBA donut chart PNG (transparent background)
/// with centered primary value + subtitle for the Noctalia attached popup panel.
pub fn render_donut_png(
    slices: &[(f32, [u8; 3])],
    center_main: &str,
    center_sub: &str,
    logical_size: u32,
) -> Vec<u8> {
    let dim = (logical_size.clamp(64, 512)) * 2;
    let mut rgba = vec![0_u8; (dim * dim * 4) as usize];

    let half = dim as f32 * 0.5;
    let outer_r = half - 4.0;
    let inner_r = outer_r * 0.68;
    let track_rgb: [u8; 3] = crate::theme::rgb_bytes(crate::noctalia::DARK.card_2);
    let total: f32 = slices.iter().map(|(v, _)| v.max(0.0)).sum();
    let non_zero = slices.iter().filter(|(v, _)| *v > 0.0).count();
    let gap_rad = if non_zero > 1 { 0.055 } else { 0.0 };

    // Precompute angular intervals [0, TAU) starting at 12 o'clock.
    let mut arcs: Vec<(f32, f32, [u8; 3])> = Vec::new();
    if total > 0.0 {
        let mut cursor = 0.0_f32;
        for &(v, rgb) in slices {
            if v <= 0.0 {
                continue;
            }
            let sweep = (v / total) * TAU;
            let a0 = cursor + gap_rad * 0.5;
            let a1 = (cursor + sweep - gap_rad * 0.5).max(a0 + 0.015);
            arcs.push((a0, a1, rgb));
            cursor += sweep;
        }
    }

    for y in 0..dim {
        for x in 0..dim {
            let dx = x as f32 + 0.5 - half;
            let dy = y as f32 + 0.5 - half;
            let r = dx.hypot(dy);

            // Smooth 1.2px AA on inner and outer ring edges
            let outer_cov = ((outer_r - r) / 1.2 + 0.5).clamp(0.0, 1.0);
            let inner_cov = ((r - inner_r) / 1.2 + 0.5).clamp(0.0, 1.0);
            let ring_cov = outer_cov.min(inner_cov);
            if ring_cov <= 0.0 {
                continue;
            }

            let (rgb, alpha) = if arcs.is_empty() {
                (track_rgb, ring_cov * 0.85)
            } else {
                // Angle clockwise from 12 o'clock in [0, TAU)
                let mut ang = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
                if ang < 0.0 {
                    ang += TAU;
                }
                let aa_ang = (1.2 / r.max(1.0)).min(0.04);
                let mut hit: Option<([u8; 3], f32)> = None;
                for &(a0, a1, col) in &arcs {
                    let c0 = ((ang - a0) / aa_ang + 0.5).clamp(0.0, 1.0);
                    let c1 = ((a1 - ang) / aa_ang + 0.5).clamp(0.0, 1.0);
                    let cov = c0.min(c1);
                    if cov > 0.0 {
                        hit = Some((col, cov));
                        break;
                    }
                }
                match hit {
                    Some((col, cov)) => (col, ring_cov * cov),
                    None => (track_rgb, ring_cov * 0.35),
                }
            };

            let idx = ((y * dim + x) * 4) as usize;
            rgba[idx] = rgb[0];
            rgba[idx + 1] = rgb[1];
            rgba[idx + 2] = rgb[2];
            rgba[idx + 3] = (alpha * 255.0).round() as u8;
        }
    }

    // Draw centered number + subtitle inside the donut hole via cosmic-text.
    if !center_main.is_empty() || !center_sub.is_empty() {
        let mut font_system = cosmic_text::FontSystem::new();
        let mut swash_cache = cosmic_text::SwashCache::new();
        let main_px = (dim as f32 * 0.165).clamp(24.0, 48.0);
        let sub_px = (dim as f32 * 0.088).clamp(15.0, 26.0);
        if !center_main.is_empty() {
            draw_centered_text(
                &mut font_system,
                &mut swash_cache,
                &mut rgba,
                dim,
                center_main,
                main_px,
                cosmic_text::Weight::BOLD,
                crate::theme::rgb_bytes(crate::noctalia::DARK.text),
                half - main_px * 0.55,
            );
        }
        if !center_sub.is_empty() {
            draw_centered_text(
                &mut font_system,
                &mut swash_cache,
                &mut rgba,
                dim,
                center_sub,
                sub_px,
                cosmic_text::Weight::MEDIUM,
                crate::theme::rgb_bytes(crate::noctalia::DARK.muted),
                half + sub_px * 0.45,
            );
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, dim, dim);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("png header");
        writer.write_image_data(&rgba).expect("png data");
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_text(
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut cosmic_text::SwashCache,
    rgba: &mut [u8],
    dim: u32,
    text: &str,
    font_size: f32,
    weight: cosmic_text::Weight,
    rgb: [u8; 3],
    top_y: f32,
) {
    use cosmic_text::{Attrs, Buffer, Color, Family, Metrics, Shaping};

    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, font_size * 1.2));
    buffer.set_size(font_system, Some(dim as f32), Some(font_size * 1.6));
    let attrs = Attrs::new().family(Family::SansSerif).weight(weight);
    buffer.set_text(font_system, text, &attrs, Shaping::Advanced);
    buffer.shape_until_scroll(font_system, false);

    let line_w = buffer
        .layout_runs()
        .next()
        .map(|run| run.line_w)
        .unwrap_or(0.0);
    let start_x = ((dim as f32 - line_w) * 0.5).round() as i32;
    let start_y = top_y.round() as i32;
    let color = Color::rgb(rgb[0], rgb[1], rgb[2]);

    buffer.draw(font_system, swash_cache, color, |x, y, _w, _h, c| {
        let px = start_x + x;
        let py = start_y + y;
        if px < 0 || py < 0 || px >= dim as i32 || py >= dim as i32 {
            return;
        }
        let sa = c.a() as f32 / 255.0;
        if sa <= 0.0 {
            return;
        }
        let idx = ((py as u32 * dim + px as u32) * 4) as usize;
        let da = rgba[idx + 3] as f32 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
            return;
        }
        for ch in 0..3 {
            let src = rgb[ch] as f32;
            let dst = rgba[idx + ch] as f32;
            rgba[idx + ch] = ((src * sa + dst * da * (1.0 - sa)) / out_a)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
        rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    });
}

#[test]
fn noctalia_thumbnail_track_and_bilingual_labels() {
    let bytes = render_donut_png(&[], "123", "今日字数", 136);
    let mut reader = png::Decoder::new(bytes.as_slice()).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((info.width, info.height), (272, 272));
    let ink = |rgb: [u8; 3]| {
        pixels
            .chunks_exact(4)
            .filter(|p| p[..3] == rgb && p[3] > 0)
            .count()
    };
    assert!(ink([0x31, 0x30, 0x49]) > 1000);
    assert!(ink([0xf6, 0xf3, 0xff]) > 30);
    assert!(ink([0xb5, 0xb2, 0xcf]) > 30);
}
