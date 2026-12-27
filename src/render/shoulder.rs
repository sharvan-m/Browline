//! The curved "shoulders" where a hanging notch meets the top edge: two
//! small corner pieces with a concave edge, filled with the same backdrop
//! and tint as the island. They sit in the island's outer `s` px columns
//! (the body is inset by `s`) and follow it while it animates.


use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::UI::Color;
use windows::UI::Composition::{CompositionBrush, CompositionPath, CompositionPathGeometry, CompositionSpriteShape, Compositor, ContainerVisual, ShapeVisual, SpriteVisual, Visual};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1Factory1, ID2D1Geometry};
use windows::Win32::System::WinRT::Graphics::Direct2D::{IGeometrySource2DInterop, IGeometrySource2DInterop_Impl};
use windows::core::{HSTRING, Interface, Ref, Result, implement};

use crate::layout::RectF;
use crate::config::Rgba;

/// Hands a polygon, or an open line, to the compositor as a D2D geometry
/// (CompositionPath needs this); rebuilt on whichever factory it asks for.
#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct GeometrySource {
    geo: ID2D1Geometry,
    pts: Vec<Vector2>,
    open: bool,
}

impl IGeometrySource2D_Impl for GeometrySource_Impl {}

impl IGeometrySource2DInterop_Impl for GeometrySource_Impl {
    fn GetGeometry(&self) -> Result<ID2D1Geometry> {
        Ok(self.geo.clone())
    }

    fn TryGetGeometryUsingFactory(&self, factory: Ref<ID2D1Factory>) -> Result<ID2D1Geometry> {
        let f = factory.ok()?;
        polygon(f, &self.pts, self.open)
    }
}

fn polygon(factory: &ID2D1Factory, pts: &[Vector2], open: bool) -> Result<ID2D1Geometry> {
    unsafe {
        let geo = factory.CreatePathGeometry()?;
        let sink = geo.Open()?;
        sink.BeginFigure(pts[0], if open { D2D1_FIGURE_BEGIN_HOLLOW } else { D2D1_FIGURE_BEGIN_FILLED });
        sink.AddLines(&pts[1..]);
        sink.EndFigure(if open { D2D1_FIGURE_END_OPEN } else { D2D1_FIGURE_END_CLOSED });
        sink.Close()?;
        geo.cast()
    }
}

/// Straight pieces the curve is made of: too short to be seen.
const STEPS: usize = 32;
/// How far the curve keeps to the screen's edge, and to the island's side,
/// before it turns (of its size). A quarter of a circle has 0.55; with more it
/// leaves both so softly that no corner is felt.
const HOLD: f32 = 0.66;

/// The curve from the screen's edge (0, 0) down to the island's side (`s`, `s`),
/// moved `by` px into the island all along.
fn curve(s: f32, by: f32) -> Vec<Vector2> {
    let (a, b) = (s * HOLD, s * (1.0 - HOLD));
    (0..=STEPS)
        .map(|i| {
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            // A Bezier through (0, 0), (a, 0), (s, b), (s, s), and where it goes.
            let x = 3.0 * u * u * t * a + 3.0 * u * t * t * s + t * t * t * s;
            let y = 3.0 * u * t * t * b + t * t * t * s;
            let dx = 3.0 * u * u * a + 6.0 * u * t * (s - a);
            let dy = 6.0 * u * t * b + 3.0 * t * t * (s - b);
            let len = dx.hypot(dy).max(1e-6);
            Vector2 { x: x + dy / len * by, y: y - dx / len * by }
        })
        .collect()
}

/// Points of a shoulder `s` px square: a curve from the outer end of the
/// screen edge down to where the island's side begins.
pub fn shoulder_points(s: f32, left: bool) -> Vec<Vector2> {
    let mut pts = vec![Vector2 { x: s, y: 0.0 }];
    pts.extend(curve(s, 0.0));
    if !left {
        pts.iter_mut().for_each(|p| p.x = s - p.x);
    }
    pts
}

/// The outline of a notch hanging at the top of `r`, for pictures of one: its
/// shoulders reach `s` out at both sides, its lower corners are `radius` round.
pub fn outline(r: RectF, s: f32, radius: f32) -> Vec<Vector2> {
    let radius = radius.min(r.w / 2.0).min(r.h - s).max(0.0);
    let (right, bottom) = (r.x + r.w, r.y + r.h);
    let mut half: Vec<Vector2> = curve(s, 0.0).into_iter().map(|p| Vector2 { x: r.x - s + p.x, y: r.y + p.y }).collect();
    half.extend((0..=16).map(|i| {
        let a = i as f32 / 16.0 * std::f32::consts::FRAC_PI_2;
        Vector2 { x: r.x + radius - radius * a.cos(), y: bottom - radius + radius * a.sin() }
    }));
    let other: Vec<Vector2> = half.iter().rev().map(|p| Vector2 { x: r.x + right - p.x, y: p.y }).collect();
    half.extend(other);
    half
}

/// The screen edge a notch hangs from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// A shoulder piece `s` px square for a notch on `edge`: filled along the
/// screen edge and the side touching the body, cut away from both.
/// `first` is the piece at the start of the body (left, or top).
pub fn shoulder_piece(edge: Edge, s: f32, first: bool) -> Vec<Vector2> {
    let pts = shoulder_points(s, first);
    let map = |p: Vector2| match edge {
        Edge::Top => p,
        Edge::Bottom => Vector2 { x: p.x, y: s - p.y },
        Edge::Left => Vector2 { x: p.y, y: p.x },
        Edge::Right => Vector2 { x: s - p.y, y: p.x },
    };
    pts.into_iter().map(map).collect()
}

/// Where a piece sits on the island: (x, y) as fractions (0 or 1) of the
/// island's size less the piece's.
pub fn shoulder_corner(edge: Edge, first: bool) -> (f32, f32) {
    let end = if first { 0.0 } else { 1.0 };
    match edge {
        Edge::Top => (end, 0.0),
        Edge::Bottom => (end, 1.0),
        Edge::Left => (0.0, end),
        Edge::Right => (1.0, end),
    }
}

/// The body's clip (offset, size) inside an island of `size`: between the
/// shoulders, and, when hanging, pushed one `radius` past its edge so only
/// the corners away from the edge round.
pub fn body_clip(hang: Option<Edge>, size: Vector2, radius: f32, shoulder: f32) -> (Vector2, Vector2) {
    let (r, sh) = (radius, shoulder);
    let across = |len: f32| (len - 2.0 * sh).max(1.0);
    let v = |x: f32, y: f32| Vector2 { x, y };
    match hang {
        None => (v(sh, 0.0), v(across(size.x), size.y)),
        Some(Edge::Top) => (v(sh, -r), v(across(size.x), size.y + r)),
        Some(Edge::Bottom) => (v(sh, 0.0), v(across(size.x), size.y + r)),
        Some(Edge::Left) => (v(-r, sh), v(size.x + r, across(size.y))),
        Some(Edge::Right) => (v(0.0, sh), v(size.x + r, across(size.y))),
    }
}

pub(super) fn path(factory: &ID2D1Factory1, pts: &[Vector2], open: bool) -> Result<CompositionPath> {
    let geo = polygon(&factory.cast()?, pts, open)?;
    let source: IGeometrySource2D = GeometrySource { geo, pts: pts.to_vec(), open }.into();
    CompositionPath::Create(&source)
}

struct Piece {
    root: ContainerVisual,
    backdrop: SpriteVisual,
    tint: SpriteVisual,
    /// The line along its curve (see `IslandVisual::set_edge`), over the
    /// island: at its foot it reaches into the body.
    edge: ShapeVisual,
    line: CompositionPathGeometry,
    stroke: CompositionSpriteShape,
}

pub struct Shoulders {
    c: Compositor,
    factory: ID2D1Factory1,
    island: ContainerVisual,
    pieces: [Piece; 2],
    size_px: f32,
    edge: Edge,
    line_px: f32,
}

/// Room beside a shoulder for its line, which ends inside the body.
const REACH: f32 = 16.0;

impl Shoulders {
    pub fn new(c: &Compositor, factory: &ID2D1Factory1, parent: &ContainerVisual, island: &ContainerVisual) -> Result<Self> {
        let piece = || -> Result<Piece> {
            let root = c.CreateContainerVisual()?;
            root.SetIsVisible(false)?;
            let backdrop = c.CreateSpriteVisual()?;
            let tint = c.CreateSpriteVisual()?;
            for v in [&backdrop, &tint] {
                v.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
                root.Children()?.InsertAtTop(v)?;
            }
            let edge = c.CreateShapeVisual()?;
            edge.SetIsVisible(false)?;
            let line = c.CreatePathGeometry()?;
            let stroke = c.CreateSpriteShapeWithGeometry(&line)?;
            edge.Shapes()?.Append(&stroke)?;
            parent.Children()?.InsertAtTop(&edge)?;
            parent.Children()?.InsertAtBottom(&root)?;
            Ok(Piece { root, backdrop, tint, edge, line, stroke })
        };
        Ok(Self { c: c.clone(), factory: factory.clone(), island: island.clone(), pieces: [piece()?, piece()?], size_px: 0.0, edge: Edge::Top, line_px: 0.0 })
    }

    pub fn set_brushes(&self, backdrop: &CompositionBrush, tint: Option<&CompositionBrush>) -> Result<()> {
        for p in &self.pieces {
            p.backdrop.SetBrush(backdrop)?;
            p.tint.SetBrush(tint)?;
        }
        Ok(())
    }

    pub fn set_edge(&mut self, line: Option<(Rgba, f32)>) -> Result<()> {
        for p in &self.pieces {
            if let Some((c, px)) = line {
                p.stroke.SetStrokeBrush(&self.c.CreateColorBrushWithColor(Color { A: c.3, R: c.0, G: c.1, B: c.2 })?)?;
                p.stroke.SetStrokeThickness(px)?;
            }
        }
        let px = line.map_or(0.0, |l| l.1);
        if px != self.line_px {
            self.line_px = px;
            self.draw_line()?;
        }
        self.show_line()
    }

    /// The line is on a notch at the top, where the island has one.
    fn show_line(&self) -> Result<()> {
        let on = self.line_px > 0.0 && self.size_px > 0.0 && self.edge == Edge::Top;
        self.pieces.iter().try_for_each(|p| p.edge.SetIsVisible(on))
    }

    /// Its middle runs half its width inside the curve, so its outer side is
    /// the curve, and at its foot it is one with the line down the body's side.
    fn draw_line(&self) -> Result<()> {
        let s = self.size_px;
        if s <= 0.0 || self.line_px <= 0.0 {
            return Ok(());
        }
        for (i, p) in self.pieces.iter().enumerate() {
            let mut pts = curve(s, self.line_px / 2.0);
            if i == 1 {
                pts.iter_mut().for_each(|p| p.x = s + REACH - p.x);
            }
            p.line.SetPath(&path(&self.factory, &pts, true)?)?;
        }
        Ok(())
    }

    /// Shows shoulders `s` px wide for a notch on `edge` (0 hides them).
    /// They track the island's animated offset and size through expression
    /// animations.
    pub fn set_size(&mut self, edge: Edge, s: f32) -> Result<()> {
        if s <= 0.0 {
            for p in &self.pieces {
                p.root.SetIsVisible(false)?;
            }
            self.size_px = 0.0;
            return self.show_line();
        }
        if (s - self.size_px).abs() > 0.01 || edge != self.edge {
            const EXPR: &str = "Vector3(island.Offset.X + ax * (island.Size.X - w), island.Offset.Y + ay * (island.Size.Y - s), 0)";
            for (i, p) in self.pieces.iter().enumerate() {
                let first = i == 0;
                p.root.SetSize(Vector2 { x: s, y: s })?;
                let pts = shoulder_piece(edge, s, first);
                let geo = self.c.CreatePathGeometryWithPath(&path(&self.factory, &pts, false)?)?;
                p.root.SetClip(&self.c.CreateGeometricClipWithGeometry(&geo)?)?;
                let (ax, ay) = shoulder_corner(edge, first);
                p.edge.SetSize(Vector2 { x: s + REACH, y: s })?;
                // The line's own is wider, towards the middle.
                for (what, wide) in [(p.root.cast::<Visual>()?, s), (p.edge.cast()?, s + REACH)] {
                    let a = self.c.CreateExpressionAnimationWithExpression(&HSTRING::from(EXPR))?;
                    a.SetReferenceParameter(&HSTRING::from("island"), &self.island)?;
                    a.SetScalarParameter(&HSTRING::from("s"), s)?;
                    a.SetScalarParameter(&HSTRING::from("w"), wide)?;
                    a.SetScalarParameter(&HSTRING::from("ax"), ax)?;
                    a.SetScalarParameter(&HSTRING::from("ay"), ay)?;
                    what.StartAnimation(&HSTRING::from("Offset"), &a)?;
                    if edge == Edge::Top {
                        // A notch still lower than its shoulders has smaller
                        // ones: they'd hang below it.
                        let inner = if first { s } else { wide - s };
                        what.SetCenterPoint(Vector3 { x: inner, y: 0.0, z: 0.0 })?;
                        let k = self.c.CreateExpressionAnimationWithExpression(&HSTRING::from("Vector3(Clamp(island.Size.Y / s, 0.01, 1), Clamp(island.Size.Y / s, 0.01, 1), 1)"))?;
                        k.SetReferenceParameter(&HSTRING::from("island"), &self.island)?;
                        k.SetScalarParameter(&HSTRING::from("s"), s)?;
                        what.StartAnimation(&HSTRING::from("Scale"), &k)?;
                    } else {
                        what.StopAnimation(&HSTRING::from("Scale"))?;
                        what.SetScale(Vector3 { x: 1.0, y: 1.0, z: 1.0 })?;
                    }
                }
            }
            self.size_px = s;
            self.edge = edge;
            self.draw_line()?;
        }
        self.show_line()?;
        for p in &self.pieces {
            p.root.SetIsVisible(true)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn left_shoulder_hugs_the_top_and_its_inner_side() {
        let p = shoulder_points(10.0, true);
        let last = p[p.len() - 1];
        assert_eq!([(p[0].x, p[0].y), (p[1].x, p[1].y), (last.x, last.y)], [(10.0, 0.0), (0.0, 0.0), (10.0, 10.0)]);
    }

    #[test]
    fn the_shoulder_is_a_curve_without_a_corner() {
        let c = curve(12.0, 0.0);
        let turn = |i: usize| {
            let way = |a: Vector2, b: Vector2| (b.y - a.y).atan2(b.x - a.x).to_degrees();
            way(c[i], c[i + 1]) - way(c[i - 1], c[i])
        };
        // It leaves the screen's edge along it and meets the side along that.
        assert!((c[1].y - c[0].y) / (c[1].x - c[0].x) < 0.06);
        assert!((c[STEPS].x - c[STEPS - 1].x) / (c[STEPS].y - c[STEPS - 1].y) < 0.06);
        // Always the same way round, and never by much at once.
        assert!((1..STEPS).all(|i| (0.0..9.0).contains(&turn(i))), "{:?}", (1..STEPS).map(turn).collect::<Vec<_>>());
    }

    #[test]
    fn the_line_along_the_curve_ends_where_the_one_down_the_side_begins() {
        for px in [1.5, 1.875, 3.0] {
            let c = curve(12.0, px / 2.0);
            let end = c[STEPS];
            assert!((end.x - 12.0 - px / 2.0).abs() < 1e-3 && (end.y - 12.0).abs() < 1e-3, "{px}: {end:?}");
        }
    }

    #[test]
    fn top_pieces_are_the_original_shoulders() {
        assert_eq!(shoulder_piece(Edge::Top, 10.0, true), shoulder_points(10.0, true));
        assert_eq!(shoulder_piece(Edge::Top, 10.0, false), shoulder_points(10.0, false));
    }

    #[test]
    fn each_edge_fills_along_the_screen_edge_and_is_cut_away_from_it() {
        // (edge, first piece?, the screen-edge side's two corners, where the body's side begins)
        let cases = [
            (Edge::Bottom, true, [(0.0, 10.0), (10.0, 10.0)], (10.0, 0.0)),
            (Edge::Left, true, [(0.0, 0.0), (0.0, 10.0)], (10.0, 10.0)),
            (Edge::Left, false, [(0.0, 10.0), (0.0, 0.0)], (10.0, 0.0)),
            (Edge::Right, true, [(10.0, 0.0), (10.0, 10.0)], (0.0, 10.0)),
            (Edge::Right, false, [(10.0, 10.0), (10.0, 0.0)], (0.0, 0.0)),
        ];
        for (edge, first, along, inner) in cases {
            let p = shoulder_piece(edge, 10.0, first);
            let last = p[p.len() - 1];
            assert_eq!([(p[1].x, p[1].y), (p[0].x, p[0].y)], along, "{edge:?} {first}");
            assert_eq!((last.x, last.y), inner, "{edge:?} {first}");
            assert!(p.iter().all(|v| (-0.01..=10.01).contains(&v.x) && (-0.01..=10.01).contains(&v.y)));
        }
    }

    #[test]
    fn pieces_sit_at_the_two_ends_of_the_body_on_its_edge() {
        // (x, y) as fractions of the island's free room (size - s).
        assert_eq!((shoulder_corner(Edge::Top, true), shoulder_corner(Edge::Top, false)), ((0.0, 0.0), (1.0, 0.0)));
        assert_eq!((shoulder_corner(Edge::Bottom, true), shoulder_corner(Edge::Bottom, false)), ((0.0, 1.0), (1.0, 1.0)));
        assert_eq!((shoulder_corner(Edge::Left, true), shoulder_corner(Edge::Left, false)), ((0.0, 0.0), (0.0, 1.0)));
        assert_eq!((shoulder_corner(Edge::Right, true), shoulder_corner(Edge::Right, false)), ((1.0, 0.0), (1.0, 1.0)));
    }

    #[test]
    fn the_body_runs_past_its_edge_and_between_its_shoulders() {
        let size = Vector2 { x: 100.0, y: 40.0 };
        let v = |x: f32, y: f32| Vector2 { x, y };
        // Top: inset 8 at both ends of x; lifted 12 above y = 0.
        assert_eq!(body_clip(Some(Edge::Top), size, 12.0, 8.0), (v(8.0, -12.0), v(84.0, 52.0)));
        assert_eq!(body_clip(Some(Edge::Bottom), size, 12.0, 8.0), (v(8.0, 0.0), v(84.0, 52.0)));
        let tall = Vector2 { x: 40.0, y: 100.0 };
        assert_eq!(body_clip(Some(Edge::Left), tall, 12.0, 8.0), (v(-12.0, 8.0), v(52.0, 84.0)));
        assert_eq!(body_clip(Some(Edge::Right), tall, 12.0, 8.0), (v(0.0, 8.0), v(52.0, 84.0)));
        // Floating: the whole island, all corners round.
        assert_eq!(body_clip(None, size, 12.0, 0.0), (v(0.0, 0.0), size));
    }

    #[test]
    fn right_shoulder_mirrors_the_left() {
        let l = shoulder_points(10.0, true);
        let r = shoulder_points(10.0, false);
        for (a, b) in l.iter().zip(&r) {
            assert!((a.x - (10.0 - b.x)).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4);
        }
    }
}
