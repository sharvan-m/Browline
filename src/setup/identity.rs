//! Windows shows an app's notifications only to apps with a signed package of
//! their own. Browline has none yet: the Notifications tab says so when it is
//! set up.
//! The name in the manifest is still written here, for the setup and the app.

use crate::i18n::trf;
use std::path::Path;

/// In front of the name in the manifest, and the two ends it can have.
const NAMED: &[u8] = b"packageName=\"Browline.";
const APP: &[u8; 8] = b"Personal";
const SETUP: &[u8; 8] = b"SetupApp";

/// Whether there is a signed package that Windows would give notifications to.
pub const PACKAGED: bool = false;

/// `program` as one of the package (`app`), or as a setup.
pub fn belonging(program: &[u8], app: bool) -> std::result::Result<Vec<u8>, String> {
    let name = NAMED.len()..NAMED.len() + APP.len();
    let is_name = |w: &[u8]| w.starts_with(NAMED) && w.ends_with(b"\"") && (w[name.clone()] == *APP || w[name.clone()] == *SETUP);
    let places: Vec<usize> = program.windows(name.end + 1).enumerate().filter(|(_, w)| is_name(w)).map(|(i, _)| i + name.start).collect();
    let &[at] = &places[..] else { return Err(trf("This file isn't whole ({} names)", &[&places.len()])) };
    let mut out = program.to_vec();
    out[at..at + APP.len()].copy_from_slice(if app { APP } else { SETUP });
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Done,
    /// The administrator's question was answered with No.
    Declined,
    Failed(String),
}

const NONE_YET: &str = "Browline has no signed package yet";

/// As an administrator (`--trust`, `--untrust`): there is no certificate.
pub fn trust(_on: bool) -> Result<(), String> {
    Err(NONE_YET.into())
}

pub fn register(_dir: &Path, _ask: bool) -> Outcome {
    Outcome::Failed(NONE_YET.into())
}

pub fn set_up(_exe: &Path) -> Outcome {
    Outcome::Failed(NONE_YET.into())
}

pub fn refresh(_dir: &Path) {}

pub fn unregister() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_changes_sides_and_back() {
        let setup = include_bytes!("../../res/app.manifest");
        let app = belonging(setup, true).unwrap();
        assert_ne!(app, setup);
        assert_eq!(belonging(&app, true).unwrap(), app);
        assert_eq!(belonging(&app, false).unwrap(), setup);
        assert!(belonging(b"something else", true).is_err());
        assert!(belonging(&[&app[..], &app[..]].concat(), true).is_err());
    }
}
