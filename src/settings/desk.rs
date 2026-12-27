//! The desktop in small: the notch, the taskbar and its panel as the
//! settings have them, on a made-up picture. Nothing of the real screen is
//! read for it.

use super::window::draw_mini;
use crate::config::{self, BarShape, BarWidth, BatteryOpens, Config, Idle, Rgba, Shape, Theme};
use crate::layout::RectF;
use crate::taskbar::frame::{self, Words};
use crate::taskbar::layout::Contents;
use crate::taskbar::geometry::Side;
use crate::ui::painter::{Align, Painter, TextStyle};

/// The apps on it: only colours, no one's icons.
const APPS: [Rgba; 6] = [
    Rgba(0xF2, 0xA6, 0x3B, 0xFF),
    Rgba(0x4C, 0x8D, 0xF0, 0xFF),
    Rgba(0x3F, 0xB9, 0x7C, 0xFF),
    Rgba(0xE2, 0x5B, 0x6A, 0xFF),
    Rgba(0x8E, 0x73, 0xE8, 0xFF),
    Rgba(0xD8, 0xDC, 0xE3, 0xFF),
];

fn with(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// How solid the glass is drawn: there is no blur behind a small picture, so
/// what shows through is a little less than on the screen.
fn glass(t: &Theme) -> Rgba {
    with(t.tint, t.tint.3.max(0x70))
}

/// Draws it in `r`, `k` times as large as the real things. `open` opens the
/// notch, from 0 to 1.
pub fn draw(p: &mut Painter, r: RectF, cfg: &Config, k: f32, open: f32) {
    let theme = cfg.active_theme().clone();
    picture(p, r);
    p.push_clip(r);
    p.scaled((r.x, r.y), k, |p| {
        let screen = RectF { x: 0.0, y: 0.0, w: r.w / k, h: r.h / k };
        p.in_theme(&theme, |p| {
            taskbar(p, screen, cfg, &theme, open);
            notch(p, screen, cfg, &theme, open);
        });
    });
    p.pop_clip();
}

/// A calm evening sky.
fn picture(p: &mut Painter, r: RectF) {
    const ROUND: f32 = 12.0;
    p.round_rect(r, ROUND, Rgba(0x2C, 0x3A, 0x57, 0xFF));
    p.sheen(r, ROUND, Rgba(0x86, 0xA8, 0xD8, 0xFF), 0x70);
    p.push_clip(r.inset(3.0));
    p.glow(r.x + r.w * 0.3, r.y + r.h * 1.05, r.w * 0.36, Rgba(0xF0, 0x8E, 0x6A, 0xC0));
    p.glow(r.x + r.w * 0.72, r.y + r.h * 0.95, r.w * 0.3, Rgba(0xB4, 0x6C, 0xC4, 0x90));
    p.pop_clip();
}

fn notch(p: &mut Painter, screen: RectF, cfg: &Config, theme: &Theme, open: f32) {
    let isl = &cfg.island;
    let hangs = isl.shape == Shape::Hanging;
    let scale = isl.clock_scale();
    // The glasses alone make it as wide as they are.
    let w = if matches!(isl.idle, Idle::Logo) { isl.collapsed_w.min(150.0) } else { isl.collapsed_w };
    let top = if hangs { 0.0 } else { isl.top_offset.max(6.0) };
    let shut = RectF { x: (screen.w - w) / 2.0, y: top, w, h: isl.collapsed_h * scale.min(1.2) };
    let (ow, oh) = crate::layout::island_size_dip(isl, crate::layout::SizeClass::Expanded);
    let small = ((screen.h * 0.62) / oh).min(1.0);
    let wide = RectF { x: (screen.w - ow * small) / 2.0, y: top, w: ow * small, h: oh * small };
    let mix = |a: f32, b: f32| a + (b - a) * open;
    let r = RectF { x: mix(shut.x, wide.x), y: top, w: mix(shut.w, wide.w), h: mix(shut.h, wide.h) };
    let radius = mix(isl.radius_collapsed.min(shut.h / 2.0), isl.radius_expanded * small);
    let edge = config::accent::edge(theme).map(|c| with(c, 0xC0));
    if open > 0.6 {
        return draw_mini(p, r, radius, None, hangs);
    }
    if hangs {
        let line = crate::render::shoulder::outline(r, crate::layout::SHOULDER_DIP, radius);
        p.fill_polygon(&line, glass(theme));
        if let Some(c) = edge {
            p.stroke(&line, 1.0, c);
        }
    } else {
        p.round_rect(r, r.h / 2.0, glass(theme));
        if let Some(c) = edge {
            p.round_rect_stroke(r, r.h / 2.0, 1.0, c);
        }
    }
    if open > 0.2 {
        return;
    }
    let face = crate::ui::timeface::Face::of(isl);
    match isl.idle {
        Idle::Logo => p.glasses(r.x + r.w / 2.0 - 18.0, r.y + r.h / 2.0 - 7.0, 36.0, theme.accent, theme.text),
        Idle::Clock => crate::app::draw_idle(p, r, theme, isl.clock_date, face, None, None, scale),
        Idle::Both => {
            crate::app::draw_logo(p, r, theme, [(0.0, theme.accent); 2], None, None, Some(face), scale);
        }
        _ => {}
    }
}

fn app(p: &mut Painter, cell: RectF, c: Rgba, size: f32) {
    let r = RectF { x: cell.x + (cell.w - size) / 2.0, y: cell.y + (cell.h - size) / 2.0, w: size, h: size };
    p.round_rect(r, size * 0.28, c);
    p.sheen(r, size * 0.28, Rgba(0xFF, 0xFF, 0xFF, 0xFF), 0x48);
}

/// Windows' own, while ours is off.
fn windows_bar(p: &mut Painter, screen: RectF) {
    const H: f32 = 46.0;
    let r = RectF { y: screen.h - H, h: H, ..screen };
    p.block(r, Rgba(0x1E, 0x24, 0x30, 0xE4));
    let from = (screen.w - 38.0 * APPS.len() as f32) / 2.0;
    for (i, c) in APPS.iter().enumerate() {
        app(p, RectF { x: from + 38.0 * i as f32, w: 38.0, ..r }, with(*c, 0x90), 22.0);
    }
}

fn taskbar(p: &mut Painter, screen: RectF, cfg: &Config, theme: &Theme, open: f32) {
    let bar = &cfg.taskbar;
    if !bar.enabled {
        return windows_bar(p, screen);
    }
    let thick = bar.height_dip();
    let time = crate::taskbar::clock::clock_text().0;
    let what = Contents { no_start: !bar.start, tasks: APPS.len(), net: bar.network, sound: bar.sound, battery: true, clock: bar.clock, ..Contents::EMPTY };
    let framed = bar.shape == BarShape::Frame && bar.width == BarWidth::Fit;
    let (parts, whole) = frame::layout(thick, screen.w - 24.0, false, what, Words { low: false, clock: time.chars().count() }, frame::BUTTON);
    let gap = if bar.shape == BarShape::Notch || (bar.width == BarWidth::Full && !framed) { 0.0 } else { bar.gap.max(6.0) };
    let (x, y) = ((screen.w - parts.len) / 2.0, screen.h - thick - gap);
    let fill = glass(theme);
    let hair = with(theme.text, 0x30);
    p.scaled((x, y), 1.0, |p| {
        let body = RectF { x: -4.0, y: 0.0, w: parts.len + 8.0, h: thick };
        if framed {
            let line = frame::outline(&whole, Side::Bottom);
            p.shape(&line, None, fill);
            p.shape(&line, Some(1.0), hair);
            for g in [Some(whole.apps), whole.now].into_iter().flatten() {
                p.bar(frame::on_brow(g, Side::Bottom, g.w - 2.0 * frame::RADIUS, 1.5), with(theme.text, 0x38));
            }
        } else if bar.width == BarWidth::Full {
            let all = RectF { x: -x, w: screen.w, ..body };
            p.block(all, fill);
            p.block(RectF { h: 1.0, ..all }, hair);
        } else if bar.shape == BarShape::Notch {
            // Flat below: that part is past the screen's edge.
            let r = RectF { h: thick + 24.0, ..body };
            p.round_rect(r, 16.0, fill);
            p.round_rect_stroke(r, 16.0, 1.0, hair);
        } else {
            p.round_rect(body, thick / 2.0, fill);
            p.round_rect_stroke(body, thick / 2.0, 1.0, hair);
        }
        if bar.start {
            let c = parts.start;
            p.glasses(c.x + c.w / 2.0 - 17.0, c.y + c.h / 2.0 - 6.5, 34.0, theme.accent, theme.text);
        }
        let size = 24.0 * bar.icons.clamp(100.0, 150.0) / 100.0;
        for (i, (cell, c)) in parts.tasks.iter().zip(APPS).enumerate() {
            app(p, *cell, c, size.min(thick - 12.0));
            if i == 1 {
                p.bar(frame::on_brow(*cell, Side::Bottom, frame::CURRENT.0, frame::CURRENT.1), theme.accent);
            }
        }
        for (cell, glyph) in [(parts.net, '\u{E701}'), (parts.sound, '\u{E994}')] {
            if let Some(c) = cell {
                p.icon(glyph, c, 15.0, theme.text);
            }
        }
        if let Some(c) = parts.battery {
            let r = RectF { x: c.x + c.w / 2.0 - 8.5, y: c.y + c.h / 2.0 - 8.5, w: 17.0, h: 17.0 };
            p.ring(r, 1.0, 2.5, with(theme.text, 0x30));
            p.ring(r, 0.7, 2.5, theme.text);
        }
        if let Some(c) = parts.clock {
            p.text(&time, c, &TextStyle { size: 13.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
        }
        if let (true, BatteryOpens::Panel, Some(now)) = (screen.h > 190.0 && screen.w > 560.0, bar.battery, whole.now) {
            // One thing at a time: it makes room for the open notch.
            let shown = 1.0 - open;
            if shown > 0.02 {
                let fade = |c: Rgba| with(c, (f32::from(c.3) * shown) as u8);
                panel(p, now, theme, fade);
            }
        }
    });
}

/// Quick settings, over the lens it comes from.
fn panel(p: &mut Painter, now: RectF, theme: &Theme, fade: impl Fn(Rgba) -> Rgba) {
    let w = now.w.max(132.0);
    let r = RectF { x: now.x + now.w - w, y: now.y - 8.0 - 78.0, w, h: 78.0 };
    p.lens(r, 11.0, fade(glass(theme)));
    p.lens_edge(r, 11.0, 1.0, fade(with(theme.text, 0x30)));
    let step = (w - 20.0) / 4.0;
    for i in 0..4 {
        let tile = RectF { x: r.x + 10.0 + step * i as f32 + 2.0, y: r.y + 12.0, w: step - 4.0, h: 24.0 };
        p.round_rect(tile, 8.0, fade(if i % 3 == 0 { theme.accent } else { with(theme.text, 0x20) }));
    }
    p.slider(RectF { x: r.x + 12.0, y: r.y + 48.0, w: w - 24.0, h: 16.0 }, 0.6, fade(theme.accent));
}
