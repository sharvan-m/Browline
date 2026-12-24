//! The Tools tab: screenshots, and files into other formats.

pub mod capture;
pub mod choose;
pub mod convert;
pub mod documents;
pub mod libre;
pub mod media;
pub mod ocr;
pub mod office;
pub mod pages;
pub mod panel;
pub mod pdf;
pub mod picker;
mod shade;

use capture::{Saved, Thumb};

/// What a screenshot is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Take {
    /// A picture of what is picked.
    #[default]
    Area,
    /// A picture of the whole screen.
    Screen,
    /// The words in what is picked; no picture is kept.
    Text,
}

/// News from the background, the picker and drops.
#[derive(Debug)]
pub enum News {
    /// Files are being dragged over the island.
    DragIn,
    /// Files to convert.
    Files(Vec<String>),
    /// The last screenshots, the newest first.
    Shots(Vec<Thumb>),
    /// A screenshot was taken (or why it couldn't be).
    Shot(Result<Saved, String>),
    /// The words found in a part of the screen.
    Text(Result<String, String>),
    /// How far job number `job` is (0..=1).
    Progress { job: u64, part: f32 },
    Converted { job: u64, outcome: convert::Outcome },
}
