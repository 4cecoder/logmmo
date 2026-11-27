//! The save circles: list-E entries built by the factory `0x08007499`, read from
//! `assets/content/save_points.json` (`tools/extract_save_points.py --rom`). Stepping into one runs
//! script package 11, which opens the save menu with accessor 140 (`docs/re/save.md`).

use std::fmt;
use std::fs;
use std::path::Path;

use serde::Deserialize;

/// Script package a save circle starts (`FUN_0800748C`, the literal at `0x080074C0`).
pub const SAVE_CIRCLE_PACKAGE: u16 = 11;

/// One save circle and its box in map pixels, `[x0, y0, x1, y1]` (record `+0x08..+0x0F`).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub struct SaveCircle {
    pub group: u8,
    pub area_id: u8,
    /// The entry's activation word (`FUN_08004784`); decode it with
    /// `transitions::Activation::from_word`.
    pub activation: u32,
    #[serde(rename = "box")]
    pub rect: [i32; 4],
}

impl SaveCircle {
    /// True when `(x, y)` is inside the box, `x0 <= x < x1` and `y0 <= y < y1` (inferred edges,
    /// as for the exit boxes).
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.rect[0]..self.rect[2]).contains(&x) && (self.rect[1]..self.rect[3]).contains(&y)
    }
}

#[derive(Debug)]
pub enum SaveCircleError {
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for SaveCircleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "reading save_points.json: {error}"),
            Self::Json(error) => write!(formatter, "parsing save_points.json: {error}"),
        }
    }
}

impl std::error::Error for SaveCircleError {}

#[derive(Deserialize)]
struct SavePointsFile {
    save_points: Vec<SaveCircle>,
}

/// Reads every save circle from `save_points.json` in the content directory.
///
/// # Errors
/// Fails when the file is missing or malformed.
pub fn load_save_circles(content_root: &Path) -> Result<Vec<SaveCircle>, SaveCircleError> {
    let text =
        fs::read_to_string(content_root.join("save_points.json")).map_err(SaveCircleError::Io)?;
    let file: SavePointsFile = serde_json::from_str(&text).map_err(SaveCircleError::Json)?;
    Ok(file.save_points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_the_43_save_circles_with_their_boxes() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content");
        let circles = load_save_circles(&root).expect("save_points.json loads");
        assert_eq!(circles.len(), 43);
        let first = circles
            .iter()
            .find(|circle| (circle.group, circle.area_id) == (1, 10))
            .expect("area (1, 10) has a save circle");
        assert_eq!(first.rect, [256, 320, 296, 360]);
        assert!(first.contains(270, 330));
        assert!(!first.contains(296, 330));
    }
}
