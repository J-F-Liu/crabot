//! Six ambient-light theme presets backed by gpui-kit's global theme.

use std::rc::Rc;
use std::sync::LazyLock;

use crabot::palette::{self, PaletteColor};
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

/// Generates the GPUI view of `palette::ModeColors` from one field list.
///
/// The exhaustive destructuring in `convert_palette` makes adding/removing a
/// palette field a compile error here instead of silently drifting.
macro_rules! mode_colors {
    ($($(#[$meta:meta])* $field:ident),+ $(,)?) => {
        /// Source colors of one ambient-light preset, shared by UI tokens and swatches.
        /// The color data lives in `crabot_config::palette`; this is the GPUI view.
        pub(crate) struct ModeColors {
            $(
                $(#[$meta])*
                pub(crate) $field: Rgba,
            )+
        }

        fn convert_palette(c: &palette::ModeColors) -> ModeColors {
            let palette::ModeColors { $($field,)+ } = c;
            ModeColors { $($field: gpui_rgba(*$field),)+ }
        }
    };
}

mode_colors! {
    bg,
    panel,
    card,
    surface,
    hover,
    pressed,
    recessed,
    header,
    dialog,
    border,
    border_strong,
    text,
    text_muted,
    accent,
    accent_hover,
    accent_pressed,
    on_accent,
    user_bg,
    assistant_bg,
    tool_bg,
    tool_content_bg,
    tool_content_border,
    tool_accent,
    success,
    danger,
    danger_hover,
    danger_pressed,
    danger_text,
    on_danger,
    warning,
    info,
    diff_add,
    diff_del,
    reasoning_bg,
    reasoning_border,
    role_user,
    #[allow(dead_code)] // palette parity; consumed by the HTML exporter in crabot-agent
    role_tool,
    code_bg,
    code_border,
    code_text,
    scrim,
    selection,
}

fn rgba_f(r: f32, g: f32, b: f32, a: f32) -> Rgba {
    Rgba { r, g, b, a }
}

fn gpui_rgba(c: PaletteColor) -> Rgba {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

pub(crate) fn colors_for(preset: ThemePreset) -> &'static ModeColors {
    static CONVERTED: LazyLock<[ModeColors; 6]> = LazyLock::new(|| {
        [
            convert_palette(palette::colors_for(ThemePreset::MidnightGraphite)),
            convert_palette(palette::colors_for(ThemePreset::MoonlitOcean)),
            convert_palette(palette::colors_for(ThemePreset::DuskEmber)),
            convert_palette(palette::colors_for(ThemePreset::SoftGraphite)),
            convert_palette(palette::colors_for(ThemePreset::DaylightOcean)),
            convert_palette(palette::colors_for(ThemePreset::SunlitEmber)),
        ]
    });
    &CONVERTED[match preset {
        ThemePreset::MidnightGraphite => 0,
        ThemePreset::MoonlitOcean => 1,
        ThemePreset::DuskEmber => 2,
        ThemePreset::SoftGraphite => 3,
        ThemePreset::DaylightOcean => 4,
        ThemePreset::SunlitEmber => 5,
    }]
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

fn rgb_hex([r, g, b, _]: [u8; 4]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn hex(c: Rgba) -> SharedString {
    let [r, g, b, a] = rgba_u8(c);
    if c.a >= 1.0 {
        rgb_hex([r, g, b, a]).into()
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}").into()
    }
}

pub(crate) fn rgba_u8(c: Rgba) -> [u8; 4] {
    palette::rgba_u8(PaletteColor {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    })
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
    colors.list_active = Some(hex(c.accent));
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

    use super::{NativeTitlebarState, ThemePreset, colors_for, rgba_u8};

    /// Pre-2004 Windows 10 attribute value for `DWMWA_USE_IMMERSIVE_DARK_MODE`.
    const DWMWA_USE_IMMERSIVE_DARK_MODE_PRE_20H1: i32 = 19;

    /// Win32 `COLORREF` layout (`0x00BBGGRR`), not `#RRGGBB`.
    fn colorref(color: Rgba) -> u32 {
        let [r, g, b, _] = rgba_u8(color);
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
