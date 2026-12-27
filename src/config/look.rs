//! What a theme is besides its colours: where the tabs are, how corners,
//! sliders and graphs are drawn, and the lettering. Every built-in theme has
//! a look of its own; one of the user's own takes any of them (`look = "mono"`).

use serde::Deserialize;

/// Where the tabs are on the open island.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Nav {
    Left,
    Right,
    Top,
    /// A dock along the bottom.
    #[default]
    Bottom,
}

impl Nav {
    pub fn is_side(self) -> bool {
        matches!(self, Nav::Left | Nav::Right)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Corners {
    Sharp,
    /// Cut close: a pill becomes a tag.
    Cut,
    Round,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Lettering {
    /// Windows' own.
    Plain,
    /// Bahnschrift, as on road signs.
    Sign,
    /// Georgia, as in a book.
    Book,
    /// Consolas, as in a terminal.
    Typed,
    /// Trebuchet.
    Soft,
    /// Candara.
    Pen,
}

/// How the chosen tab, or the chosen one of a few words, is marked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    /// A block of the accent.
    Block,
    /// A breath of the accent, its words in the accent.
    Tint,
    /// A line beside it.
    Line,
    /// A frame round it.
    Frame,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slide {
    Ruler,
    /// One thick bar, filled so far.
    Bar,
    /// A fine line with a round handle.
    Knob,
    Dots,
    /// Blocks side by side, as a level meter has.
    Blocks,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Graph {
    Bars,
    Area,
    /// Steps without gaps.
    Steps,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    Browline,
    Wallpaper,
    Glass,
    Mono,
    Black,
    Graphite,
    Light,
    Ocean,
    Forest,
    Sunset,
    Rose,
    Violet,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Parts {
    pub nav: Nav,
    pub corners: Corners,
    pub letters: Lettering,
    pub mark: Mark,
    pub slide: Slide,
    pub graph: Graph,
    /// The song's cover as a record instead of a square.
    pub disc: bool,
    /// The heavy bar along the top.
    pub brow: bool,
    /// The island's corners, closed and open.
    pub radius: (f32, f32),
}

impl Look {
    #[cfg(test)]
    pub const ALL: [Look; 12] = [
        Look::Browline, Look::Wallpaper, Look::Glass, Look::Mono, Look::Black, Look::Graphite,
        Look::Light, Look::Ocean, Look::Forest, Look::Sunset, Look::Rose, Look::Violet,
    ];

    pub const fn parts(self) -> Parts {
        use {Corners::*, Graph::*, Lettering::*, Mark::*, Nav::*, Slide::*};
        match self {
            Look::Browline => parts(Bottom, Round, Plain, Block, Bar, Area, false, false, (15.0, 34.0)),
            Look::Wallpaper => parts(Top, Round, Plain, Tint, Knob, Area, true, false, (15.0, 28.0)),
            Look::Glass => parts(Top, Round, Sign, Block, Dots, Area, false, false, (15.0, 24.0)),
            Look::Mono => parts(Left, Sharp, Typed, Frame, Blocks, Steps, false, false, (9.0, 12.0)),
            Look::Black => parts(Right, Sharp, Sign, Line, Bar, Bars, false, true, (11.0, 16.0)),
            Look::Graphite => parts(Left, Cut, Sign, Block, Ruler, Bars, false, true, (12.0, 18.0)),
            Look::Light => parts(Top, Cut, Book, Line, Knob, Area, false, false, (12.0, 20.0)),
            Look::Ocean => parts(Bottom, Round, Soft, Tint, Dots, Area, true, false, (16.0, 36.0)),
            Look::Forest => parts(Left, Round, Pen, Tint, Bar, Area, false, false, (15.0, 26.0)),
            Look::Sunset => parts(Right, Round, Soft, Block, Knob, Steps, true, false, (15.0, 28.0)),
            Look::Rose => parts(Bottom, Round, Book, Line, Knob, Area, true, false, (16.0, 34.0)),
            Look::Violet => parts(Top, Cut, Sign, Frame, Blocks, Bars, false, true, (12.0, 20.0)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
const fn parts(nav: Nav, corners: Corners, letters: Lettering, mark: Mark, slide: Slide, graph: Graph, disc: bool, brow: bool, radius: (f32, f32)) -> Parts {
    Parts { nav, corners, letters, mark, slide, graph, disc, brow, radius }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_themes_are_built_alike() {
        // Colours aside, any two differ in at least three things one sees.
        for (i, a) in Look::ALL.iter().enumerate() {
            for b in &Look::ALL[i + 1..] {
                let (x, y) = (a.parts(), b.parts());
                let differ = [x.nav != y.nav, x.corners != y.corners, x.letters != y.letters, x.mark != y.mark, x.slide != y.slide, x.graph != y.graph, x.disc != y.disc, x.brow != y.brow];
                assert!(differ.iter().filter(|d| **d).count() >= 3, "{a:?} and {b:?}");
            }
        }
    }
}
