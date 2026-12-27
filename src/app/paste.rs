//! Prompt paste: clipboard images become attachments.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crabot::tools::unique_image_path;
use crabot::user::{AttachmentKind, UserAttachment};

use super::task::AppTask;
use super::{App, Message, PromptEvent};

/// Workspace-relative folder holding pasted images.
const PASTED_IMAGE_DIR: &str = ".agent/attachments";
/// Cap rasterized SVG canvas dimensions to bound memory use on untrusted SVGs.
const MAX_SVG_SIDE: f32 = 4096.0;

/// Save pasted images off the UI thread and report the batch result.
pub(crate) fn store_images(app: &App, images: Vec<Arc<gpui_kit::Image>>) -> AppTask {
    if images.is_empty() {
        return AppTask::none();
    }
    let dir = image_dir(app);
    AppTask::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                images
                    .iter()
                    .map(|image| save_image(image, &dir))
                    .collect::<Vec<Result<UserAttachment, String>>>()
            })
            .await
            .unwrap_or_else(|error| vec![Err(format!("clipboard image task failed: {error}"))])
        },
        |results| Message::Prompt(PromptEvent::ClipboardImagesProcessed(results)),
    )
}

/// Workspace scratch dir, or the config dir before a workspace is picked.
fn image_dir(app: &App) -> PathBuf {
    let workspace = &app.prompt.workspace.1;
    if workspace.is_dir() {
        workspace.join(PASTED_IMAGE_DIR)
    } else {
        crabot::setup::config_dir().join("attachments")
    }
}

/// Decode clipboard image bytes to RGBA, rasterizing SVGs and using GPUI's format tag when needed.
fn decode_clipboard_rgba(image: &gpui_kit::Image) -> Result<image::RgbaImage, String> {
    if image.format == gpui_kit::ImageFormat::Svg {
        return rasterize_svg(&image.bytes);
    }
    image::load_from_memory(&image.bytes)
        .map(|decoded| decoded.to_rgba8())
        .map_err(|error| format!("Failed to decode pasted image: {error}"))
}

/// Rasterize an SVG clipboard image onto a transparent RGBA canvas.
fn rasterize_svg(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
        .map_err(|error| format!("Failed to parse pasted SVG: {error}"))?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return Err("Pasted SVG has an invalid size".to_string());
    }

    let scale = (MAX_SVG_SIDE / w).min(MAX_SVG_SIDE / h).min(1.0);
    let pixel_w = (w * scale).round().max(1.0) as u32;
    let pixel_h = (h * scale).round().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixel_w, pixel_h)
        .ok_or_else(|| "Pasted SVG canvas is too large".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(pixel_w as f32 / w, pixel_h as f32 / h),
        &mut pixmap.as_mut(),
    );

    // tiny-skia stores premultiplied RGBA; PNG encoding expects straight alpha.
    let mut rgba = Vec::with_capacity((pixel_w * pixel_h * 4) as usize);
    for px in pixmap.data().as_chunks::<4>().0 {
        let alpha = u32::from(px[3]);
        // Premultiplied pixels with alpha 0 already have zero channels; max(1) avoids div-by-zero.
        let unmul =
            |channel: u8| ((u32::from(channel) * 255 + alpha / 2) / alpha.max(1)).min(255) as u8;
        rgba.extend_from_slice(&[unmul(px[0]), unmul(px[1]), unmul(px[2]), px[3]]);
    }
    image::RgbaImage::from_raw(pixel_w, pixel_h, rgba)
        .ok_or_else(|| "Pasted SVG pixel buffer mismatch".to_string())
}

fn save_image(image: &gpui_kit::Image, dir: &Path) -> Result<UserAttachment, String> {
    let pixels = decode_clipboard_rgba(image)?;

    std::fs::create_dir_all(dir)
        .map_err(|error| format!("Failed to create {}: {error}", dir.display()))?;
    let path = unique_image_path(dir, "pasted");
    image::DynamicImage::ImageRgba8(pixels)
        .save(&path)
        .map_err(|error| format!("Failed to save {}: {error}", path.display()))?;

    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("image");
    if let Err(reason) = crabot::tools::probe(&path, name) {
        let _ = std::fs::remove_file(&path);
        return Err(reason);
    }
    Ok(UserAttachment::new(
        AttachmentKind::Image,
        path.to_string_lossy(),
    ))
}
