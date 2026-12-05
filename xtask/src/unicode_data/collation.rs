//! Collation data (filled in by the collation stage).

use super::{Output, RustOut};
use std::path::Path;

pub fn generate(_root: &Path, _output: &mut Output, _tables: &mut RustOut) -> Result<(), String> {
    Ok(())
}
