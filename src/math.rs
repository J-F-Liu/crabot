//! TeX formula rendering to self-contained SVG through RaTeX.

use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color, math_style::MathStyle};

/// A rendered formula and its pixel geometry at the requested font size.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedFormula {
    pub svg: String,
    pub width: f32,
    pub height: f32,
    /// Distance from the top edge to the formula baseline.
    pub baseline: f32,
}

/// Render `source` to self-contained SVG at `font_size` pixels per em.
///
/// Renderer panics are reported as errors so callers can fall back safely.
pub fn render_formula(
    source: &str,
    display: bool,
    font_size: f32,
    rgba: [u8; 4],
) -> Result<RenderedFormula, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        render_formula_inner(source, display, font_size, rgba)
    }))
    .unwrap_or_else(|_| Err("formula renderer panicked".to_string()))
}

fn render_formula_inner(
    source: &str,
    display: bool,
    font_size: f32,
    rgba: [u8; 4],
) -> Result<RenderedFormula, String> {
    if !font_size.is_finite() || font_size <= 0.0 {
        return Err("invalid formula font size".to_string());
    }

    let nodes = ratex_parser::parse(source).map_err(|error| error.to_string())?;
    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let color = Color::new(
        f32::from(rgba[0]) / 255.0,
        f32::from(rgba[1]) / 255.0,
        f32::from(rgba[2]) / 255.0,
        f32::from(rgba[3]) / 255.0,
    );
    let options = LayoutOptions::default().with_style(style).with_color(color);
    let display_list = to_display_list(&layout(&nodes, &options));

    let em = f64::from(font_size);
    let padding = (em * 0.08).max(1.0);
    let raw_svg = render_to_svg(
        &display_list,
        &SvgOptions {
            font_size: em,
            padding,
            stroke_width: em / 40.0 * 1.5,
            embed_glyphs: true,
            font_dir: String::new(),
        },
    );
    let width = (display_list.width * em + 2.0 * padding) as f32;
    let height = ((display_list.height + display_list.depth) * em + 2.0 * padding) as f32;
    let baseline = (display_list.height * em + padding) as f32;
    let svg = pixel_sized_svg(&raw_svg);

    Ok(RenderedFormula {
        svg,
        width,
        height,
        baseline,
    })
}

/// Re-wrap TeX source in its original inline or display delimiters.
pub fn delimited_source(source: &str, display: bool) -> String {
    if display {
        format!("$${source}$$")
    } else {
        format!("${source}$")
    }
}

/// Drop the `pt` suffix on RaTeX's root `width`/`height`, which already hold the
/// exact user-unit values of `viewBox`, so SVG dimensions match widget layout.
fn pixel_sized_svg(svg: &str) -> String {
    if !svg.starts_with("<svg ") {
        return svg.to_owned();
    }
    let Some(tag_end) = svg.find('>') else {
        return svg.to_owned();
    };
    let mut out = String::with_capacity(svg.len());
    out.push_str(&svg[..tag_end].replace("pt\"", "\""));
    out.push_str(&svg[tag_end..]);
    out
}
