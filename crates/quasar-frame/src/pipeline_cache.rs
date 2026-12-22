//! Pipelines the driver compiled in an earlier run, kept in a file.
use crate::{Gpu, GraphicsResult, error, validation_scope};
use std::path::{Path, PathBuf};
use vulkanic_gal::*;

/// Marks the file and its layout; the checksum of the rest follows.
const MAGIC: &[u8; 8] = b"QPIPE001";
const HEADER: usize = 16;

fn checksum(data: &[u8]) -> u64 {
    // FNV-1a: the same in every build, and only accidents need catching.
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The driver data of a whole, undamaged file.
fn contents(file: &[u8]) -> Option<&[u8]> {
    let (header, data) = file.split_at_checked(HEADER)?;
    let sum = u64::from_le_bytes(header[8..].try_into().ok()?);
    (header.starts_with(MAGIC) && sum == checksum(data)).then_some(data)
}

impl Gpu {
    /// The file this device uses in `directory`. `None`: it has no
    /// pipeline cache.
    fn pipeline_cache_file(&self, directory: &Path) -> Option<PathBuf> {
        if !self.device.features().contains(Features::PIPELINE_CACHE) {
            return None;
        }
        util::pipeline_cache_key(&self.adapter.get_info()).map(|key| directory.join(key))
    }

    /// The device's pipeline cache, with what [`Self::save_pipeline_cache`]
    /// kept in `directory` by an earlier run. It starts empty when there is
    /// no file yet, or when the file is damaged or from another driver.
    /// `None`: the device has no such cache (only Vulkan does).
    ///
    /// Give it to whatever makes pipelines (`RenderPipelineDescriptor::cache`,
    /// or `RecordRenderer::set_pipeline_cache` in `quasar-render-3d`).
    ///
    /// The driver trusts the file. Keep `directory` in the user's own cache
    /// folder, never in anything downloaded or shared.
    pub fn load_pipeline_cache(&self, directory: &Path) -> GraphicsResult<Option<PipelineCache>> {
        let Some(path) = self.pipeline_cache_file(directory) else {
            return Ok(None);
        };
        let file = match std::fs::read(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(error(format!("{}: {e}", path.display()))),
        };
        validation_scope(self, || {
            // SAFETY: the data is what `PipelineCache::get_data` returned:
            // `save_pipeline_cache` wrote the file, and its checksum holds.
            // wgpu and the driver check that it fits this device.
            #[allow(unsafe_code)]
            unsafe {
                self.device.create_pipeline_cache(&PipelineCacheDescriptor {
                    label: Some("pipelines"),
                    data: contents(&file),
                    fallback: true,
                })
            }
        })
        .map(Some)
    }

    /// Keeps the pipelines in `cache` in `directory` for the next run. Call
    /// it after the game made its pipelines, such as when loading ends.
    /// Returns whether anything was written: nothing is when the file holds
    /// the same already.
    pub fn save_pipeline_cache(
        &self,
        cache: &PipelineCache,
        directory: &Path,
    ) -> GraphicsResult<bool> {
        let Some((path, data)) = self.pipeline_cache_file(directory).zip(cache.get_data()) else {
            return Ok(false);
        };
        if std::fs::read(&path).is_ok_and(|file| contents(&file) == Some(&data)) {
            return Ok(false);
        }
        let mut file = MAGIC.to_vec();
        file.extend(checksum(&data).to_le_bytes());
        file.extend(data);
        // Never half a file: written next to it, then moved into place.
        let part = path.with_extension(format!("{}.part", std::process::id()));
        std::fs::create_dir_all(directory)
            .and_then(|()| std::fs::write(&part, &file))
            .and_then(|()| std::fs::rename(&part, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&part);
                error(format!("{}: {e}", path.display()))
            })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_files_are_not_used() {
        let mut file = MAGIC.to_vec();
        file.extend(checksum(b"pipelines").to_le_bytes());
        file.extend(b"pipelines");
        assert_eq!(contents(&file), Some(&b"pipelines"[..]));
        assert_eq!(contents(&file[..file.len() - 1]), None);
        assert_eq!(contents(&file[..5]), None);
        assert_eq!(contents(&[]), None);
        for i in 0..file.len() {
            let mut damaged = file.clone();
            damaged[i] ^= 1;
            assert_eq!(contents(&damaged), None, "byte {i}");
        }
    }
}
