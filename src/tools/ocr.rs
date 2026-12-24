//! Reading the words in a part of the screen, with Windows' own text
//! recognition: on this PC, in the languages set up in Windows.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::Result;

use super::News;
use super::capture::Shot;
use crate::events::{AppEvent, EventSender};
use crate::net;

/// Parts up to this size (px) are read twice as large: small letters are
/// found much better so.
const SMALL: u32 = 1300;

/// Reads `shot` in the background; `News::Text` says what is in it.
pub fn read(shot: Shot, tx: EventSender) {
    net::spawn("read-text", move || {
        let words = words_in(&shot).map_err(|e| e.to_string());
        tx.send(AppEvent::Tool(News::Text(words)));
    });
}

fn words_in(shot: &Shot) -> Result<String> {
    let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
    let (mut w, mut h) = (shot.at.width() as u32, shot.at.height() as u32);
    let most = OcrEngine::MaxImageDimension()?;
    let larger = (w.max(h) <= SMALL && w.max(h) * 2 <= most).then(|| doubled(w, &shot.px));
    if larger.is_some() {
        (w, h) = (w * 2, h * 2);
    }
    let writer = DataWriter::new()?;
    writer.WriteBytes(larger.as_deref().unwrap_or(&shot.px))?;
    let picture = SoftwareBitmap::CreateCopyFromBuffer(&writer.DetachBuffer()?, BitmapPixelFormat::Bgra8, w as i32, h as i32)?;
    let lines = engine.RecognizeAsync(&picture)?.join()?.Lines()?;
    let lines: Vec<String> = lines.into_iter().filter_map(|l| Some(l.Text().ok()?.to_string_lossy())).collect();
    Ok(lines.join("\r\n"))
}

/// Twice as wide and high, with the pixels between two their mean.
fn doubled(w: u32, px: &[u8]) -> Vec<u8> {
    let (w, h) = (w as usize, px.len() / 4 / (w as usize).max(1));
    let mut out = Vec::with_capacity(px.len() * 4);
    for y in 0..2 * h {
        let (y0, y1) = (y / 2, y.div_ceil(2).min(h - 1));
        for x in 0..2 * w {
            let (x0, x1) = (x / 2, x.div_ceil(2).min(w - 1));
            for c in 0..4 {
                let at = |x: usize, y: usize| px[(y * w + x) * 4 + c] as u32;
                out.push(((at(x0, y0) + at(x1, y0) + at(x0, y1) + at(x1, y1)) / 4) as u8);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::RectI;

    #[test]
    fn a_picture_twice_as_large_keeps_its_pixels_and_fills_between() {
        let px = [[0u8; 4], [100; 4]].concat();
        let out = doubled(2, &px);
        assert_eq!(out.len(), px.len() * 4);
        assert_eq!([out[0], out[4], out[8], out[12]], [0, 50, 100, 100]);
    }

    #[test]
    #[ignore = "needs a language with text recognition in Windows"]
    fn words_are_read() {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        use crate::ui::painter::{TextStyle, shot};
        let (w, h) = (360u32, 60u32);
        let px = shot::drawn(&shot::device(), (w, h), 1.0, (0, 0), crate::config::Rgba(255, 255, 255, 255), |p| {
            let r = crate::layout::RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
            let st = TextStyle { size: 18.0, color: crate::config::Rgba(0, 0, 0, 255), ..TextStyle::default() };
            p.text("Glasses for your screen 2027", crate::layout::RectF { x: 12.0, ..r }, &st);
        });
        let shot = Shot { at: RectI { left: 0, top: 0, right: w as i32, bottom: h as i32 }, px };
        assert_eq!(words_in(&shot).unwrap(), "Glasses for your screen 2027");
    }
}
