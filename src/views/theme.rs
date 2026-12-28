//! Six ambient-light theme presets backed by gpui-kit's global theme.

use std::rc::Rc;
use std::sync::LazyLock;

use crabot::settings::ThemePreset;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::highlighter::{HighlightTheme, HighlightThemeStyle};
use gpui_kit::component::text::TextViewStyle;
use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeConfigColors, ThemeMode};
use gpui_kit::{
    App as GpuiApp, Global, HighlightStyle, Hsla, Overflow, Rgba, SharedString, StyleRefinement,
    Styled as _, WindowAppearance, px,
};

// ── palette table ─────────────────────────────────────────────────

const fn rgb(hex: u32) -> Rgba {
    Rgba {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

const fn rgba_f(r: f32, g: f32, b: f32, a: f32) -> Rgba {
    Rgba { r, g, b, a }
}

/// Source colors of one ambient-light preset, shared by UI tokens, swatches, and HTML export.
pub(crate) struct ModeColors {
    pub(crate) bg: Rgba,
    pub(crate) panel: Rgba,
    pub(crate) card: Rgba,
    pub(crate) surface: Rgba,
    pub(crate) hover: Rgba,
    pub(crate) pressed: Rgba,
    pub(crate) recessed: Rgba,
    pub(crate) header: Rgba,
    pub(crate) dialog: Rgba,
    pub(crate) border: Rgba,
    pub(crate) border_strong: Rgba,
    pub(crate) text: Rgba,
    pub(crate) text_muted: Rgba,
    pub(crate) accent: Rgba,
    pub(crate) accent_hover: Rgba,
    pub(crate) accent_pressed: Rgba,
    pub(crate) on_accent: Rgba,
    pub(crate) user_bg: Rgba,
    pub(crate) assistant_bg: Rgba,
    pub(crate) tool_bg: Rgba,
    pub(crate) tool_content_bg: Rgba,
    pub(crate) tool_content_border: Rgba,
    pub(crate) tool_accent: Rgba,
    pub(crate) success: Rgba,
    pub(crate) danger: Rgba,
    pub(crate) danger_hover: Rgba,
    pub(crate) danger_pressed: Rgba,
    pub(crate) danger_text: Rgba,
    pub(crate) on_danger: Rgba,
    pub(crate) warning: Rgba,
    pub(crate) info: Rgba,
    pub(crate) diff_add: Rgba,
    pub(crate) diff_del: Rgba,
    pub(crate) reasoning_bg: Rgba,
    pub(crate) reasoning_border: Rgba,
    pub(crate) role_user: Rgba,
    pub(crate) role_tool: Rgba,
    pub(crate) code_bg: Rgba,
    pub(crate) code_border: Rgba,
    pub(crate) code_text: Rgba,
    pub(crate) scrim: Rgba,
    pub(crate) selection: Rgba,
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

pub(crate) fn colors_for(preset: ThemePreset) -> &'static ModeColors {
    match preset {
        ThemePreset::MidnightGraphite => &DARK_GRAPHITE,
        ThemePreset::MoonlitOcean => &DARK_OCEAN,
        ThemePreset::DuskEmber => &DARK_EMBER,
        ThemePreset::SoftGraphite => &LIGHT_GRAPHITE,
        ThemePreset::DaylightOcean => &LIGHT_OCEAN,
        ThemePreset::SunlitEmber => &LIGHT_EMBER,
    }
}

// ── active palette & preview ──────────────────────────────────────

/// Active source palette stored per GPUI `App` so parallel tests never share it.
#[derive(Clone, Copy)]
pub(crate) struct ActivePalette(pub &'static ModeColors);

impl Global for ActivePalette {}

impl Default for ActivePalette {
    fn default() -> Self {
        Self(colors_for(ThemePreset::default()))
    }
}

pub(crate) fn active_colors(cx: &GpuiApp) -> &'static ModeColors {
    cx.try_global::<ActivePalette>()
        .map(|p| p.0)
        .unwrap_or_else(|| colors_for(ThemePreset::default()))
}

/// Recessed field background matching 1.6.0's `background.weakest`.
pub(crate) fn input_background(cx: &GpuiApp) -> Hsla {
    let c = active_colors(cx);
    if cx.theme().is_dark() {
        c.card.into()
    } else {
        c.surface.into()
    }
}

/// Key colors drawn inside a settings preview swatch, independent of the active theme.
pub(crate) struct PresetPreview {
    pub(crate) bg: Hsla,
    pub(crate) card: Hsla,
    pub(crate) text: Hsla,
    pub(crate) muted: Hsla,
    pub(crate) accent: Hsla,
    pub(crate) border: Hsla,
}

pub(crate) fn preset_preview(preset: ThemePreset) -> PresetPreview {
    let c = colors_for(preset);
    PresetPreview {
        bg: c.bg.into(),
        card: c.card.into(),
        text: c.text.into(),
        muted: c.text_muted.into(),
        accent: c.accent.into(),
        border: c.border.into(),
    }
}

// ── gpui-kit theme mapping ────────────────────────────────────────

fn channel(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn components(c: Rgba) -> [u8; 4] {
    [channel(c.r), channel(c.g), channel(c.b), channel(c.a)]
}

fn rgb_hex([r, g, b, _]: [u8; 4]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn hex(c: Rgba) -> SharedString {
    let [r, g, b, a] = components(c);
    if c.a >= 1.0 {
        rgb_hex([r, g, b, a]).into()
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}").into()
    }
}

/// CSS color literal for exported HTML (`#RRGGBB` or `rgba(r,g,b,a)`).
pub(crate) fn css_color(c: Rgba) -> String {
    if c.a >= 1.0 {
        rgb_hex(components(c))
    } else {
        let [r, g, b, _] = components(c);
        format!("rgba({r},{g},{b},{})", c.a)
    }
}

pub(crate) fn rgba_u8(c: Rgba) -> [u8; 4] {
    components(c)
}

fn relative_luminance(c: Rgba) -> f32 {
    let linearize = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(c.r) + 0.7152 * linearize(c.g) + 0.0722 * linearize(c.b)
}

/// Solid ink color (black or white) with the higher WCAG contrast on `bg`.
fn readable_on(bg: Rgba) -> SharedString {
    let l = relative_luminance(bg);
    let white_contrast = 1.05 / (l + 0.05);
    let black_contrast = (l + 0.05) / 0.05;
    if black_contrast >= white_contrast {
        "#000000".into()
    } else {
        "#FFFFFF".into()
    }
}

fn highlight_style_for(c: &ModeColors) -> HighlightThemeStyle {
    // All six presets pair their bubbles/panes with dark code blocks, so start
    // from dark-oriented syntax colors and pin the preset's code surface.
    let mut style = HighlightTheme::default_dark().style.clone();
    style.editor_background = Some(c.code_bg.into());
    style.editor_foreground = Some(c.code_text.into());
    style
}

fn theme_config_for(preset: ThemePreset) -> ThemeConfig {
    let c = colors_for(preset);
    let mut colors = ThemeConfigColors::default();

    colors.background = Some(hex(c.card));
    colors.foreground = Some(hex(c.text));
    colors.muted_foreground = Some(hex(c.text_muted));
    colors.muted = Some(hex(c.user_bg));
    colors.skeleton = Some(hex(c.surface));
    colors.border = Some(hex(c.border));
    colors.input = Some(hex(c.border));
    // Focused borders and rings use the brand accent instead of a gray band.
    colors.ring = Some(hex(c.accent));
    colors.drag_border = Some(hex(c.accent));
    colors.overlay = Some(hex(c.scrim));
    colors.window_border = Some(hex(c.border));
    // Popup menus use the old menu surface instead of the elevated dialog tone.
    colors.popover = Some(hex(c.surface));
    colors.popover_foreground = Some(hex(c.text));
    colors.group_box = Some(hex(c.recessed));
    colors.group_box_foreground = Some(hex(c.text));
    colors.group_box_title_foreground = Some(hex(c.text));
    colors.accordion = Some(hex(c.card));
    colors.description_list_label = Some(hex(c.surface));
    colors.description_list_label_foreground = Some(hex(c.text_muted));
    colors.selection = Some(hex(c.selection));
    colors.drop_target = Some(hex(c.selection));

    // `primary` is the brand accent; `accent` is the solid highlight fill
    // shared by dropdown rows, menu items, and list selections.
    colors.primary = Some(hex(c.accent));
    colors.primary_hover = Some(hex(c.accent_hover));
    colors.primary_active = Some(hex(c.accent_pressed));
    colors.primary_foreground = Some(hex(c.on_accent));
    colors.accent = Some(hex(c.accent));
    colors.accent_foreground = Some(hex(c.on_accent));

    colors.button = Some(hex(c.surface));
    colors.button_foreground = Some(hex(c.text));
    colors.button_hover = Some(hex(c.hover));
    colors.button_active = Some(hex(c.pressed));
    colors.button_primary = Some(hex(c.accent));
    colors.button_primary_hover = Some(hex(c.accent_hover));
    colors.button_primary_active = Some(hex(c.accent_pressed));
    colors.button_primary_foreground = Some(hex(c.on_accent));
    colors.button_secondary = Some(hex(c.surface));
    colors.button_secondary_hover = Some(hex(c.hover));
    colors.button_secondary_active = Some(hex(c.pressed));
    colors.button_secondary_foreground = Some(hex(c.text));
    colors.button_danger = Some(hex(c.danger));
    colors.button_danger_hover = Some(hex(c.danger_hover));
    colors.button_danger_active = Some(hex(c.danger_pressed));
    colors.button_danger_foreground = Some(hex(c.on_danger));
    colors.secondary = Some(hex(c.surface));
    colors.secondary_foreground = Some(hex(c.text));
    colors.secondary_hover = Some(hex(c.hover));
    colors.secondary_active = Some(hex(c.pressed));

    colors.caret = Some(hex(c.accent));
    colors.link = Some(hex(c.accent));
    colors.link_hover = Some(hex(c.accent_hover));
    colors.link_active = Some(hex(c.accent_pressed));

    colors.danger = Some(hex(c.danger));
    colors.danger_hover = Some(hex(c.danger_hover));
    colors.danger_active = Some(hex(c.danger_pressed));
    colors.danger_foreground = Some(hex(c.on_danger));
    colors.success = Some(hex(c.success));
    colors.success_foreground = Some(readable_on(c.success));
    colors.warning = Some(hex(c.warning));
    colors.warning_foreground = Some(readable_on(c.warning));
    colors.info = Some(hex(c.info));
    colors.info_foreground = Some(readable_on(c.info));

    colors.list = Some(hex(c.card));
    colors.list_even = Some(hex(c.card));
    colors.list_head = Some(hex(c.header));
    colors.list_hover = Some(hex(c.hover));
    colors.list_active_border = Some(hex(c.accent));
    colors.list_highlight_foreground = Some(hex(c.accent));
    colors.sidebar = Some(hex(c.panel));
    colors.sidebar_foreground = Some(hex(c.text));
    colors.sidebar_border = Some(hex(c.border));
    colors.sidebar_accent = Some(hex(c.hover));
    colors.sidebar_accent_foreground = Some(hex(c.text));
    colors.sidebar_primary = Some(hex(c.accent));
    colors.sidebar_primary_foreground = Some(hex(c.on_accent));

    colors.tab_bar = Some(hex(c.card));
    colors.tab_bar_segmented = Some(hex(c.surface));
    colors.tab = Some(hex(c.header));
    colors.tab_active = Some(hex(c.card));
    colors.tab_foreground = Some(hex(c.text));
    colors.tab_active_foreground = Some(hex(c.text));
    colors.title_bar = Some(hex(c.header));
    colors.title_bar_border = Some(hex(c.border));
    colors.status_bar = Some(hex(c.header));
    colors.status_bar_border = Some(hex(c.border));

    colors.scrollbar = Some(hex(rgba_f(0.0, 0.0, 0.0, 0.0)));
    colors.scrollbar_thumb = Some(hex(c.border_strong));
    colors.scrollbar_thumb_hover = Some(hex(c.text_muted));
    colors.progress_bar = Some(hex(c.accent));
    colors.slider_bar = Some(hex(c.accent));
    colors.switch = Some(hex(c.surface));
    colors.switch_thumb = Some("#FFFFFF".into());

    let mut config = ThemeConfig::default();
    config.name = format!("Crabot {}", preset.label()).into();
    config.mode = if preset.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    config.colors = colors;
    config.highlight = Some(highlight_style_for(c));
    config
}

static PRESET_CONFIGS: LazyLock<Vec<ThemeConfig>> =
    LazyLock::new(|| ThemePreset::ALL.into_iter().map(theme_config_for).collect());

/// Apply `preset` to the gpui-kit global theme, Base projection, and active palette.
pub(crate) fn apply_preset(preset: ThemePreset, cx: &mut GpuiApp) {
    // `apply_config` swaps this mode's config Rc inside the closure so `Theme::edit`
    // treats the theme as installed by the edit and never reloads defaults over it.
    let index = ThemePreset::ALL
        .iter()
        .position(|candidate| *candidate == preset)
        .expect("every ThemePreset is listed in ALL");
    let config = Rc::new(PRESET_CONFIGS[index].clone());
    Theme::update(cx, |theme| {
        theme.apply_config(&config);
        // gpui-component's 3px outer focus ring is too heavy; keep its 1px
        // tinted border style instead.
        theme.focus_ring = false;
    });
    cx.set_global(ActivePalette(colors_for(preset)));
    let appearance = if preset.is_dark() {
        WindowAppearance::Dark
    } else {
        WindowAppearance::Light
    };
    cx.set_window_appearance(Some(appearance));
}

/// Tracks the last native title bar state applied to the main window.
#[derive(Default)]
pub(crate) struct NativeTitlebarState {
    #[cfg(windows)]
    applied: Option<(ThemePreset, WindowAppearance)>,
}

impl NativeTitlebarState {
    /// Match the native non-client title bar to `preset` within platform limits.
    pub(crate) fn sync(&mut self, preset: ThemePreset, window: &gpui_kit::Window) {
        #[cfg(windows)]
        native_titlebar::apply(self, preset, window);
        #[cfg(not(windows))]
        {
            // macOS chrome follows `set_window_appearance`; Linux is WM-decorated.
            let _ = (preset, window);
        }
    }
}

#[cfg(windows)]
mod native_titlebar {
    use gpui_kit::{Rgba, Window};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };

    use super::{NativeTitlebarState, ThemePreset, colors_for, components};

    /// Pre-2004 Windows 10 attribute value for `DWMWA_USE_IMMERSIVE_DARK_MODE`.
    const DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1: i32 = 19;

    /// Win32 `COLORREF` layout (`0x00BBGGRR`), not `#RRGGBB`.
    fn colorref(color: Rgba) -> u32 {
        let [r, g, b, _] = components(color);
        u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
    }

    fn hwnd(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(raw) => Some(raw.hwnd.get() as HWND),
            _ => None,
        }
    }

    fn set_attribute<T>(hwnd: HWND, attribute: i32, value: &T) -> bool {
        let hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute as u32,
                std::ptr::from_ref(value).cast(),
                size_of::<T>() as u32,
            )
        };
        hr >= 0
    }

    pub(super) fn apply(state: &mut NativeTitlebarState, preset: ThemePreset, window: &Window) {
        let appearance = window.appearance();
        if state.applied == Some((preset, appearance)) {
            return;
        }
        let Some(hwnd) = hwnd(window) else {
            return;
        };

        // Reapply dark mode even when unchanged: GPUI resets it on ImmersiveColorSet.
        let dark: i32 = i32::from(preset.is_dark());
        if !set_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark)
            && !set_attribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1, &dark)
        {
            tracing::debug!("immersive dark title bar unsupported");
        }

        // Win11 caption colors; Win10 rejects both and keeps the dark/light caption.
        let colors = colors_for(preset);
        let _ = set_attribute(hwnd, DWMWA_CAPTION_COLOR, &colorref(colors.header));
        let _ = set_attribute(hwnd, DWMWA_TEXT_COLOR, &colorref(colors.text));

        // Frame refresh is only needed when dark mode or OS appearance changed.
        let refresh_frame = state.applied.is_none_or(|(prev, prev_appearance)| {
            prev.is_dark() != preset.is_dark() || prev_appearance != appearance
        });
        if refresh_frame {
            let ok = unsafe {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                )
            };
            if ok == 0 {
                tracing::debug!("title bar frame refresh failed");
            }
        }
        state.applied = Some((preset, appearance));
    }
}

/// Markdown rich-text style for the active preset: themed code block surface,
/// preset highlight theme, and borderless inline-code text (like 1.6.0).
pub(crate) fn markdown_style(cx: &GpuiApp, font_scale: f32) -> TextViewStyle {
    let c = active_colors(cx);
    // Keep code blocks on the UI font scale and scroll long lines horizontally.
    let mut code_block = StyleRefinement::default()
        .bg(c.code_bg)
        .text_color(c.code_text)
        .border_color(c.code_border)
        .text_size(px(13.0 * font_scale))
        .whitespace_nowrap();
    code_block.overflow.x = Some(Overflow::Scroll);
    TextViewStyle {
        highlight_theme: cx.theme().highlight_theme.clone(),
        code_block,
        inline_code: HighlightStyle {
            background_color: Some(cx.theme().transparent),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Stable element id for a preset's settings swatch button.
pub(crate) fn swatch_id(preset: ThemePreset) -> &'static str {
    match preset {
        ThemePreset::MidnightGraphite => "theme-swatch-midnight-graphite",
        ThemePreset::MoonlitOcean => "theme-swatch-moonlit-ocean",
        ThemePreset::DuskEmber => "theme-swatch-dusk-ember",
        ThemePreset::SoftGraphite => "theme-swatch-soft-graphite",
        ThemePreset::DaylightOcean => "theme-swatch-daylight-ocean",
        ThemePreset::SunlitEmber => "theme-swatch-sunlit-ember",
    }
}
