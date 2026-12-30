use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use swar_core::{Language, ModelArtifact, ModelManifest, ModelStatus, SwarError};

#[derive(Debug, Clone)]
pub struct InstallProgress {
    pub file: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: String,
}

#[derive(Debug, Clone)]
pub struct ModelStore {
    models_dir: PathBuf,
    manifest: ModelManifest,
}

impl ModelStore {
    pub fn new(models_dir: PathBuf, manifest: ModelManifest) -> Self {
        Self {
            models_dir,
            manifest,
        }
    }

    pub fn pinned(models_dir: PathBuf) -> Self {
        Self::new(models_dir, ModelManifest::pinned())
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    pub fn manifest(&self) -> &ModelManifest {
        &self.manifest
    }

    pub fn artifact_path(&self, artifact: &ModelArtifact) -> PathBuf {
        self.models_dir.join(&artifact.unpacked_filename)
    }

    pub fn list_status(&self) -> Vec<ModelStatus> {
        self.manifest
            .artifacts
            .iter()
            .map(|a| {
                let path = self.artifact_path(a);
                let meta = fs::metadata(&path).ok();
                let installed = meta.as_ref().is_some_and(|m| m.is_file() && m.len() > 0);
                let size_bytes = meta.map_or(a.compressed_size, |m| m.len());
                ModelStatus {
                    id: a.id.clone(),
                    language: a.language,
                    filename: a.unpacked_filename.clone(),
                    installed,
                    size_bytes,
                    license: a.license.clone(),
                }
            })
            .collect()
    }

    /// Resolve installed `(asr_model_path, vad_model_path)` for `lang`.
    pub fn resolve_paths(&self, lang: Language) -> Result<(PathBuf, PathBuf), SwarError> {
        let vad = self.manifest.vad().ok_or(SwarError::VadMissing)?;
        let vad_path = self.artifact_path(vad);
        if !vad_path.is_file() {
            return Err(SwarError::VadMissing);
        }

        let asr = self
            .manifest
            .for_language(lang)
            .ok_or(SwarError::ModelMissing(lang))?;
        let asr_path = self.artifact_path(asr);
        if !asr_path.is_file() {
            return Err(SwarError::ModelMissing(lang));
        }

        Ok((asr_path, vad_path))
    }

    /// Install VAD + requested language (or both languages if `lang` is `None`).
    pub fn install(
        &self,
        lang: Option<Language>,
        offline_mode: bool,
        mut on_progress: impl FnMut(InstallProgress),
    ) -> Result<Vec<PathBuf>, SwarError> {
        if offline_mode {
            return Err(SwarError::OfflineModeBlocked);
        }
        self.manifest.validate()?;
        fs::create_dir_all(&self.models_dir)
            .map_err(|e| SwarError::Storage(format!("failed to create models dir: {e}")))?;

        let mut targets: Vec<&ModelArtifact> = Vec::new();
        if let Some(vad) = self.manifest.vad() {
            targets.push(vad);
        }
        match lang {
            Some(l) => {
                let a = self
                    .manifest
                    .for_language(l)
                    .ok_or(SwarError::ModelMissing(l))?;
                targets.push(a);
            }
            None => {
                for l in Language::ALL {
                    if let Some(a) = self.manifest.for_language(l) {
                        targets.push(a);
                    }
                }
            }
        }

        let mut installed_paths = Vec::new();
        for artifact in targets {
            let final_path = self.artifact_path(artifact);
            if final_path.is_file() && self.verify_installed_file(artifact, &final_path).is_ok() {
                on_progress(InstallProgress {
                    file: artifact.unpacked_filename.clone(),
                    downloaded_bytes: artifact.compressed_size,
                    total_bytes: artifact.compressed_size,
                    stage: "already_installed".to_string(),
                });
                installed_paths.push(final_path);
                continue;
            }

            let url = artifact.download_url(&self.manifest.hf_revision);
            let resp = ureq::get(&url)
                .set("User-Agent", "swar/0.2")
                .call()
                .map_err(|e| SwarError::DownloadFailed(format!("{}: {e}", artifact.id)))?;
            let reader = resp.into_reader();
            let path = self.install_from_reader(artifact, reader, true, &mut on_progress)?;
            installed_paths.push(path);
        }

        Ok(installed_paths)
    }

    /// Stage, verify size + SHA-256, gunzip with strict output cap, optional load test, and atomically rename.
    /// If verification fails, the bad staging file is quarantined and any existing model is untouched.
    pub fn install_from_reader<R: Read>(
        &self,
        artifact: &ModelArtifact,
        mut reader: R,
        smoke_test_load: bool,
        on_progress: &mut dyn FnMut(InstallProgress),
    ) -> Result<PathBuf, SwarError> {
        let staging_dir = self.models_dir.join(".staging");
        let quarantine_dir = self.models_dir.join(".quarantine");
        fs::create_dir_all(&staging_dir)
            .map_err(|e| SwarError::Storage(format!("cannot create staging dir: {e}")))?;

        let gz_stage = staging_dir.join(format!("{}.gz.part", artifact.id));
        let unpacked_stage = staging_dir.join(format!("{}.part", artifact.unpacked_filename));
        let _ = fs::remove_file(&gz_stage);
        let _ = fs::remove_file(&unpacked_stage);

        let mut gz_file = File::create(&gz_stage)
            .map_err(|e| SwarError::Storage(format!("cannot create staging file: {e}")))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;

        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| SwarError::DownloadFailed(format!("stream read failed: {e}")))?;
            if n == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > artifact.compressed_size {
                drop(gz_file);
                quarantine_file(&gz_stage, &quarantine_dir);
                return Err(SwarError::ModelCorrupt(format!(
                    "{} exceeded expected size {} bytes",
                    artifact.id, artifact.compressed_size
                )));
            }
            hasher.update(&buf[..n]);
            gz_file
                .write_all(&buf[..n])
                .map_err(|e| SwarError::Storage(format!("write failed (disk full?): {e}")))?;

            on_progress(InstallProgress {
                file: artifact.unpacked_filename.clone(),
                downloaded_bytes: downloaded,
                total_bytes: artifact.compressed_size,
                stage: "downloading".to_string(),
            });
        }
        gz_file
            .sync_all()
            .map_err(|e| SwarError::Storage(format!("sync staging file failed: {e}")))?;
        drop(gz_file);

        if downloaded != artifact.compressed_size {
            quarantine_file(&gz_stage, &quarantine_dir);
            return Err(SwarError::ModelCorrupt(format!(
                "{} truncated: got {downloaded} bytes, expected {}",
                artifact.id, artifact.compressed_size
            )));
        }

        let actual_sha = hex_lower(&hasher.finalize());
        if !actual_sha.eq_ignore_ascii_case(&artifact.compressed_sha256) {
            quarantine_file(&gz_stage, &quarantine_dir);
            return Err(SwarError::ModelCorrupt(format!(
                "{} sha256 mismatch: got {actual_sha}, expected {}",
                artifact.id, artifact.compressed_sha256
            )));
        }

        on_progress(InstallProgress {
            file: artifact.unpacked_filename.clone(),
            downloaded_bytes: downloaded,
            total_bytes: artifact.compressed_size,
            stage: "unpacking".to_string(),
        });

        let gz_in = File::open(&gz_stage)
            .map_err(|e| SwarError::Storage(format!("reopen staging gz failed: {e}")))?;
        let mut decoder = GzDecoder::new(gz_in);
        let mut out_file = File::create(&unpacked_stage)
            .map_err(|e| SwarError::Storage(format!("create unpacked file failed: {e}")))?;
        let mut unpacked: u64 = 0;

        loop {
            let n = match decoder.read(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    drop(out_file);
                    quarantine_file(&gz_stage, &quarantine_dir);
                    let _ = fs::remove_file(&unpacked_stage);
                    return Err(SwarError::ModelCorrupt(format!(
                        "{} gzip decode failed: {e}",
                        artifact.id
                    )));
                }
            };
            if n == 0 {
                break;
            }
            unpacked = unpacked.saturating_add(n as u64);
            if unpacked > artifact.max_unpacked_bytes {
                drop(out_file);
                quarantine_file(&gz_stage, &quarantine_dir);
                let _ = fs::remove_file(&unpacked_stage);
                return Err(SwarError::ModelCorrupt(format!(
                    "{} unpacked size exceeded limit {}",
                    artifact.id, artifact.max_unpacked_bytes
                )));
            }
            out_file.write_all(&buf[..n]).map_err(|e| {
                SwarError::Storage(format!("unpack write failed (disk full?): {e}"))
            })?;
        }
        out_file
            .sync_all()
            .map_err(|e| SwarError::Storage(format!("sync unpacked file failed: {e}")))?;
        drop(out_file);
        let _ = fs::remove_file(&gz_stage);

        if smoke_test_load {
            on_progress(InstallProgress {
                file: artifact.unpacked_filename.clone(),
                downloaded_bytes: downloaded,
                total_bytes: artifact.compressed_size,
                stage: "verifying".to_string(),
            });
            if let Err(err) = self.verify_installed_file(artifact, &unpacked_stage) {
                quarantine_file(&unpacked_stage, &quarantine_dir);
                return Err(err);
            }
        }

        let final_path = self.artifact_path(artifact);
        fs::rename(&unpacked_stage, &final_path)
            .map_err(|e| SwarError::Storage(format!("atomic rename failed: {e}")))?;

        on_progress(InstallProgress {
            file: artifact.unpacked_filename.clone(),
            downloaded_bytes: downloaded,
            total_bytes: artifact.compressed_size,
            stage: "done".to_string(),
        });

        Ok(final_path)
    }

    /// Smoke-test that TinyASR actually accepts the unpacked model file without error.
    pub fn verify_installed_file(
        &self,
        artifact: &ModelArtifact,
        path: &Path,
    ) -> Result<(), SwarError> {
        if artifact.id == "silero_vad" {
            let bytes = fs::read(path)
                .map_err(|e| SwarError::Storage(format!("cannot read vad file: {e}")))?;
            tinyasr::Vad::from_onnx(&bytes)
                .map_err(|e| SwarError::ModelCorrupt(format!("silero_vad load failed: {e}")))?;
            return Ok(());
        }

        let vad_art = self.manifest.vad().ok_or(SwarError::VadMissing)?;
        let vad_path = self.artifact_path(vad_art);
        if !vad_path.is_file() {
            return Err(SwarError::VadMissing);
        }
        tinyasr::Models::load_file(path, &vad_path)
            .map_err(|e| SwarError::ModelCorrupt(format!("{} load failed: {e}", artifact.id)))?;
        Ok(())
    }

    pub fn remove_language(&self, lang: Language) -> Result<(), SwarError> {
        let artifact = self
            .manifest
            .for_language(lang)
            .ok_or(SwarError::ModelMissing(lang))?;
        let path = self.artifact_path(artifact);
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| SwarError::Storage(format!("failed to remove model: {e}")))?;
        }
        Ok(())
    }
}

fn quarantine_file(staged: &Path, quarantine_dir: &Path) {
    if fs::create_dir_all(quarantine_dir).is_ok()
        && let Some(name) = staged.file_name()
    {
        let dest = quarantine_dir.join(name);
        if fs::rename(staged, dest).is_ok() {
            return;
        }
    }
    let _ = fs::remove_file(staged);
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Helper to create a valid gzipped payload for tests.
#[cfg(test)]
fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use tempfile::tempdir;

    fn test_artifact(gz: &[u8], max_unpacked: u64) -> ModelArtifact {
        let mut h = Sha256::new();
        h.update(gz);
        ModelArtifact {
            id: "test_model".into(),
            language: Some(Language::Bn),
            remote_path: "models/test.tzf.gz".into(),
            unpacked_filename: "test.tzf".into(),
            compressed_size: gz.len() as u64,
            compressed_sha256: hex_lower(&h.finalize()),
            max_unpacked_bytes: max_unpacked,
            license: "Apache-2.0".into(),
        }
    }

    #[test]
    fn installs_valid_gzipped_artifact() {
        let dir = tempdir().unwrap();
        let store = ModelStore::pinned(dir.path().to_path_buf());
        let raw = b"valid-test-payload-bytes";
        let gz = gzip_bytes(raw);
        let art = test_artifact(&gz, 1024);

        let path = store
            .install_from_reader(&art, io::Cursor::new(&gz), false, &mut |_| {})
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), raw);
    }

    #[test]
    fn rejects_truncated_download_and_preserves_existing_file() {
        let dir = tempdir().unwrap();
        let store = ModelStore::pinned(dir.path().to_path_buf());
        let raw = b"original-good-model";
        let gz = gzip_bytes(raw);
        let art = test_artifact(&gz, 1024);

        // Pre-install good file
        let existing = store.artifact_path(&art);
        fs::write(&existing, raw).unwrap();

        // Attempt truncated install
        let truncated = &gz[..gz.len() / 2];
        let err = store
            .install_from_reader(&art, io::Cursor::new(truncated), false, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, SwarError::ModelCorrupt(_)));
        assert_eq!(fs::read(&existing).unwrap(), raw);
    }

    #[test]
    fn rejects_wrong_sha256_and_quarantines() {
        let dir = tempdir().unwrap();
        let store = ModelStore::pinned(dir.path().to_path_buf());
        let gz = gzip_bytes(b"hello");
        let mut art = test_artifact(&gz, 1024);
        art.compressed_sha256 = "0".repeat(64);

        let err = store
            .install_from_reader(&art, io::Cursor::new(&gz), false, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, SwarError::ModelCorrupt(_)));
        assert!(!store.artifact_path(&art).exists());
        assert!(dir.path().join(".quarantine/test_model.gz.part").exists());
    }

    #[test]
    fn rejects_unpacked_zip_bomb() {
        let dir = tempdir().unwrap();
        let store = ModelStore::pinned(dir.path().to_path_buf());
        let raw = vec![b'A'; 4096];
        let gz = gzip_bytes(&raw);
        let art = test_artifact(&gz, 128);

        let err = store
            .install_from_reader(&art, io::Cursor::new(&gz), false, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, SwarError::ModelCorrupt(_)));
    }

    #[test]
    fn offline_mode_blocks_downloads() {
        let dir = tempdir().unwrap();
        let store = ModelStore::pinned(dir.path().to_path_buf());
        let err = store.install(Some(Language::Bn), true, |_| {}).unwrap_err();
        assert_eq!(err, SwarError::OfflineModeBlocked);
    }
}
