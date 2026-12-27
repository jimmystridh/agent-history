//! Writing history files that other programs read and own.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use crate::error::Result;

/// Writes `target` through a file next to it, so it changes only once
/// everything is written. It gets the permissions of `source`: histories are
/// often readable by their owner only.
pub(crate) fn write_like(
    source: &Path,
    target: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<()>,
) -> Result<()> {
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let staged = dir.join(format!(".agent-history-{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| {
        let file = File::create(&staged)?;
        if let Ok(metadata) = fs::metadata(source) {
            file.set_permissions(metadata.permissions())?;
        }
        let mut out = BufWriter::new(file);
        write(&mut out)?;
        out.into_inner()
            .map_err(|error| error.into_error())?
            .sync_all()?;
        fs::rename(&staged, target)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written
}
