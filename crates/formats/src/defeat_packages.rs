//! The defeat packages of the scripted fighters. A list-0 field object entry (factory `0x0800FD55`)
//! holds at entry `+0x14` a closure `{0x0800424F, package}`; `0x0800424E` starts that sequence package
//! (`sequence_start`, `0x08012588`). The cave fighter of (1, 15) runs package 90 ("You win! I give
//! up!", flag 10) this way, and the (1, 20) fighters run packages 102 and 103 (flag 13). The data is
//! `assets/content/defeat-packages.json`, written by `tools/extract_defeat_packages.py`; see
//! `docs/re/combat.md` ("Defeat packages").

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use serde::Deserialize;

/// The defeat package manifest, in the content directory.
pub const MANIFEST_NAME: &str = "defeat-packages.json";

const FORMAT: &str = "defeat-packages-1";

#[derive(Debug)]
pub enum DefeatPackageError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Format(String),
    Duplicate {
        group: u8,
        area_id: u8,
        list_index: usize,
    },
}

impl fmt::Display for DefeatPackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "reading {MANIFEST_NAME}: {error}"),
            Self::Json(error) => write!(formatter, "parsing {MANIFEST_NAME}: {error}"),
            Self::Format(format) => {
                write!(
                    formatter,
                    "{MANIFEST_NAME} has format {format:?}, expected {FORMAT:?}"
                )
            }
            Self::Duplicate {
                group,
                area_id,
                list_index,
            } => write!(
                formatter,
                "{MANIFEST_NAME} lists area ({group}, {area_id}) entry {list_index} twice"
            ),
        }
    }
}

impl std::error::Error for DefeatPackageError {}

impl From<std::io::Error> for DefeatPackageError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for DefeatPackageError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

#[derive(Deserialize)]
struct Manifest {
    format: String,
    fighters: Vec<Fighter>,
}

#[derive(Deserialize)]
struct Fighter {
    group: u8,
    area_id: u8,
    list_index: usize,
    package: u16,
}

/// The defeat package of each scripted fighter, by area and list-0 index.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DefeatPackages {
    packages: BTreeMap<(u8, u8, usize), u16>,
}

impl DefeatPackages {
    /// Reads `defeat-packages.json` from the content directory.
    ///
    /// # Errors
    /// Fails when the file cannot be read or parsed, has another format, or lists an entry twice.
    pub fn load(content_root: &Path) -> Result<Self, DefeatPackageError> {
        Self::parse(&fs::read_to_string(content_root.join(MANIFEST_NAME))?)
    }

    /// Parses the manifest text.
    ///
    /// # Errors
    /// Fails when the text is not the manifest, has another format, or lists an entry twice.
    pub fn parse(text: &str) -> Result<Self, DefeatPackageError> {
        let manifest: Manifest = serde_json::from_str(text)?;
        if manifest.format != FORMAT {
            return Err(DefeatPackageError::Format(manifest.format));
        }
        let mut packages = BTreeMap::new();
        for fighter in manifest.fighters {
            let key = (fighter.group, fighter.area_id, fighter.list_index);
            if packages.insert(key, fighter.package).is_some() {
                return Err(DefeatPackageError::Duplicate {
                    group: fighter.group,
                    area_id: fighter.area_id,
                    list_index: fighter.list_index,
                });
            }
        }
        Ok(Self { packages })
    }

    /// The package the fighter built from list-0 entry `list_index` of area (`group`, `area_id`) runs
    /// once it is defeated, or None for an ordinary enemy.
    #[must_use]
    pub fn package(&self, group: u8, area_id: u8, list_index: usize) -> Option<u16> {
        self.packages.get(&(group, area_id, list_index)).copied()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.packages.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/content")
    }

    #[test]
    fn the_story_fighters_have_their_defeat_packages() {
        let table = DefeatPackages::load(&content_root()).expect("defeat-packages.json loads");
        assert_eq!(table.len(), 66);
        assert_eq!(
            table.package(1, 15, 1),
            Some(90),
            "the cave fighter: flag 10"
        );
        assert_eq!(
            table.package(1, 20, 8),
            Some(103),
            "the saga 1 end: flag 13"
        );
        assert_eq!(
            table.package(1, 15, 0),
            None,
            "a talk trigger has no defeat package"
        );
    }

    #[test]
    fn a_repeated_entry_is_refused() {
        let text = r#"{"format":"defeat-packages-1","fighters":[
            {"group":1,"area_id":15,"list_index":1,"package":90},
            {"group":1,"area_id":15,"list_index":1,"package":91}]}"#;
        assert!(matches!(
            DefeatPackages::parse(text),
            Err(DefeatPackageError::Duplicate { .. })
        ));
    }

    #[test]
    fn another_format_is_refused() {
        let text = r#"{"format":"defeat-packages-0","fighters":[]}"#;
        assert!(matches!(
            DefeatPackages::parse(text),
            Err(DefeatPackageError::Format(_))
        ));
    }
}
