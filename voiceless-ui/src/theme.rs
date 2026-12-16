//! GPUI adapter for the shared Noctalia glass materials.
use crate::noctalia::{self, Surface};
use gpui::{
    Background, BoxShadow, Hsla, Styled, linear_color_stop, linear_gradient, point, px, rgba,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    source: noctalia::Palette,
    /// Secondary accent for the window gradient.
    pub mint: Hsla,
    pub bg: Hsla,
    pub sidebar: Hsla,
    pub card: Hsla,
    pub card_2: Hsla,
    pub card_hover: Hsla,
    pub edge: Hsla,
    pub edge_soft: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_dim: Hsla,
    pub accent_ink: Hsla,
    pub blue: Hsla,
    pub blue_dim: Hsla,
    pub amber: Hsla,
    pub amber_dim: Hsla,
    pub violet: Hsla,
    pub violet_dim: Hsla,
    pub rec: Hsla,
    pub rec_dim: Hsla,
    pub err: Hsla,
    pub heat: [Hsla; 5],
    pub series: [Hsla; 4],
}

/// Extract RGB from a packed RGBA color for raster output.
pub fn rgb_bytes(value: u32) -> [u8; 3] {
    let [r, g, b, _] = value.to_be_bytes();
    [r, g, b]
}

fn color(value: u32) -> Hsla {
    rgba(value).into()
}

impl Palette {
    #[cfg(test)]
    pub fn for_mode(mode: ThemeMode) -> Self {
        Self::for_scheme(mode, "default")
    }

    /// Convert the shared palette to GPUI colors for the selected mode.
    pub fn for_scheme(mode: ThemeMode, scheme: &str) -> Self {
        let source = noctalia::palette(scheme, mode == ThemeMode::Light);
        Self {
            source,
            mint: color(source.mint),
            bg: color(source.bg),
            sidebar: color(source.surface(Surface::Rail).fill),
            card: color(source.surface(Surface::Card).fill),
            card_2: color(source.surface(Surface::Row).fill),
            card_hover: color(source.surface(Surface::Hover).fill),
            edge: color(source.edge),
            edge_soft: color(source.edge_soft),
            text: color(source.text),
            text_2: color(source.text_2),
            muted: color(source.muted),
            accent: color(source.accent),
            accent_dim: color(source.surface(Surface::Selected).fill),
            accent_ink: color(source.accent_ink),
            blue: color(source.blue),
            blue_dim: color(source.blue_dim),
            amber: color(source.amber),
            amber_dim: color(source.amber_dim),
            violet: color(source.violet),
            violet_dim: color(source.violet_dim),
            rec: color(source.rec),
            rec_dim: color(source.rec_dim),
            err: color(source.err),
            heat: source.heat.map(color),
            series: source.series.map(color),
        }
    }

    /// Tint the window background using both palette accents.
    pub fn backdrop(self) -> Background {
        linear_gradient(
            145.,
            linear_color_stop(self.bg.blend(self.accent.opacity(0.09)), 0.),
            linear_color_stop(self.bg.blend(self.mint.opacity(0.035)), 1.),
        )
    }

    /// Apply a highlight to the upper edge of the selected material.
    pub fn sheen(self, role: Surface) -> Background {
        let glass = self.source.surface(role);
        let fill = color(glass.fill);
        let lit = fill.blend(color(glass.highlight).opacity(0.16));
        linear_gradient(
            155.,
            linear_color_stop(lit, 0.),
            linear_color_stop(fill, 0.85),
        )
    }

    /// Apply the material, outline, rounding and optional shadow to a GPUI element.
    pub fn panel<S: Styled>(self, element: S, role: Surface) -> S {
        let glass = self.source.surface(role);
        let element = element
            .bg(self.sheen(role))
            .rounded(px(glass.radius))
            .border_1()
            .border_color(color(glass.edge));
        if glass.shadow == 0 {
            return element;
        }
        element.shadow(vec![BoxShadow {
            color: color(glass.shadow),
            offset: point(px(0.), px(4.)),
            blur_radius: px(14.),
            spread_radius: px(-3.),
        }])
    }
}
