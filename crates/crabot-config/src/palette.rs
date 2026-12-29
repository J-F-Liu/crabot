//! Ambient-light theme palette data (GUI-free).
//!
//! Presets map to plain RGBA colors shared by the GPUI theme and the HTML
//! exporter, so both stay in sync without depending on a UI stack.

use crate::settings::ThemePreset;

/// A plain RGBA color with float components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteColor {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

const fn rgb(hex: u32) -> PaletteColor {
    PaletteColor {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

const fn rgba_f(r: f32, g: f32, b: f32, a: f32) -> PaletteColor {
    PaletteColor { r, g, b, a }
}

/// Source colors of one ambient-light preset, shared by UI tokens, swatches, and HTML export.
pub struct ModeColors {
    pub bg: PaletteColor,
    pub panel: PaletteColor,
    pub card: PaletteColor,
    pub surface: PaletteColor,
    pub hover: PaletteColor,
    pub pressed: PaletteColor,
    pub recessed: PaletteColor,
    pub header: PaletteColor,
    pub dialog: PaletteColor,
    pub border: PaletteColor,
    pub border_strong: PaletteColor,
    pub text: PaletteColor,
    pub text_muted: PaletteColor,
    pub accent: PaletteColor,
    pub accent_hover: PaletteColor,
    pub accent_pressed: PaletteColor,
    pub on_accent: PaletteColor,
    pub user_bg: PaletteColor,
    pub assistant_bg: PaletteColor,
    pub tool_bg: PaletteColor,
    pub tool_content_bg: PaletteColor,
    pub tool_content_border: PaletteColor,
    pub tool_accent: PaletteColor,
    pub success: PaletteColor,
    pub danger: PaletteColor,
    pub danger_hover: PaletteColor,
    pub danger_pressed: PaletteColor,
    pub danger_text: PaletteColor,
    pub on_danger: PaletteColor,
    pub warning: PaletteColor,
    pub info: PaletteColor,
    pub diff_add: PaletteColor,
    pub diff_del: PaletteColor,
    pub reasoning_bg: PaletteColor,
    pub reasoning_border: PaletteColor,
    pub role_user: PaletteColor,
    pub role_tool: PaletteColor,
    pub code_bg: PaletteColor,
    pub code_border: PaletteColor,
    pub code_text: PaletteColor,
    pub scrim: PaletteColor,
    pub selection: PaletteColor,
}

/// Neutral graphite surfaces for typical indoor light.
const LIGHT_GRAPHITE: ModeColors = ModeColors {
    bg: rgb(0xF0F0F0),
    panel: rgb(0xF2F2F2),
    card: rgb(0xFFFFFF),
    surface: rgb(0xE8E8E8),
    hover: rgb(0xD8D8D8),
    pressed: rgb(0xC8C8C8),
    recessed: rgb(0xF4F4F4),
    header: rgb(0xF5F5F5),
    dialog: rgb(0xFFFFFF),
    border: rgb(0xE0E0E0),
    border_strong: rgb(0xB8B8B8),
    text: rgb(0x333333),
    text_muted: rgb(0x666666),
    accent: rgb(0x1A9A8C),
    accent_hover: rgb(0x158C7F),
    accent_pressed: rgb(0x117A70),
    on_accent: rgb(0xFFFFFF),
    user_bg: rgb(0xEFF5FD),
    assistant_bg: rgb(0xF3F7F6),
    tool_bg: rgb(0xFBFBF8),
    tool_content_bg: rgb(0xFFF8F2),
    tool_content_border: rgb(0xF4F0EC),
    tool_accent: rgb(0xD9A558),
    success: rgb(0x2EB67F),
    danger: rgb(0xE54D4D),
    danger_hover: rgb(0xC93A3A),
    danger_pressed: rgb(0xAF2E2E),
    danger_text: rgb(0xE54D4D),
    on_danger: rgb(0xFFFFFF),
    warning: rgb(0xF0CC00),
    info: rgb(0x2976FF),
    diff_add: rgb(0xF0FAF4),
    diff_del: rgb(0xFFF0F0),
    reasoning_bg: rgba_f(0.0, 0.0, 0.0, 0.035),
    reasoning_border: rgba_f(0.0, 0.0, 0.0, 0.06),
    role_user: rgb(0x4A90D9),
    role_tool: rgb(0xD08F33),
    code_bg: rgb(0x111111),
    code_border: rgb(0x111111),
    code_text: rgb(0xFFFFFF),
    scrim: rgba_f(0.0, 0.0, 0.0, 0.5),
    selection: rgba_f(0.1, 0.6, 0.55, 0.28),
};

/// Crisp ocean-blue surfaces for bright rooms.
const LIGHT_OCEAN: ModeColors = ModeColors {
    bg: rgb(0xF5F9FD),
    panel: rgb(0xF8FBFF),
    card: rgb(0xFFFFFF),
    surface: rgb(0xEAF2F9),
    hover: rgb(0xDCE8F3),
    pressed: rgb(0xCEDDEB),
    recessed: rgb(0xF5F9FC),
    header: rgb(0xF7FBFE),
    dialog: rgb(0xFFFFFF),
    border: rgb(0xD4E1ED),
    border_strong: rgb(0x9EB6CB),
    text: rgb(0x1F2D3A),
    text_muted: rgb(0x566B7E),
    accent: rgb(0x147A9E),
    accent_hover: rgb(0x106A8A),
    accent_pressed: rgb(0x0C5873),
    on_accent: rgb(0xFFFFFF),
    user_bg: rgb(0xE6F1FC),
    assistant_bg: rgb(0xEEF5FA),
    tool_bg: rgb(0xF6FAFD),
    tool_content_bg: rgb(0xF2F8FD),
    tool_content_border: rgb(0xD7E5F0),
    tool_accent: rgb(0x986629),
    success: rgb(0x1D7D5B),
    danger: rgb(0xC74743),
    danger_hover: rgb(0xAF3835),
    danger_pressed: rgb(0x96302E),
    danger_text: rgb(0xB83B36),
    on_danger: rgb(0xFFFFFF),
    warning: rgb(0xB47B10),
    info: rgb(0x2B6FBF),
    diff_add: rgb(0xEAF7F0),
    diff_del: rgb(0xFBEDEC),
    reasoning_bg: rgba_f(0.08, 0.24, 0.38, 0.04),
    reasoning_border: rgba_f(0.08, 0.24, 0.38, 0.09),
    role_user: rgb(0x2E6EA0),
    role_tool: rgb(0x986629),
    code_bg: rgb(0x0F1B26),
    code_border: rgb(0x23384A),
    code_text: rgb(0xE7F0F7),
    scrim: rgba_f(0.03, 0.08, 0.13, 0.5),
    selection: rgba_f(0.16, 0.55, 0.76, 0.25),
};

/// High-luminance warm white for strong daylight.
const LIGHT_EMBER: ModeColors = ModeColors {
    bg: rgb(0xFFFCF7),
    panel: rgb(0xFFFDF9),
    card: rgb(0xFFFFFF),
    surface: rgb(0xF4ECE1),
    hover: rgb(0xE8DCCE),
    pressed: rgb(0xDBCCBA),
    recessed: rgb(0xFFFAF3),
    header: rgb(0xFFFBF5),
    dialog: rgb(0xFFFFFF),
    border: rgb(0xE9DDCE),
    border_strong: rgb(0xB6A287),
    text: rgb(0x342C23),
    text_muted: rgb(0x6D6051),
    accent: rgb(0xA65C14),
    accent_hover: rgb(0x8F4E0E),
    accent_pressed: rgb(0x79410A),
    on_accent: rgb(0xFFFFFF),
    user_bg: rgb(0xFCF1E0),
    assistant_bg: rgb(0xFAF4EA),
    tool_bg: rgb(0xFBF7F0),
    tool_content_bg: rgb(0xFDF6EA),
    tool_content_border: rgb(0xEDE0CC),
    tool_accent: rgb(0x986522),
    success: rgb(0x3D7B48),
    danger: rgb(0xBE4435),
    danger_hover: rgb(0xA7372A),
    danger_pressed: rgb(0x8F2D22),
    danger_text: rgb(0xB53B2E),
    on_danger: rgb(0xFFFFFF),
    warning: rgb(0xB58214),
    info: rgb(0xA65C14),
    diff_add: rgb(0xECF5E7),
    diff_del: rgb(0xFBECE7),
    reasoning_bg: rgba_f(0.35, 0.22, 0.06, 0.04),
    reasoning_border: rgba_f(0.35, 0.22, 0.06, 0.09),
    role_user: rgb(0x4D72A0),
    role_tool: rgb(0x926227),
    code_bg: rgb(0x1C1712),
    code_border: rgb(0x342A20),
    code_text: rgb(0xF2E9DB),
    scrim: rgba_f(0.10, 0.06, 0.02, 0.5),
    selection: rgba_f(0.75, 0.48, 0.18, 0.28),
};

/// Low-luminance graphite for near-dark rooms.
const DARK_GRAPHITE: ModeColors = ModeColors {
    bg: rgb(0x0F1115),
    panel: rgb(0x171A20),
    card: rgb(0x1D2127),
    surface: rgb(0x262B33),
    hover: rgb(0x2F353F),
    pressed: rgb(0x373F4A),
    recessed: rgb(0x20252C),
    header: rgb(0x232830),
    dialog: rgb(0x232932),
    border: rgb(0x333A46),
    border_strong: rgb(0x49525F),
    text: rgb(0xE7EAF0),
    text_muted: rgb(0xA4ACB8),
    accent: rgb(0x33B6A5),
    accent_hover: rgb(0x46C6B4),
    accent_pressed: rgb(0x27A392),
    on_accent: rgb(0x06231F),
    user_bg: rgb(0x1C2E42),
    assistant_bg: rgb(0x252B34),
    tool_bg: rgb(0x2A2820),
    tool_content_bg: rgb(0x2F2C24),
    tool_content_border: rgb(0x403C31),
    tool_accent: rgb(0xE2AC60),
    success: rgb(0x4CC492),
    danger: rgb(0xBE453E),
    danger_hover: rgb(0xCF554C),
    danger_pressed: rgb(0xA53B35),
    danger_text: rgb(0xF07C74),
    on_danger: rgb(0xFFFFFF),
    warning: rgb(0xE8B04B),
    info: rgb(0x7AA7F0),
    diff_add: rgb(0x173026),
    diff_del: rgb(0x3A1F26),
    reasoning_bg: rgba_f(1.0, 1.0, 1.0, 0.05),
    reasoning_border: rgba_f(1.0, 1.0, 1.0, 0.09),
    role_user: rgb(0x7FB8E8),
    role_tool: rgb(0xE2AC60),
    code_bg: rgb(0x14171C),
    code_border: rgb(0x333A46),
    code_text: rgb(0xE7EAF0),
    scrim: rgba_f(0.0, 0.0, 0.0, 0.6),
    selection: rgba_f(0.2, 0.71, 0.65, 0.35),
};

/// Blue-black surfaces for dim rooms.
const DARK_OCEAN: ModeColors = ModeColors {
    bg: rgb(0x141D29),
    panel: rgb(0x1A2634),
    card: rgb(0x202D3C),
    surface: rgb(0x29394A),
    hover: rgb(0x344758),
    pressed: rgb(0x405568),
    recessed: rgb(0x1D2A38),
    header: rgb(0x202D3A),
    dialog: rgb(0x263545),
    border: rgb(0x344558),
    border_strong: rgb(0x4B6178),
    text: rgb(0xE4EBF3),
    text_muted: rgb(0x94A6B9),
    accent: rgb(0x5BB8E6),
    accent_hover: rgb(0x72C8F0),
    accent_pressed: rgb(0x43A4D4),
    on_accent: rgb(0x04222F),
    user_bg: rgb(0x152C44),
    assistant_bg: rgb(0x1C2835),
    tool_bg: rgb(0x1E2A35),
    tool_content_bg: rgb(0x232F3B),
    tool_content_border: rgb(0x33414F),
    tool_accent: rgb(0xE3B375),
    success: rgb(0x4FC08D),
    danger: rgb(0xBE4640),
    danger_hover: rgb(0xCF564D),
    danger_pressed: rgb(0xA53C37),
    danger_text: rgb(0xF07F78),
    on_danger: rgb(0xFFFFFF),
    warning: rgb(0xE8B04B),
    info: rgb(0x7AA7F0),
    diff_add: rgb(0x15302A),
    diff_del: rgb(0x37202B),
    reasoning_bg: rgba_f(1.0, 1.0, 1.0, 0.05),
    reasoning_border: rgba_f(1.0, 1.0, 1.0, 0.09),
    role_user: rgb(0x8AA9D6),
    role_tool: rgb(0xE3B375),
    code_bg: rgb(0x101821),
    code_border: rgb(0x293849),
    code_text: rgb(0xE4EBF3),
    scrim: rgba_f(0.0, 0.0, 0.0, 0.65),
    selection: rgba_f(0.36, 0.72, 0.9, 0.32),
};

/// Warm charcoal surfaces for low indoor light.
const DARK_EMBER: ModeColors = ModeColors {
    bg: rgb(0x2B241B),
    panel: rgb(0x332A20),
    card: rgb(0x3A3025),
    surface: rgb(0x463A2D),
    hover: rgb(0x524435),
    pressed: rgb(0x5E4E3D),
    recessed: rgb(0x382E23),
    header: rgb(0x3B3024),
    dialog: rgb(0x403528),
    border: rgb(0x554632),
    border_strong: rgb(0x6B5840),
    text: rgb(0xEDE5D8),
    text_muted: rgb(0xB5AA97),
    accent: rgb(0xE0A458),
    accent_hover: rgb(0xEDB469),
    accent_pressed: rgb(0xC98F46),
    on_accent: rgb(0x241A0B),
    user_bg: rgb(0x413522),
    assistant_bg: rgb(0x403529),
    tool_bg: rgb(0x3A3124),
    tool_content_bg: rgb(0x3F3428),
    tool_content_border: rgb(0x594A35),
    tool_accent: rgb(0xC9A87C),
    success: rgb(0x9CC474),
    danger: rgb(0xBE4C39),
    danger_hover: rgb(0xCF5B47),
    danger_pressed: rgb(0xA5402F),
    danger_text: rgb(0xF08573),
    on_danger: rgb(0xFFFFFF),
    warning: rgb(0xE8B04B),
    info: rgb(0xE0A458),
    diff_add: rgb(0x2E3A24),
    diff_del: rgb(0x482F27),
    reasoning_bg: rgba_f(1.0, 1.0, 1.0, 0.05),
    reasoning_border: rgba_f(1.0, 1.0, 1.0, 0.09),
    role_user: rgb(0x8FB4D9),
    role_tool: rgb(0xC9A87C),
    code_bg: rgb(0x1B1610),
    code_border: rgb(0x4A3E2C),
    code_text: rgb(0xEDE5D8),
    scrim: rgba_f(0.0, 0.0, 0.0, 0.6),
    selection: rgba_f(0.88, 0.64, 0.35, 0.32),
};

pub fn colors_for(preset: ThemePreset) -> &'static ModeColors {
    match preset {
        ThemePreset::MidnightGraphite => &DARK_GRAPHITE,
        ThemePreset::MoonlitOcean => &DARK_OCEAN,
        ThemePreset::DuskEmber => &DARK_EMBER,
        ThemePreset::SoftGraphite => &LIGHT_GRAPHITE,
        ThemePreset::DaylightOcean => &LIGHT_OCEAN,
        ThemePreset::SunlitEmber => &LIGHT_EMBER,
    }
}

/// Map a palette color back to 8-bit RGBA components.
fn channel(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// 8-bit RGBA components of `c`.
pub fn rgba_u8(c: PaletteColor) -> [u8; 4] {
    [channel(c.r), channel(c.g), channel(c.b), channel(c.a)]
}

fn rgb_hex([r, g, b, _]: [u8; 4]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// CSS color literal for exported HTML (`#RRGGBB` or `rgba(r,g,b,a)`).
pub fn css_color(c: PaletteColor) -> String {
    if c.a >= 1.0 {
        rgb_hex(rgba_u8(c))
    } else {
        let [r, g, b, _] = rgba_u8(c);
        format!("rgba({r},{g},{b},{})", c.a)
    }
}
