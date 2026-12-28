//! Painter: a small drawing toolkit over Direct2D + DirectWrite.
//!
//! All coordinates are DIPs relative to the island content's top-left corner;
//! they are scaled to the monitor's DPI so text stays crisp.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::UI::Composition::CompositionDrawingSurface;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_LAYER_PARAMETERS1, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1DeviceContext5, ID2D1SvgDocument, ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_READING_DIRECTION_RIGHT_TO_LEFT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::WinRT::Composition::ICompositionDrawingSurfaceInterop;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

use crate::config::look::{Corners, Graph, Lettering, Mark, Parts, Slide};
use crate::config::{Rgba, Theme};
use crate::i18n::Lang;
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::hover::Shape;

/// Drawings are this many units wide and high.
const SVG_SIDE: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: u16,
    pub color: Rgba,
    pub align: Align,
    /// Single line with "…" when too long; otherwise wraps.
    pub ellipsis: bool,
    /// Monospaced digits (times, counters).
    pub mono: bool,
    /// Slanted, as in a book, whatever the theme's lettering.
    pub serif: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self { size: 12.5, weight: 400, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Left, ellipsis: true, mono: false, serif: false }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
enum Family {
    Text(Lettering),
    Icon,
    Mono,
    Slanted,
}

/// Text formats are cached by (size, weight, family, align, single line,
/// language): the language's locale picks the glyphs DirectWrite falls back to.
#[derive(Default)]
pub struct TextCache {
    formats: RefCell<HashMap<(u32, u16, Family, Align, bool, Lang, bool), IDWriteTextFormat>>,
}

fn d2d_color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.0 as f32 / 255.0, g: c.1 as f32 / 255.0, b: c.2 as f32 / 255.0, a: c.3 as f32 / 255.0 }
}

fn d2d_rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h }
}

pub struct Painter<'a> {
    pub ctx: ID2D1DeviceContext,
    pub theme: &'a Theme,
    dwrite: &'a IDWriteFactory,
    cache: &'a TextCache,
    brush: ID2D1SolidColorBrush,
    /// The filled shapes drawn so far, for the light under the pointer; `None`
    /// where nobody asks for them.
    shapes: Option<Vec<Shape>>,
}

/// Sets `ctx` up for DIPs at `scale`. The surface may be an atlas: `offset`
/// (pixels) is where ours starts, another place each time. The scale is in the
/// transform, not the DPI: there Direct2D rounds text to whole DIPs of the
/// atlas, and it would shake from one frame to the next.
fn place(ctx: &ID2D1DeviceContext, scale: f32, offset: POINT) {
    unsafe {
        ctx.SetDpi(96.0, 96.0);
        ctx.SetTransform(&Matrix3x2 { m11: scale, m12: 0.0, m21: 0.0, m22: scale, m31: offset.x as f32, m32: offset.y as f32 });
    }
}

/// Begins drawing on a composition surface, runs `f`, ends drawing.
/// The surface is cleared to transparent first.
pub fn draw_on<F: FnOnce(&mut Painter)>(
    surface: &CompositionDrawingSurface,
    dwrite: &IDWriteFactory,
    cache: &TextCache,
    theme: &Theme,
    scale: f32,
    f: F,
) -> Result<()> {
    draw_once(surface, dwrite, cache, theme, scale, f).inspect_err(|e| crate::render::lost::on_error(e.code()))
}

fn draw_once<F: FnOnce(&mut Painter)>(
    surface: &CompositionDrawingSurface,
    dwrite: &IDWriteFactory,
    cache: &TextCache,
    theme: &Theme,
    scale: f32,
    f: F,
) -> Result<()> {
    unsafe {
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        let ctx: ID2D1DeviceContext = interop.BeginDraw(None, &mut offset)?;
        place(&ctx, scale, offset);
        ctx.Clear(Some(&D2D1_COLOR_F::default()));
        let brush = ctx.CreateSolidColorBrush(&d2d_color(theme.text), None)?;
        let mut p = Painter { ctx, theme, dwrite, cache, brush, shapes: None };
        f(&mut p);
        interop.EndDraw()
    }
}

/// What `f` draws, `w` by `h` DIP, as a picture (its corner at 0, 0).
pub fn picture(dev: &RenderDevice, cache: &TextCache, theme: &Theme, scale: f32, (w, h): (f32, f32), f: impl FnOnce(&mut Painter)) -> Result<ID2D1Bitmap1> {
    unsafe {
        let ctx = dev.d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let how = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let size = D2D_SIZE_U { width: (w * scale).ceil().max(1.0) as u32, height: (h * scale).ceil().max(1.0) as u32 };
        let target = ctx.CreateBitmap(size, None, 0, &how)?;
        ctx.SetTarget(&target);
        ctx.BeginDraw();
        place(&ctx, scale, POINT::default());
        ctx.Clear(Some(&D2D1_COLOR_F::default()));
        let brush = ctx.CreateSolidColorBrush(&d2d_color(theme.text), None)?;
        f(&mut Painter { ctx: ctx.clone(), theme, dwrite: &dev.dwrite, cache, brush, shapes: None });
        ctx.EndDraw(None, None)?;
        ctx.SetTarget(None);
        Ok(target)
    }
}

/// A font that came with Windows 11, and whether this PC has it.
struct NewFont {
    name: PCWSTR,
    here: OnceLock<bool>,
}

// SAFETY: the name is a static string.
unsafe impl Sync for NewFont {}

/// Windows 11's own; the others every Windows 10 and 11 has, though one may
/// have been taken off.
static PLAIN_FONT: NewFont = NewFont { name: w!("Segoe UI Variable Text"), here: OnceLock::new() };
static SIGN_FONT: NewFont = NewFont { name: w!("Bahnschrift"), here: OnceLock::new() };
static BOOK_FONT: NewFont = NewFont { name: w!("Georgia"), here: OnceLock::new() };
static TYPED_FONT: NewFont = NewFont { name: w!("Consolas"), here: OnceLock::new() };
static SOFT_FONT: NewFont = NewFont { name: w!("Trebuchet MS"), here: OnceLock::new() };
static PEN_FONT: NewFont = NewFont { name: w!("Candara"), here: OnceLock::new() };

/// A lettering's font, and how large it is set so all look alike in size.
fn font_of(l: Lettering) -> (&'static NewFont, f32) {
    match l {
        Lettering::Plain => (&PLAIN_FONT, 0.97),
        Lettering::Sign => (&SIGN_FONT, 1.0),
        Lettering::Book => (&BOOK_FONT, 0.94),
        Lettering::Typed => (&TYPED_FONT, 0.92),
        Lettering::Soft => (&SOFT_FONT, 0.95),
        Lettering::Pen => (&PEN_FONT, 1.03),
    }
}

static ICON_FONT: NewFont = NewFont { name: w!("Segoe Fluent Icons"), here: OnceLock::new() };

fn has_font(dwrite: &IDWriteFactory, name: PCWSTR) -> bool {
    let (mut all, mut index, mut there) = (None, 0, windows::core::BOOL(0));
    unsafe {
        let asked = dwrite.GetSystemFontCollection(&mut all, false);
        asked.is_ok() && all.is_some_and(|f| f.FindFamilyName(name, &mut index, &mut there).is_ok()) && there.as_bool()
    }
}

/// Windows 10's icon font lacks these two of ours; the rest are the same.
/// Both stand-ins were seen on a real Windows 10 22H2.
fn old_glyph(glyph: char) -> char {
    match glyph {
        // "Blocked", and the shelf's "Move" as "Move to folder".
        '\u{E733}' => '\u{ECE4}',
        '\u{E7C2}' => '\u{E8DE}',
        other => other,
    }
}

/// Even the sharpest theme has no bare corners.
const SHARP_R: f32 = 5.0;
/// A slider given this much height is one of the large ones.
const WIDE_BAR: f32 = 18.0;

/// The brow over something chosen: how thick, and how long (DIP).
pub const BROW_H: f32 = 3.0;

/// Where the brow goes over `r`: along its top, in the middle.
pub fn brow_place(r: RectF) -> RectF {
    let w = (r.w * 0.5).clamp(12.0, 36.0).min(r.w);
    RectF { x: r.x + (r.w - w) / 2.0, y: r.y, w, h: BROW_H }
}

impl Painter<'_> {
    /// Draws `f` as `theme` has it, on the same ground.
    pub fn in_theme(&mut self, theme: &Theme, f: impl FnOnce(&mut Painter)) {
        f(&mut Painter { ctx: self.ctx.clone(), theme, dwrite: self.dwrite, cache: self.cache, brush: self.brush.clone(), shapes: None });
    }

    /// How the theme draws things.
    pub fn look(&self) -> Parts {
        self.theme.look.parts()
    }

    fn letters(&self) -> Family {
        Family::Text(self.look().letters)
    }

    fn family(&self, st: &TextStyle) -> Family {
        if st.serif {
            Family::Slanted
        } else if st.mono {
            Family::Mono
        } else {
            self.letters()
        }
    }

    /// How round a corner asked to be `radius` gets.
    fn corner(&self, r: RectF, radius: f32) -> f32 {
        match self.look().corners {
            Corners::Sharp => radius.min(SHARP_R).min(r.w.min(r.h) / 2.0).max(0.0),
            Corners::Cut => cut(r, radius),
            Corners::Round => radius.min(r.w.min(r.h) / 2.0).max(0.0),
        }
    }

    /// What reads on `c`: dark or white, whichever stands out more.
    pub fn ink_on(&self, c: Rgba) -> Rgba {
        ink_on(c)
    }

    /// From here on, keeps the shapes that are drawn (see `take_shapes`).
    pub fn keep_shapes(&mut self) {
        self.shapes = Some(Vec::new());
    }

    /// The shapes drawn since `keep_shapes`.
    pub fn take_shapes(&mut self) -> Vec<Shape> {
        self.shapes.take().unwrap_or_default()
    }

    /// Says where the light under the pointer goes for something that is not
    /// drawn as a filled shape of its own. Draws nothing.
    pub fn light_as(&mut self, rect: RectF, radius: f32) {
        let radius = self.corner(rect, radius);
        self.note(Shape { rect, radius, meant: true });
    }

    fn note(&mut self, s: Shape) {
        if let Some(list) = &mut self.shapes {
            list.push(s);
        }
    }

    fn set(&self, c: Rgba) {
        unsafe { self.brush.SetColor(&d2d_color(c)) }
    }

    fn has(&self, font: &NewFont) -> bool {
        *font.here.get_or_init(|| has_font(self.dwrite, font.name))
    }

    fn new_icons(&self) -> bool {
        !crate::winver::as_10() && self.has(&ICON_FONT)
    }

    /// `rtl` lays the text out right to left (Hebrew); `align` still means
    /// the same side of `r`, so layouts made for English stay as they are.
    fn format(&self, size: f32, weight: u16, fam: Family, align: Align, single: bool, rtl: bool) -> Option<IDWriteTextFormat> {
        let lang = crate::i18n::current();
        let key = ((size * 10.0) as u32, weight, fam, align, single, lang, rtl);
        if let Some(f) = self.cache.formats.borrow().get(&key) {
            return Some(f.clone());
        }
        let (family, size) = match fam {
            Family::Text(l) => {
                let (font, k) = font_of(l);
                (if self.has(font) { font.name } else { w!("Segoe UI") }, size * k)
            }
            Family::Icon if self.new_icons() => (ICON_FONT.name, size),
            Family::Icon => (w!("Segoe MDL2 Assets"), size),
            Family::Mono => (w!("Consolas"), size),
            Family::Slanted => (w!("Georgia"), size),
        };
        let style = if fam == Family::Slanted { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
        unsafe {
            let f = self
                .dwrite
                .CreateTextFormat(
                    family,
                    None,
                    DWRITE_FONT_WEIGHT(weight as i32),
                    style,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    &HSTRING::from(lang.locale()),
                )
                .ok()?;
            // Leading is the right side when the text runs right to left.
            if rtl {
                let _ = f.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT);
            }
            let _ = f.SetTextAlignment(match (align, rtl) {
                (Align::Left, false) | (Align::Right, true) => DWRITE_TEXT_ALIGNMENT_LEADING,
                (Align::Center, _) => DWRITE_TEXT_ALIGNMENT_CENTER,
                (Align::Right, false) | (Align::Left, true) => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            if single {
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&f) {
                    let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                    let _ = f.SetTrimming(&trim, &sign);
                }
            } else {
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            }
            self.cache.formats.borrow_mut().insert(key, f.clone());
            Some(f)
        }
    }

    pub fn round_rect(&mut self, r: RectF, radius: f32, c: Rgba) {
        let radius = self.corner(r, radius);
        self.note(Shape { rect: r, radius, meant: false });
        self.set(c);
        let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: radius, radiusY: radius };
        unsafe { self.ctx.FillRoundedRectangle(&rr, &self.brush) }
    }

    /// The outline of a rounded rectangle, `width` thick, just inside `r`.
    pub fn round_rect_stroke(&mut self, r: RectF, radius: f32, width: f32, c: Rgba) {
        let radius = self.corner(r, radius);
        self.set(c);
        let half = width / 2.0;
        let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r.inset(half)), radiusX: (radius - half).max(0.0), radiusY: (radius - half).max(0.0) };
        unsafe { self.ctx.DrawRoundedRectangle(&rr, &self.brush, width, None) }
    }

    /// A rounded rectangle lit from above: `c` at `alpha` at the top fading
    /// to clear at the bottom, as light on glass.
    pub fn sheen(&mut self, r: RectF, radius: f32, c: Rgba, alpha: u8) {
        let radius = self.corner(r, radius);
        let Some(brush) = self.gradient(c, alpha, Vector2 { x: r.x, y: r.y }, Vector2 { x: r.x, y: r.y + r.h }) else { return };
        let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: radius, radiusY: radius };
        unsafe { self.ctx.FillRoundedRectangle(&rr, &brush) }
    }

    /// Clips drawing to `r` until `pop_clip`.
    /// Draws `f` moved `by` (DIP) and as solid as `opacity` says, and only
    /// what of it is in `clip`.
    pub fn moved(&mut self, clip: RectF, by: (f32, f32), opacity: f32, f: impl FnOnce(&mut Painter)) {
        let mut was = Matrix3x2::default();
        let (dx, dy) = by;
        unsafe {
            self.ctx.GetTransform(&mut was);
            let layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: d2d_rect(clip),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_ALIASED,
                maskTransform: Matrix3x2 { m11: 1.0, m22: 1.0, ..Default::default() },
                opacity: opacity.clamp(0.0, 1.0),
                ..Default::default()
            };
            self.ctx.PushLayer(&layer, None);
            self.ctx.SetTransform(&Matrix3x2 { m31: was.m31 + dx * was.m11, m32: was.m32 + dy * was.m22, ..was });
        }
        f(self);
        unsafe {
            self.ctx.SetTransform(&was);
            self.ctx.PopLayer();
        }
    }

    /// Draws `f` `k` times as large, its own (0, 0) at `at`.
    pub fn scaled(&mut self, at: (f32, f32), k: f32, f: impl FnOnce(&mut Painter)) {
        let mut was = Matrix3x2::default();
        unsafe {
            self.ctx.GetTransform(&mut was);
            self.ctx.SetTransform(&Matrix3x2 { m11: was.m11 * k, m22: was.m22 * k, m31: was.m31 + at.0 * was.m11, m32: was.m32 + at.1 * was.m22, ..was });
        }
        f(self);
        unsafe { self.ctx.SetTransform(&was) }
    }

    pub fn push_clip(&mut self, r: RectF) {
        unsafe { self.ctx.PushAxisAlignedClip(&d2d_rect(r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) }
    }

    pub fn pop_clip(&mut self) {
        unsafe { self.ctx.PopAxisAlignedClip() }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
        self.note(Shape { rect: RectF { x: cx - radius, y: cy - radius, w: 2.0 * radius, h: 2.0 * radius }, radius, meant: false });
        self.set(c);
        let e = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: radius, radiusY: radius };
        unsafe { self.ctx.FillEllipse(&e, &self.brush) }
    }

    pub fn text(&mut self, s: &str, r: RectF, st: &TextStyle) {
        let fam = self.family(st);
        self.draw_string(s, r, st.size, st.weight, fam, st.align, st.ellipsis, st.color);
    }

    /// The width `s` takes in style `st` (DIPs), on one line.
    pub fn text_width(&self, s: &str, st: &TextStyle) -> f32 {
        if s.is_empty() {
            return 0.0;
        }
        let fam = self.family(st);
        let Some(f) = self.format(st.size, st.weight, fam, Align::Left, true, false) else { return 0.0 };
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, &f, f32::MAX, st.size * 2.0) else { return 0.0 };
            let mut m = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
            match layout.GetMetrics(&mut m) {
                Ok(()) => m.widthIncludingTrailingWhitespace,
                Err(_) => 0.0,
            }
        }
    }

    /// Text of several lines, `w` wide, from the top down.
    pub fn lines(&self, s: &str, w: f32, st: &TextStyle) -> Option<IDWriteTextLayout> {
        let f = self.format(st.size, st.weight, self.letters(), Align::Left, false, right_to_left(s))?;
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&wide, &f, w, 0.0).ok()?;
            layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR).ok()?;
            Some(layout)
        }
    }

    pub fn lines_height(&self, lines: &IDWriteTextLayout) -> f32 {
        let mut m = windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS::default();
        unsafe { lines.GetMetrics(&mut m) }.map_or(0.0, |()| m.height)
    }

    pub fn draw_lines(&mut self, lines: &IDWriteTextLayout, x: f32, y: f32, c: Rgba) {
        self.set(c);
        unsafe { self.ctx.DrawTextLayout(Vector2 { x, y }, lines, &self.brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) }
    }

    /// A Segoe Fluent Icons glyph centred in `r`.
    pub fn icon(&mut self, glyph: char, r: RectF, size: f32, c: Rgba) {
        let mut buf = [0u8; 4];
        let glyph = if self.new_icons() { glyph } else { old_glyph(glyph) };
        self.draw_string(glyph.encode_utf8(&mut buf), r, size, 400, Family::Icon, Align::Center, true, c);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_string(&mut self, s: &str, r: RectF, size: f32, weight: u16, fam: Family, align: Align, single: bool, c: Rgba) {
        let rtl = matches!(fam, Family::Text(_)) && right_to_left(s);
        let Some(f) = self.format(size, weight, fam, align, single, rtl) else { return };
        self.set(c);
        let wide = HSTRING::from(s);
        unsafe {
            self.ctx.DrawText(&wide, &f, &d2d_rect(r), &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Draws an icon bitmap at its own pixel size, centred in `r` and on
    /// whole device pixels, so its pixels land 1:1 (fetch it at the size
    /// it will show; see `icons::native_icon_px`).
    pub fn crisp_image(&mut self, bmp: &ID2D1Bitmap1, r: RectF) {
        unsafe {
            let mut t = Matrix3x2::default();
            self.ctx.GetTransform(&mut t);
            let px = bmp.GetPixelSize();
            let r = r.centred_pixels(px.width, px.height, t.m11);
            let _ = self.ctx.DrawBitmap(bmp, Some(&d2d_rect(r)), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
        }
    }

    /// Draws a bitmap scaled to exactly `r`.
    pub fn scaled_image(&mut self, bmp: &ID2D1Bitmap1, r: RectF) {
        unsafe {
            let _ = self.ctx.DrawBitmap(bmp, Some(&d2d_rect(r)), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
        }
    }

    /// Draws a bitmap scaled to fill `r`, with rounded corners.
    pub fn image(&mut self, bmp: &ID2D1Bitmap1, r: RectF, radius: f32) {
        let radius = self.corner(r, radius);
        unsafe {
            let size = bmp.GetSize();
            if size.width <= 0.0 || size.height <= 0.0 {
                return;
            }
            let Ok(brush) = self.ctx.CreateBitmapBrush(bmp, None, None) else { return };
            // Cover: scale evenly to fill `r`, centred, cropping the overflow.
            let s = (r.w / size.width).max(r.h / size.height);
            let (dx, dy) = ((r.w - size.width * s) / 2.0, (r.h - size.height * s) / 2.0);
            brush.SetTransform(&(Matrix3x2 { m11: s, m12: 0.0, m21: 0.0, m22: s, m31: r.x + dx, m32: r.y + dy }));
            let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: radius, radiusY: radius };
            self.ctx.FillRoundedRectangle(&rr, &brush);
        }
    }

    /// A path through `pts`: filled and closed, or stroked open with round
    /// caps and joins.
    fn geometry(&self, pts: &[Vector2], fill: bool) -> Option<ID2D1PathGeometry> {
        if pts.len() < 2 {
            return None;
        }
        unsafe {
            let geo = self.ctx.GetFactory().ok()?.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            let begin = if fill { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW };
            sink.BeginFigure(pts[0], begin);
            sink.AddLines(&pts[1..]);
            sink.EndFigure(if fill { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close().ok()?;
            Some(geo)
        }
    }

    fn path(&mut self, pts: &[Vector2], fill: bool, width: f32, c: Rgba) {
        let Some(geo) = self.geometry(pts, fill) else { return };
        self.set(c);
        unsafe {
            let Ok(factory) = self.ctx.GetFactory() else { return };
            if fill {
                self.ctx.FillGeometry(&geo, &self.brush, None);
                return;
            }
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                ..Default::default()
            };
            let style = factory.CreateStrokeStyle(&props, None).ok();
            self.ctx.DrawGeometry(&geo, &self.brush, width, style.as_ref());
        }
    }

    pub fn fill_polygon(&mut self, pts: &[Vector2], c: Rgba) {
        self.path(pts, true, 0.0, c);
    }

    /// A round-capped line (or polyline).
    pub fn stroke(&mut self, pts: &[Vector2], width: f32, c: Rgba) {
        self.path(pts, false, width, c);
    }

    /// A smooth area chart of values in 0..=1, oldest first. The newest value
    /// sits at the right edge; `capacity` readings span the full width, so a
    /// short history fills only the right-hand part.
    pub fn area_chart(&mut self, values: &[f32], capacity: usize, r: RectF, c: Rgba) {
        const PER_SEG: usize = 4;
        if values.len() < 2 || capacity < 2 {
            return;
        }
        let curve = crate::ui::curves::smooth(values, PER_SEG);
        let step = r.w / ((capacity - 1) * PER_SEG) as f32;
        let right = r.x + r.w;
        let last = curve.len() - 1;
        let pts: Vec<Vector2> = curve
            .iter()
            .enumerate()
            .map(|(i, v)| Vector2 { x: right - (last - i) as f32 * step, y: r.y + r.h - v * r.h })
            .collect();
        let bottom = r.y + r.h;
        let mut area = pts.clone();
        area.push(Vector2 { x: right, y: bottom });
        area.push(Vector2 { x: pts[0].x, y: bottom });
        if let Some(fill) = self.fade_brush(r, c) {
            if let Some(geo) = self.geometry(&area, true) {
                unsafe { self.ctx.FillGeometry(&geo, &fill, None) }
            }
        }
        self.stroke(&pts, 1.6, c);
        let end = pts[last];
        self.circle(end.x, end.y, 2.4, c);
    }

    /// How much of something there is, as a ring in `r` from the top.
    pub fn ring(&mut self, r: RectF, value: f32, width: f32, c: Rgba) {
        let (cx, cy, radius) = (r.x + r.w / 2.0, r.y + r.h / 2.0, (r.w.min(r.h) - width) / 2.0);
        let arc = |to: f32| {
            let n = (64.0 * to).ceil().max(1.0) as usize;
            (0..=n)
                .map(|i| {
                    let a = (i as f32 / n as f32 * to - 0.25) * std::f32::consts::TAU;
                    Vector2 { x: cx + radius * a.cos(), y: cy + radius * a.sin() }
                })
                .collect::<Vec<_>>()
        };
        let Rgba(tr, tg, tb, _) = self.theme.text;
        self.stroke(&arc(1.0), width, Rgba(tr, tg, tb, 0x2A));
        if value > 0.004 {
            self.stroke(&arc(value.min(1.0)), width, c);
        }
    }

    /// A line whose colour fades from `c` at `from` to clear at `to`.
    pub fn fading_stroke(&mut self, pts: &[Vector2], width: f32, c: Rgba, from: Vector2, to: Vector2) {
        if let (Some(geo), Some(brush)) = (self.geometry(pts, false), self.gradient(c, c.3, from, to)) {
            unsafe { self.ctx.DrawGeometry(&geo, &brush, width, None) }
        }
    }

    /// A vertical gradient from `c` (faint) at the top of `r` to clear.
    fn fade_brush(&self, r: RectF, c: Rgba) -> Option<ID2D1LinearGradientBrush> {
        self.gradient(c, 0x55, Vector2 { x: r.x, y: r.y }, Vector2 { x: r.x, y: r.y + r.h })
    }

    /// `c` at `alpha` by `from`, clear by `to`.
    fn gradient(&self, c: Rgba, alpha: u8, from: Vector2, to: Vector2) -> Option<ID2D1LinearGradientBrush> {
        self.stops(c, &[(0.0, alpha), (1.0, 0x00)], from, to)
    }

    /// `c` in as many strengths, each at its part of the way.
    fn stops(&self, c: Rgba, strengths: &[(f32, u8)], from: Vector2, to: Vector2) -> Option<ID2D1LinearGradientBrush> {
        let list: Vec<_> = strengths.iter().map(|&(position, a)| D2D1_GRADIENT_STOP { position, color: d2d_color(Rgba(c.0, c.1, c.2, a)) }).collect();
        // The render-target overload (the device context's has more knobs).
        let rt: &ID2D1RenderTarget = &self.ctx;
        unsafe {
            let stops = rt
                .CreateGradientStopCollection(&list, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
                .ok()?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: from, endPoint: to };
            self.ctx.CreateLinearGradientBrush(&props, None, &stops).ok()
        }
    }

    /// A soft round glow: `c` at the centre fading to clear at `radius`.
    pub fn glow(&mut self, cx: f32, cy: f32, radius: f32, c: Rgba) {
        let stop = |position: f32, a: u8| D2D1_GRADIENT_STOP { position, color: d2d_color(Rgba(c.0, c.1, c.2, a)) };
        let rt: &ID2D1RenderTarget = &self.ctx;
        unsafe {
            let Ok(stops) = rt.CreateGradientStopCollection(
                &[stop(0.0, c.3), stop(0.55, c.3 / 3), stop(1.0, 0)],
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: Vector2 { x: cx, y: cy },
                gradientOriginOffset: Vector2 { x: 0.0, y: 0.0 },
                radiusX: radius,
                radiusY: radius,
            };
            if let Ok(b) = self.ctx.CreateRadialGradientBrush(&props, None, &stops) {
                let e = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: radius, radiusY: radius };
                self.ctx.FillEllipse(&e, &b);
            }
        }
    }

    /// A drawing in SVG, 24 by 24 as icons are.
    pub fn load_svg(&self, xml: &str) -> Result<ID2D1SvgDocument> {
        unsafe {
            let data = SHCreateMemStream(Some(xml.as_bytes())).ok_or(windows::Win32::Foundation::E_OUTOFMEMORY)?;
            self.ctx.cast::<ID2D1DeviceContext5>()?.CreateSvgDocument(&data, D2D_SIZE_F { width: SVG_SIDE, height: SVG_SIDE })
        }
    }

    pub fn svg(&mut self, doc: &ID2D1SvgDocument, r: RectF) {
        let Ok(ctx) = self.ctx.cast::<ID2D1DeviceContext5>() else { return };
        unsafe {
            let mut was = Matrix3x2::default();
            ctx.GetTransform(&mut was);
            let k = r.w.min(r.h) / SVG_SIDE;
            ctx.SetTransform(&(Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: r.x, m32: r.y } * was));
            ctx.DrawSvgDocument(doc);
            ctx.SetTransform(&was);
        }
    }

    /// A horizontal bar filled to `value` (0..=1).
    pub fn progress(&mut self, r: RectF, value: f32, c: Rgba) {
        let track = Rgba(c.0, c.1, c.2, c.3 / 4);
        self.round_rect(r, r.h / 2.0, track);
        let w = (r.w * value.clamp(0.0, 1.0)).max(r.h.min(r.w));
        if value > 0.0 {
            self.round_rect(RectF { w, ..r }, r.h / 2.0, c);
        }
    }

    /// A slider as the theme has it, in the accent (`c`) up to the value.
    pub fn slider(&mut self, r: RectF, value: f32, c: Rgba) {
        let value = value.clamp(0.0, 1.0);
        let mid = r.y + r.h / 2.0;
        let off = Rgba(self.theme.text.0, self.theme.text.1, self.theme.text.2, 0x30);
        match self.look().slide {
            Slide::Ruler => self.ruler(r, value, c),
            Slide::Bar => {
                let h = if r.h >= WIDE_BAR { 14.0 } else { r.h.clamp(6.0, 10.0) };
                let t = RectF { y: mid - h / 2.0, h, ..r };
                self.round_rect(t, h / 2.0, off);
                self.round_rect(RectF { w: (r.w * value).max(h), ..t }, h / 2.0, c);
            }
            Slide::Knob => {
                let x = r.x + KNOB + (r.w - 2.0 * KNOB) * value;
                self.round_rect(RectF { y: mid - 1.5, h: 3.0, ..r }, 1.5, off);
                self.round_rect(RectF { y: mid - 1.5, h: 3.0, w: x - r.x, ..r }, 1.5, c);
                self.circle(x, mid, KNOB, c);
                let hole = self.ink_on(c);
                self.circle(x, mid, 2.0, hole);
            }
            Slide::Dots => {
                let n = (r.w / 8.0).floor().max(2.0) as usize;
                let step = (r.w - 5.0) / (n - 1) as f32;
                let at = (value * (n - 1) as f32).round() as usize;
                for i in 0..n {
                    let (radius, colour) = if i == at { (5.0, c) } else if i < at { (2.4, c) } else { (1.6, off) };
                    self.circle(r.x + 2.5 + i as f32 * step, mid, radius, colour);
                }
            }
            Slide::Blocks => {
                let n = (r.w / 9.0).floor().max(1.0) as usize;
                let (step, h) = (r.w / n as f32, if r.h >= WIDE_BAR { 16.0 } else { r.h.clamp(6.0, 12.0) });
                for i in 0..n {
                    let lit = (i as f32 + 0.5) / n as f32 <= value;
                    self.block(RectF { x: r.x + i as f32 * step, y: mid - h / 2.0, w: step - 2.0, h }, if lit { c } else { off });
                }
            }
        }
    }

    /// An optician's ruler: its ticks are lit up to the value, where a taller
    /// one stands.
    fn ruler(&mut self, r: RectF, value: f32, c: Rgba) {
        let mid = r.y + r.h / 2.0;
        let tall = if r.h >= WIDE_BAR { 16.0 } else { r.h.clamp(6.0, 12.0) };
        let n = (r.w / TICK).floor().max(1.0) as usize;
        let step = (r.w - TICK_W) / n as f32;
        let x = r.x + (r.w - TICK_W) * value.clamp(0.0, 1.0);
        let off = Rgba(self.theme.text.0, self.theme.text.1, self.theme.text.2, 0x38);
        for i in 0..=n {
            let at = r.x + i as f32 * step;
            // Room around the mark, so it stands alone.
            if (at - x).abs() < step * 0.75 {
                continue;
            }
            let h = if i % 5 == 0 { tall } else { tall * 0.6 };
            self.block(RectF { x: at, y: mid - h / 2.0, w: TICK_W, h }, if at < x { c } else { off });
        }
        self.block(RectF { x: x - 0.5, y: mid - tall / 2.0 - 2.0, w: TICK_W + 1.0, h: tall + 4.0 }, self.theme.text);
    }

    /// A plain rectangle, which takes no light under the pointer.
    pub fn block(&mut self, r: RectF, c: Rgba) {
        self.set(c);
        unsafe { self.ctx.FillRectangle(&d2d_rect(r), &self.brush) }
    }

    /// A surface: a lens, its upper corners `top` round and the lower ones
    /// more (see `ui::lens`). Themes with other corners keep theirs.
    pub fn lens(&mut self, r: RectF, top: f32, c: Rgba) {
        if self.look().corners != Corners::Round {
            return self.round_rect(r, top, c);
        }
        self.note(Shape { rect: r, radius: super::lens::fit(r, top).0, meant: false });
        let Some(geo) = self.geometry(&super::lens::outline(r, top), true) else { return };
        self.set(c);
        unsafe { self.ctx.FillGeometry(&geo, &self.brush, None) }
    }

    /// The fine edge of one, just inside `r`.
    pub fn lens_edge(&mut self, r: RectF, top: f32, width: f32, c: Rgba) {
        if self.look().corners != Corners::Round {
            return self.round_rect_stroke(r, top, width, c);
        }
        let Some(geo) = self.geometry(&super::lens::outline(r.inset(width / 2.0), top - width / 2.0), true) else { return };
        self.set(c);
        unsafe { self.ctx.DrawGeometry(&geo, &self.brush, width, None) }
    }

    /// Any closed shape, filled or as a line `width` wide.
    pub fn shape(&mut self, pts: &[Vector2], width: Option<f32>, c: Rgba) {
        let Some(geo) = self.geometry(pts, true) else { return };
        self.set(c);
        unsafe {
            match width {
                Some(w) => self.ctx.DrawGeometry(&geo, &self.brush, w, None),
                None => self.ctx.FillGeometry(&geo, &self.brush, None),
            }
        }
    }

    /// The brow over `r`: the one mark for "this one".
    pub fn brow_over(&mut self, r: RectF, c: Rgba) {
        self.fill_round(brow_place(r), BROW_H / 2.0, c);
    }

    /// A line or a bar as thick as `r`, with round ends where the theme's
    /// corners are round.
    pub fn bar(&mut self, r: RectF, c: Rgba) {
        if self.look().corners == Corners::Round { self.fill_round(r, r.w.min(r.h) / 2.0, c) } else { self.block(r, c) }
    }

    /// The ground of things that belong together: filled where corners are
    /// round, a fine line round it elsewhere.
    pub fn card(&mut self, r: RectF) {
        let t = self.theme.text;
        match self.look().corners {
            Corners::Round => self.lens(r, CARD_ROUND, Rgba(t.0, t.1, t.2, 0x14)),
            Corners::Cut => {
                self.round_rect(r, CARD_R, Rgba(t.0, t.1, t.2, 0x0B));
                self.round_rect_stroke(r, CARD_R, 1.0, Rgba(t.0, t.1, t.2, 0x24));
            }
            Corners::Sharp => self.round_rect_stroke(r, SHARP_R, 1.0, Rgba(t.0, t.1, t.2, 0x38)),
        }
    }

    /// For an app without a picture: its first letter on a small tile.
    pub fn app_letter(&mut self, r: RectF, name: &str) {
        let c = self.theme.accent;
        self.round_rect(r, r.w * 0.28, Rgba(c.0, c.1, c.2, 0x38));
        let first: String = name.chars().find(|c| c.is_alphanumeric()).into_iter().flat_map(char::to_uppercase).collect();
        let st = TextStyle { size: (r.h * 0.6).round(), weight: 600, color: c, align: Align::Center, ..TextStyle::default() };
        self.text(&first, RectF { x: r.x - 6.0, w: r.w + 12.0, ..r }, &st);
    }

    /// A small heading at the top left of `r`.
    pub fn heading(&mut self, r: RectF, words: &str) {
        let (text, accent) = (self.theme.text, self.theme.accent);
        let look = self.look();
        let st = TextStyle { size: 11.0, weight: 600, color: text, ..TextStyle::default() };
        let line = RectF { y: r.y + 1.0, h: 18.0, ..r };
        match look.corners {
            Corners::Round => self.text(words, line, &TextStyle { color: self.theme.subtext, ..st }),
            Corners::Sharp => {
                self.block(RectF { x: r.x, y: r.y + 5.0, w: 3.0, h: 10.0 }, accent);
                self.text(words, RectF { x: r.x + 9.0, w: r.w - 9.0, ..line }, &st);
            }
            Corners::Cut => {
                self.block(RectF { x: r.x, y: r.y, w: 16.0, h: 2.0 }, accent);
                self.text(words, RectF { y: r.y + 4.0, h: 16.0, ..r }, &st);
            }
        }
    }

    /// The mark of the chosen one at `r`, under its words; gives back the
    /// colour for those. `line`: where a line goes.
    pub fn mark(&mut self, r: RectF, radius: f32, line: RectF) -> Rgba {
        let t = self.theme;
        let Rgba(red, green, blue, _) = t.accent;
        match self.look().mark {
            Mark::Block => {
                self.lens(r, radius.min(r.h * 0.36), Rgba(t.text.0, t.text.1, t.text.2, 0x20));
                self.brow_over(r, t.accent);
                t.text
            }
            Mark::Tint => {
                self.round_rect(r, radius, Rgba(red, green, blue, 0x30));
                t.accent
            }
            Mark::Line => {
                self.block(line, t.accent);
                t.text
            }
            Mark::Frame => {
                self.round_rect_stroke(r, radius, 1.5, t.accent);
                t.text
            }
        }
    }

    /// One of several to choose from: a word, marked as the theme does.
    pub fn choice(&mut self, r: RectF, word: &str, size: f32, on: bool) {
        let color = if on {
            let line = RectF { x: r.x + 4.0, y: r.y + r.h - 2.0, w: r.w - 8.0, h: 2.0 };
            self.mark(r, r.h / 2.0, line)
        } else {
            self.theme.subtext
        };
        let st = TextStyle { size, weight: if on { 600 } else { 400 }, color, align: Align::Center, ..TextStyle::default() };
        self.text(word, r, &st);
        self.light_as(r, r.h / 2.0);
    }

    /// Marks `r` as the chosen one at its left edge; round things get a round
    /// mark that stands free of their corners.
    pub fn side_mark(&mut self, r: RectF, c: Rgba) {
        if self.look().corners == Corners::Round {
            let h = (r.h * 0.5).max(8.0).min(r.h);
            self.fill_round(RectF { x: r.x + 3.0, y: r.y + (r.h - h) / 2.0, w: 3.0, h }, 1.5, c);
        } else {
            self.block(RectF { w: 3.0, ..r }, c);
        }
    }

    /// Marks `r` as the chosen one along its top, `h` thick; round things get
    /// a frame instead.
    pub fn top_mark(&mut self, r: RectF, radius: f32, h: f32, c: Rgba) {
        if self.look().corners == Corners::Round {
            self.lens_edge(r, radius, 1.5, Rgba(c.0, c.1, c.2, 0x90));
            self.brow_over(RectF { y: r.y - 0.5, ..r }, c);
        } else {
            self.block(RectF { h, ..r }, c);
        }
    }

    /// A round shape in any theme, which takes no light.
    fn fill_round(&mut self, r: RectF, radius: f32, c: Rgba) {
        self.set(c);
        let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: radius, radiusY: radius };
        unsafe { self.ctx.FillRoundedRectangle(&rr, &self.brush) }
    }

    /// Between a field's sides and what is typed in it.
    pub fn field_pad(&self) -> f32 {
        match self.look().corners {
            Corners::Round => 12.0,
            Corners::Sharp => 7.0,
            Corners::Cut => 3.0,
        }
    }

    /// Where something is typed: a field or a line, lit while it has the keys.
    pub fn field_line(&mut self, r: RectF, active: bool) {
        let t = self.theme;
        let c = if active { t.accent } else { Rgba(t.text.0, t.text.1, t.text.2, 0x50) };
        match self.look().corners {
            Corners::Round => {
                self.round_rect(r, r.h / 2.0, Rgba(t.text.0, t.text.1, t.text.2, 0x14));
                if active {
                    self.round_rect_stroke(r, r.h / 2.0, 1.5, t.accent);
                }
                return;
            }
            Corners::Sharp => return self.round_rect_stroke(r, 0.0, 1.0, c),
            Corners::Cut => {}
        }
        self.block(RectF { y: r.y + r.h - 2.0, h: 2.0, ..r }, c);
        self.light_as(RectF { h: r.h - 2.0, ..r }, 8.0);
    }

    /// Nothing here yet: a small pair of glasses, and beside them what to say
    /// about it. Gives back where something may follow under the words.
    pub fn empty(&mut self, r: RectF, title: &str, about: &str) -> (f32, f32) {
        const W: f32 = 84.0;
        const SPACE: f32 = 22.0;
        let t = self.theme;
        let big = TextStyle { size: 15.0, weight: 600, color: t.text, ..TextStyle::default() };
        let small = TextStyle { size: 12.5, color: t.subtext, ..TextStyle::default() };
        let words = self.text_width(title, &big).max(self.text_width(about, &small)).ceil() + 2.0;
        let x = r.x + ((r.w - W - SPACE - words) / 2.0).max(0.0);
        let y = (r.y + r.h / 2.0 - 22.0).round();
        self.glasses(x, y + 3.0, W, t.accent, Rgba(t.text.0, t.text.1, t.text.2, 0x80));
        let x = x + W + SPACE;
        let w = (r.x + r.w - x).max(0.0);
        self.text(title, RectF { x, y, w, h: 24.0 }, &big);
        self.text(about, RectF { x, y: y + 24.0, w, h: 18.0 }, &small);
        (x, y + 52.0)
    }

    /// Readings from 0 to 1, oldest first, ending at the right edge.
    pub fn bars(&mut self, values: &[f32], capacity: usize, r: RectF, c: Rgba) {
        let part = match self.look().graph {
            Graph::Area => return self.area_chart(values, capacity, r, c),
            Graph::Bars => 0.6,
            Graph::Steps => 1.0,
        };
        let step = r.w / capacity.max(1) as f32;
        let first = r.x + r.w - values.len() as f32 * step;
        for (i, v) in values.iter().enumerate() {
            let h = (r.h * v.clamp(0.0, 1.0)).max(1.0);
            self.block(RectF { x: first + i as f32 * step, y: r.y + r.h - h, w: step * part, h }, c);
        }
    }

    /// The heavy bar along the top of `r`.
    pub fn brow(&mut self, r: RectF, h: f32, c: Rgba) {
        self.block(RectF { h, ..r }, c);
    }

    /// Browline glasses, `w` wide: heavy brows over fine rims. 
    pub fn glasses(&mut self, x: f32, y: f32, w: f32, brow: Rgba, rim: Rgba) {
        self.glasses_filled(RectF { x, y, w, h: w * 0.4 }, brow, rim, [(0.0, rim); 2]);
    }

    /// Light on its way across the glasses at `at`, `t` (0 to 1) of the way:
    /// a slanted band, on the glass and a little on the brows.
    pub fn glasses_glint(&mut self, at: RectF, t: f32) {
        const SLANT: f32 = 0.5;
        let u = at.w / 40.0;
        // White on dark glass; on light glass that would not be seen.
        let light = if crate::config::accent::luminance(self.theme.text) > 0.4 { Rgba(0xFF, 0xFF, 0xFF, 0xFF) } else { self.theme.accent };
        let half = 5.5 * u;
        let mid = Vector2 { x: at.x - half * 1.5 + (at.w + half * 3.0) * t, y: at.y + 8.0 * u };
        let side = |d: f32| Vector2 { x: mid.x + d, y: mid.y + d * SLANT };
        let Some(band) = self.stops(light, &[(0.0, 0x00), (0.5, 0xC0), (1.0, 0x00)], side(-half), side(half)) else { return };
        for lens in [at.x, at.x + 22.0 * u] {
            let r = RectF { x: lens + 1.0 * u, y: at.y + 2.0 * u, w: 16.0 * u, h: 14.0 * u };
            let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: 6.0 * u, radiusY: 6.0 * u };
            let brow = [(0.0, 0.0), (18.0, 0.0), (18.0, 4.0), (15.0, 5.6), (3.0, 5.6), (0.0, 4.0)].map(|(dx, dy)| Vector2 { x: lens + dx * u, y: at.y + dy * u });
            self.push_clip(RectF { y: at.y + 5.6 * u, h: 12.0 * u, ..r });
            unsafe { self.ctx.FillRoundedRectangle(&rr, &band) }
            self.pop_clip();
            if let Some(geo) = self.geometry(&brow, true) {
                unsafe { self.ctx.FillGeometry(&geo, &band, None) }
            }
        }
    }

    /// The same with each lens filled from its bottom up, so far (0 to 1) and
    /// in that colour.
    pub fn glasses_filled(&mut self, at: RectF, brow: Rgba, rim: Rgba, lenses: [(f32, Rgba); 2]) {
        let (x, y) = (at.x, at.y);
        let u = at.w / 40.0;
        for (lens, (full, colour)) in [x, x + 22.0 * u].into_iter().zip(lenses) {
            let r = RectF { x: lens + 1.0 * u, y: y + 2.0 * u, w: 16.0 * u, h: 14.0 * u };
            let rr = D2D1_ROUNDED_RECT { rect: d2d_rect(r), radiusX: 6.0 * u, radiusY: 6.0 * u };
            // What can be seen of a lens is what is under the brow.
            let (top, bottom) = (y + 5.6 * u, r.y + r.h);
            let h = (bottom - top) * full.clamp(0.0, 1.0);
            if h > 0.0 {
                self.push_clip(RectF { y: bottom - h, h, ..r });
                self.set(colour);
                unsafe { self.ctx.FillRoundedRectangle(&rr, &self.brush) }
                self.pop_clip();
            }
            self.set(rim);
            unsafe { self.ctx.DrawRoundedRectangle(&rr, &self.brush, (1.3 * u).max(1.0), None) }
            self.fill_polygon(
                &[(0.0, 0.0), (18.0, 0.0), (18.0, 4.0), (15.0, 5.6), (3.0, 5.6), (0.0, 4.0)].map(|(dx, dy)| Vector2 { x: lens + dx * u, y: y + dy * u }),
                brow,
            );
        }
        self.block(RectF { x: x + 18.0 * u, y: y + 2.2 * u, w: 4.0 * u, h: (1.6 * u).max(1.0) }, brow);
    }
}

/// From one tick of a slider to the next, and how wide one is.
const TICK: f32 = 5.0;
const TICK_W: f32 = 1.5;
/// Half a slider's round handle.
const KNOB: f32 = 6.0;
/// A card's corners, cut and round.
const CARD_ROUND: f32 = 12.0;
const CARD_R: f32 = 6.0;
/// The roundest a corner gets.
const CORNER_MAX: f32 = 5.0;

fn ink_on(c: Rgba) -> Rgba {
    let l = crate::config::accent::luminance(c);
    // Against near-black and against white: which contrast is larger.
    if (l + 0.05) / 0.058 >= 1.05 / (l + 0.05) { Rgba(0x12, 0x12, 0x14, 0xFF) } else { Rgba(0xFF, 0xFF, 0xFF, 0xFF) }
}

/// Corners cut close, however round something is asked to be:
/// a pill becomes a tag. Tiny things lose theirs.
fn cut(r: RectF, radius: f32) -> f32 {
    (radius * 0.5).min(CORNER_MAX).min(r.w.min(r.h) * 0.22).max(0.0)
}

/// Whether `s` reads right to left: its first letter is Hebrew or Arabic, as
/// HTML's `dir="auto"` decides, so a song title in English stays left to
/// right. In Hebrew any Hebrew word does it, as in "182 GB פנויים".
fn right_to_left(s: &str) -> bool {
    reads_rtl(s, crate::i18n::current() == Lang::He)
}

fn reads_rtl(s: &str, hebrew: bool) -> bool {
    let rtl = |c: &char| matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}');
    s.chars().find(|c| c.is_alphabetic()).is_some_and(|c| rtl(&c)) || (hebrew && s.chars().any(|c| rtl(&c)))
}

/// Draws without a window, for tests; a picture of it is kept in the folder
/// NP_SHOTS names (as BGRA, "name-WxH.raw").
#[cfg(test)]
pub mod shot {
    use super::*;
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_SIZE_U};
    use windows::Win32::Graphics::Direct2D::{
        D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
        D2D1_MAP_OPTIONS_READ, D2D1CreateFactory, ID2D1Device, ID2D1Factory1,
    };
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
    use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice};
    use windows::Win32::Graphics::DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::core::Interface;
    use crate::panels::PanelId;
    use crate::ui::hit::HitRegion;

    /// The theme pictures are drawn in (NP_THEME: another than usual).
    pub fn config() -> crate::config::Config {
        let name = std::env::var("NP_THEME").unwrap_or("browline".into());
        crate::config::parse(&format!("theme = \"{name}\"")).unwrap()
    }

    pub fn theme() -> Theme {
        config().active_theme().clone()
    }

    pub fn device() -> ID2D1Device {
        unsafe {
            let mut d3d = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, Default::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d3d), None, None).unwrap();
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
            factory.CreateDevice(&d3d.unwrap().cast::<IDXGIDevice>().unwrap()).unwrap()
        }
    }

    /// The `w` by `h` pixels `f` draws, when Windows puts the surface at `offset`.
    pub fn drawn(dev: &ID2D1Device, (w, h): (u32, u32), scale: f32, offset: (i32, i32), back: Rgba, f: impl FnOnce(&mut Painter)) -> Vec<u8> {
        unsafe {
            let ctx = dev.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE).unwrap();
            let size = D2D_SIZE_U { width: w + 64, height: h + 64 };
            let mut how = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let target = ctx.CreateBitmap(size, None, 0, &how).unwrap();
            how.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let read = ctx.CreateBitmap(size, None, 0, &how).unwrap();
            ctx.SetTarget(&target);
            ctx.BeginDraw();
            place(&ctx, scale, POINT { x: offset.0, y: offset.1 });
            ctx.Clear(Some(&d2d_color(back)));
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let (theme, cache) = (theme(), TextCache::default());
            let brush = ctx.CreateSolidColorBrush(&d2d_color(theme.text), None).unwrap();
            f(&mut Painter { ctx: ctx.clone(), theme: &theme, dwrite: &dwrite, cache: &cache, brush, shapes: None });
            ctx.EndDraw(None, None).unwrap();
            read.CopyFromBitmap(None, &target, None).unwrap();
            let map = read.Map(D2D1_MAP_OPTIONS_READ).unwrap();
            let row = |y: u32| std::slice::from_raw_parts(map.bits.add(((y as i32 + offset.1) as u32 * map.pitch) as usize + offset.0 as usize * 4), w as usize * 4);
            let out = (0..h).flat_map(|y| row(y).iter().copied()).collect();
            read.Unmap().unwrap();
            out
        }
    }

    /// 2, or what NP_SCALE says (1, 1.5: smaller display scales).
    fn scale() -> f32 {
        std::env::var("NP_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(2.0)
    }

    /// Draws `w` by `h` DIP.
    pub fn take(name: &str, w: u32, h: u32, f: impl FnOnce(&mut Painter)) {
        keep(name, w, h, Rgba(0x26, 0x2A, 0x2E, 0xFF), f);
    }

    /// The same without a background: for the README's pictures, which
    /// scripts\\pictures.py puts on glass.
    pub fn clear(name: &str, w: u32, h: u32, f: impl FnOnce(&mut Painter)) {
        keep(name, w, h, Rgba(0, 0, 0, 0), f);
    }

    /// A tab as it is in the open island (NP_WIDTH: another width than usual).
    pub fn tab(id: PanelId, f: impl FnOnce(&mut Painter, RectF, &mut Vec<HitRegion>)) {
        tab_as(&format!("tab-{}", id.config_name()), id, f);
    }

    /// One of several of the same tab, for scripts/film.py.
    pub fn tab_as(name: &str, id: PanelId, f: impl FnOnce(&mut Painter, RectF, &mut Vec<HitRegion>)) {
        let cfg = config();
        let order = crate::panels::panel_order(&cfg.panels);
        let (w, h) = crate::layout::island_size_dip(&cfg.island, crate::layout::SizeClass::Expanded);
        // What is drawn goes between the shoulders.
        let w = w - 2.0 * crate::layout::shoulder_dip(&cfg.island, crate::layout::SizeClass::Expanded);
        let w = std::env::var("NP_WIDTH").ok().and_then(|w| w.parse().ok()).unwrap_or(w);
        clear(name, w as u32, h as u32, |p| {
            let mut hits = Vec::new();
            let full = RectF { x: 0.0, y: 0.0, w, h };
            let area = crate::ui::tabs::draw_tabs(p, full, &order, id, &mut Default::default(), false, &mut hits);
            f(p, area, &mut hits);
        });
    }

    /// A made-up app's icon, `px` large at the usual scale: `glyph` on a colour.
    pub fn app_icon(p: &mut Painter, px: u32, glyph: char, c: Rgba) -> ID2D1Bitmap1 {
        let px = (px as f32 * scale() / 2.0).round() as u32;
        unsafe {
            let how = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let icon = p.ctx.CreateBitmap(D2D_SIZE_U { width: px, height: px }, None, 0, &how).unwrap();
            let (before, mut at) = (p.ctx.GetTarget().unwrap(), Matrix3x2::default());
            p.ctx.GetTransform(&mut at);
            p.ctx.SetTarget(&icon);
            p.ctx.SetTransform(&Matrix3x2 { m11: 1.0, m22: 1.0, ..Default::default() });
            p.ctx.Clear(None);
            let all = RectF { x: 0.0, y: 0.0, w: px as f32, h: px as f32 };
            p.round_rect(all, all.w * 0.24, c);
            p.icon(glyph, all, all.w * 0.56, Rgba(0xFF, 0xFF, 0xFF, 0xFF));
            p.ctx.SetTarget(&before);
            p.ctx.SetTransform(&at);
            icon
        }
    }

    /// A made-up landscape in the evening; every `kind` looks different.
    pub fn landscape(p: &mut Painter, w: u32, h: u32, kind: usize) -> ID2D1Bitmap1 {
        // Sky above, sky below, sun, hills.
        const LOOKS: [[[f32; 3]; 4]; 6] = [
            [[38.0, 30.0, 92.0], [250.0, 140.0, 120.0], [255.0, 226.0, 170.0], [30.0, 22.0, 60.0]],
            [[20.0, 70.0, 120.0], [160.0, 220.0, 220.0], [255.0, 255.0, 235.0], [16.0, 60.0, 70.0]],
            [[10.0, 12.0, 40.0], [70.0, 50.0, 130.0], [230.0, 230.0, 255.0], [8.0, 8.0, 26.0]],
            [[230.0, 120.0, 90.0], [255.0, 214.0, 150.0], [255.0, 250.0, 220.0], [110.0, 40.0, 50.0]],
            [[90.0, 160.0, 150.0], [226.0, 240.0, 210.0], [255.0, 255.0, 255.0], [30.0, 80.0, 60.0]],
            [[150.0, 90.0, 160.0], [250.0, 190.0, 210.0], [255.0, 240.0, 240.0], [60.0, 30.0, 80.0]],
        ];
        let [top, low, sun, hill] = LOOKS[kind % LOOKS.len()];
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0));
        let turn = kind as f32 * 1.7;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 / h as f32, y as f32 / h as f32);
                let mut c = mix(top, low, v * 1.4);
                let d = ((u - 0.35 - 0.12 * turn.sin().abs()).powi(2) + (v - 0.42).powi(2)).sqrt();
                c = mix(c, sun, (0.13 - d) * h as f32 * 0.7);
                c = mix(c, sun, (0.5 - d).max(0.0) * 0.5);
                for row in 0..3 {
                    let r = row as f32;
                    let edge = 0.58 + 0.13 * r + 0.07 * (u * (3.0 + 1.3 * r) + turn + r * 2.0).sin() + 0.02 * (u * 11.0 + r).sin();
                    let tone = mix(low, hill, 0.45 + 0.27 * r);
                    c = mix(c, tone, (v - edge) * h as f32);
                }
                px.extend([c[2] as u8, c[1] as u8, c[0] as u8, 0xFF]);
            }
        }
        let how = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, ..Default::default() };
        unsafe { p.ctx.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4, &how).unwrap() }
    }

    fn keep(name: &str, w: u32, h: u32, back: Rgba, f: impl FnOnce(&mut Painter)) {
        let s = scale();
        let (pw, ph) = ((w as f32 * s).ceil() as u32, (h as f32 * s).ceil() as u32);
        let px = drawn(&device(), (pw, ph), s, (0, 0), back, f);
        if let Some(dir) = std::env::var_os("NP_SHOTS") {
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}-{pw}x{ph}.raw")), px).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct2D::ID2D1Device;

    const W: u32 = 700;
    const H: u32 = 40;

    fn drawn(dev: &ID2D1Device, scale: f32, offset: (i32, i32), f: &dyn Fn(&mut Painter)) -> Vec<u8> {
        shot::drawn(dev, (W, H), scale, offset, Rgba(0, 0, 0, 0), f)
    }

    #[test]
    fn text_looks_the_same_wherever_windows_puts_the_surface() {
        let dev = shot::device();
        let mut moved = Vec::new();
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for tenth in 0..10 {
                let line = RectF { x: 16.0, y: 4.0 + tenth as f32 / 10.0, w: 300.0, h: 18.0 };
                let f = |p: &mut Painter| {
                    let st = TextStyle { size: 12.5, weight: 600, mono: true, ..TextStyle::default() };
                    p.text("0:13", line, &st);
                    p.text("-1:15:48", line, &TextStyle { align: Align::Right, ..st });
                };
                let first = drawn(&dev, scale, (0, 0), &f);
                assert!(first.iter().any(|b| *b != 0));
                for o in [(1, 1), (2, 3), (3, 2), (7, 5), (13, 11), (31, 29), (58, 61)] {
                    if drawn(&dev, scale, o, &f) != first {
                        moved.push((scale, tenth, o));
                    }
                }
            }
        }
        for scale in [1.0, 1.25, 1.5] {
            let at = |tenth: i32| drawn(&dev, scale, (0, 0), &|p: &mut Painter| p.text("0:13", RectF { x: 16.0, y: 4.0 + tenth as f32 / 10.0, w: 300.0, h: 18.0 }, &TextStyle { size: 12.5, ..TextStyle::default() }));
            let mut all: Vec<Vec<u8>> = (0..10).map(at).collect();
            all.dedup();
            // Sharp: on whole pixels, not anywhere between them.
            assert!(all.len() <= 3, "{scale}");
        }
        assert!(moved.is_empty(), "{} of 350 differ: {:?}", moved.len(), &moved[..moved.len().min(12)]);
    }

    #[test]
    fn hebrew_runs_right_to_left_and_the_rest_left_to_right() {
        assert!(right_to_left("מוזיקה"));
        assert!(right_to_left("+3 נוספים"));
        assert!(right_to_left("12:30 · היום"));
        assert!(!right_to_left("Spotify — שיר"));
        assert!(!right_to_left("Wi-Fi"));
        assert!(!right_to_left("42%"));
        assert!(!right_to_left(""));
        assert!(!reads_rtl("182 GB פנויים", false));
        assert!(reads_rtl("182 GB פנויים", true));
        assert!(!reads_rtl("Wi-Fi", true));
    }
}
