//! Where the ask compose box and chat card stand inside the timeline band: by their highlighted
//! selection until moved, clamped inside the chat area, and following the window's scrolling.

use rune::Cx;

use super::ThreadAnchor;

pub(super) const GAP: f32 = 8.0;
pub(super) const COMPOSE_W: f32 = 340.0;
pub(super) const CHAT_W: f32 = 380.0;
pub(super) const CHAT_MIN_W: f32 = 280.0;
pub(super) const CHAT_MIN_H: f32 = 180.0;
pub(super) const CHAT_MAX_H: f32 = 440.0;

pub(super) struct Measure {
    pub vw: f32,
    pub origin: [f32; 2],
    /// `[x, y, w, h]` of the timeline's visible chat band in zoomed-shell points.
    pub band: [f32; 4],
    /// The anchor's selected line boxes in zoomed-shell points.
    pub anchor_rects: Option<Vec<[f32; 4]>>,
}

pub(super) fn measure<H: 'static>(
    cx: &Cx<H>,
    narrow: bool,
    session: &str,
    anchor: Option<&ThreadAnchor>,
) -> Measure {
    let [vw, vh] = cx.layout_size("zoom").unwrap_or([f32::INFINITY, f32::INFINITY]);
    let origin = cx.layout_with("zoomed", |r| [r[0], r[1]]).unwrap_or([0.0, 0.0]);
    let shell = |r: [f32; 4]| [r[0] - origin[0], r[1] - origin[1], r[2], r[3]];
    let scroll = cx.window_layout(&format!("scroll-{session}")).map(shell);
    let dock = cx.window_layout("composer-dock").or_else(|| cx.window_layout("dock")).map(shell);
    let header = if narrow { 0.0 } else { session_view::style::HEADER_H };
    let shell_band = if vw.is_finite() && vh.is_finite() {
        [0.0, header, vw, (vh - header).max(0.0)]
    } else {
        [0.0, header, 800.0, 600.0]
    };
    let band = match scroll {
        _ if anchor.is_some_and(|a| a.panel) => shell_band,
        Some(v) => {
            let top = v[1];
            let bottom = v[1] + v[3];
            let dock_y = dock.map_or(bottom, |d| d[1]);
            let band_top = top + header;
            [v[0], band_top, v[2], (bottom.min(dock_y) - band_top).max(0.0)]
        }
        None => shell_band,
    };
    let anchor_rects = anchor.and_then(|a| {
        let o = cx.window_layout(&a.path).map(shell)?;
        Some(a.rects.iter().map(|r| [o[0] + r[0], o[1] + r[1], r[2], r[3]]).collect())
    });
    Measure { vw, origin, band, anchor_rects }
}

pub(super) struct Fit {
    pub top: f32,
    pub bottom: f32,
    pub center_x: f32,
}

pub(super) fn anchor_fit(band: [f32; 4], rects: &[[f32; 4]]) -> Option<Fit> {
    let visible: Vec<&[f32; 4]> = rects
        .iter()
        .filter(|r| r[1] + r[3] > band[1] && r[1] < band[1] + band[3])
        .collect();
    let shown: Vec<&[f32; 4]> = if visible.is_empty() { rects.iter().collect() } else { visible };
    if shown.is_empty() {
        return None;
    }
    let top = shown.iter().map(|r| r[1]).fold(f32::INFINITY, f32::min);
    let bottom = shown.iter().map(|r| r[1] + r[3]).fold(f32::NEG_INFINITY, f32::max);
    let left = shown.iter().map(|r| r[0]).fold(f32::INFINITY, f32::min);
    let right = shown.iter().map(|r| r[0] + r[2]).fold(f32::NEG_INFINITY, f32::max);
    Some(Fit { top, bottom, center_x: (left + right) * 0.5 })
}

pub(super) fn clamp_x(band: [f32; 4], width: f32, desired: Option<f32>) -> f32 {
    let lo = band[0] + GAP;
    let hi = band[0] + band[2] - width - GAP;
    let x = desired.unwrap_or_else(|| band[0] + (band[2] - width) * 0.5);
    if hi < lo {
        band[0] + (band[2] - width) * 0.5
    } else {
        x.clamp(lo, hi)
    }
}

pub(super) fn clamp_y(band: [f32; 4], height: f32, desired: f32) -> f32 {
    let lo = band[1] + GAP;
    let hi = band[1] + band[3] - height - GAP;
    if hi < lo {
        band[1] + GAP
    } else {
        desired.clamp(lo, hi)
    }
}

/// Top for a box of `height` beside its anchor: above a short or backward selection, otherwise
/// below, choosing the other side when the preferred one doesn't fit, and clamping inside the
/// chat band.
pub(super) fn beside_anchor(band: [f32; 4], height: f32, fit: &Fit, short: bool, backward: bool) -> f32 {
    let above = fit.top - height - GAP;
    let below = fit.bottom + GAP;
    let lo = band[1] + GAP;
    let hi = band[1] + band[3] - height - GAP;
    let fits = |y: f32| hi >= lo && y >= lo && y <= hi;
    let preferred = if short || backward { above } else { below };
    let other = if short || backward { below } else { above };
    let chosen = if fits(preferred) {
        preferred
    } else if fits(other) {
        other
    } else {
        preferred
    };
    clamp_y(band, height, chosen)
}

/// Clamps a moved chat card's top-left inside the chat band.
pub(super) fn clamp_pos(band: [f32; 4], pos: [f32; 2], width: f32, height: f32) -> [f32; 2] {
    [clamp_x(band, width, Some(pos[0])), clamp_y(band, height, pos[1])]
}
