//! Comfortable Nordic Warm-Slate & Soft-Sage palette for GPUI (Dark & Light).
//!
//! Designed for long desktop reading without glare:
//! - Dark: soft obsidian slate (`#13161C`) + warm cream text (`#EAECEF`) + sage teal (`#5EC6A8`)
//! - Light: warm paper (`#F5F4F0`) + soft charcoal ink (`#23262B`) + deep sage (`#248A6D`)

use gpui::{Hsla, Rgba, rgb, rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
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

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn ca(hex: u32) -> Hsla {
    let r: Rgba = rgba(hex);
    r.into()
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                bg: c(0x13161C),
                sidebar: c(0x171B22),
                card: c(0x1C212A),
                card_2: c(0x232934),
                card_hover: c(0x28303D),
                edge: ca(0xFFFFFF16),
                edge_soft: ca(0xFFFFFF0D),
                text: c(0xECEEF2),
                text_2: c(0xC5CBD6),
                muted: c(0x949EAE),
                accent: c(0x5EC6A8),
                accent_dim: ca(0x5EC6A822),
                accent_ink: c(0x0D211B),
                blue: c(0x7AB3F0),
                blue_dim: ca(0x7AB3F022),
                amber: c(0xE8B968),
                amber_dim: ca(0xE8B96822),
                violet: c(0xB39CF0),
                violet_dim: ca(0xB39CF022),
                rec: c(0xE57373),
                rec_dim: ca(0xE5737324),
                err: c(0xE57373),
                heat: [
                    c(0x252B36),
                    c(0x204D43),
                    c(0x2C7464),
                    c(0x419D87),
                    c(0x5EC6A8),
                ],
                series: [c(0x5EC6A8), c(0x7AB3F0), c(0xE8B968), c(0xB39CF0)],
            },
            ThemeMode::Light => Self {
                bg: c(0xF5F4F0),
                sidebar: c(0xEEECE6),
                card: c(0xFCFBFA),
                card_2: c(0xF2F0EA),
                card_hover: c(0xEAE7DF),
                edge: ca(0x1F242D14),
                edge_soft: ca(0x1F242D0C),
                text: c(0x20242B),
                text_2: c(0x424854),
                muted: c(0x666E7C),
                accent: c(0x248A6D),
                accent_dim: ca(0x248A6D18),
                accent_ink: c(0xFFFFFF),
                blue: c(0x3B78C4),
                blue_dim: ca(0x3B78C416),
                amber: c(0xB97C24),
                amber_dim: ca(0xB97C2416),
                violet: c(0x7D5FC4),
                violet_dim: ca(0x7D5FC416),
                rec: c(0xCC4B4B),
                rec_dim: ca(0xCC4B4B1A),
                err: c(0xCC4B4B),
                heat: [
                    c(0xE6E4DD),
                    c(0xBCE3D5),
                    c(0x82C9B2),
                    c(0x4AA98C),
                    c(0x248A6D),
                ],
                series: [c(0x248A6D), c(0x3B78C4), c(0xB97C24), c(0x7D5FC4)],
            },
        }
    }
}
