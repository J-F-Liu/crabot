//! Screen geometry in each platform's native units: physical pixels on
//! Windows, raw X pixels on Linux, and points on macOS.

use xcap::Monitor;

/// The platform's screen unit, for tool-result text.
#[cfg(target_os = "macos")]
pub(crate) const UNIT: &str = "pt";
#[cfg(not(target_os = "macos"))]
pub(crate) const UNIT: &str = "px";

/// Whether a scale factor can be used.
fn usable(scale: f32) -> bool {
    scale.is_finite() && scale > 0.0
}

/// A usable scale factor, defaulting to 1.
pub(crate) fn scale_factor(scale: Option<f32>) -> f32 {
    scale.filter(|scale| usable(*scale)).unwrap_or(1.0)
}

/// A monitor's geometry in native screen units, with its usable scale factor.
pub(crate) struct MonitorGeometry {
    pub position: Option<(i32, i32)>,
    pub width: u32,
    pub height: u32,
    /// `None` when XCap did not report a usable scale factor.
    pub scale: Option<f32>,
    /// True when X11 scaling was undone, so the size may be one unit short.
    pub rounding_gap: bool,
}

/// Read a monitor's geometry and scale in native screen units.
pub(crate) fn monitor_geometry(monitor: &Monitor) -> MonitorGeometry {
    let scale = monitor.scale_factor().ok().filter(|scale| usable(*scale));
    let (position, width, height) = native_geometry(
        monitor.x().ok().zip(monitor.y().ok()),
        monitor.width().unwrap_or_default(),
        monitor.height().unwrap_or_default(),
        scale,
    );
    // X11 scale division truncates before we multiply back.
    let rounding_gap = cfg!(target_os = "linux") && scale.is_some_and(|scale| scale != 1.0);
    MonitorGeometry {
        position,
        width,
        height,
        scale,
        rounding_gap,
    }
}

/// A monitor's position and size in native screen units.
#[cfg(target_os = "linux")]
fn native_geometry(
    position: Option<(i32, i32)>,
    width: u32,
    height: u32,
    scale: Option<f32>,
) -> (Option<(i32, i32)>, u32, u32) {
    // XCap divides X11 monitor geometry by the desktop scale; everything else is raw.
    let scale = f64::from(scale_factor(scale));
    let side = |value: u32| (f64::from(value) * scale).round() as u32;
    let point = |(x, y): (i32, i32)| {
        (
            (f64::from(x) * scale).round() as i32,
            (f64::from(y) * scale).round() as i32,
        )
    };
    (position.map(point), side(width), side(height))
}

/// A monitor's position and size in native screen units.
#[cfg(not(target_os = "linux"))]
fn native_geometry(
    position: Option<(i32, i32)>,
    width: u32,
    height: u32,
    _scale: Option<f32>,
) -> (Option<(i32, i32)>, u32, u32) {
    (position, width, height)
}

/// Capture pixels per native screen unit along each axis.
///
/// Retina captures have more pixels than their point size, and XCap scales
/// some window captures; assumes a uniform scale with no frame offset.
pub(crate) fn capture_scale(native: (u32, u32), pixels: (u32, u32)) -> (f64, f64) {
    let axis = |native: u32, pixels: u32| {
        if native == 0 {
            1.0
        } else {
            f64::from(pixels) / f64::from(native)
        }
    };
    (axis(native.0, pixels.0), axis(native.1, pixels.1))
}
