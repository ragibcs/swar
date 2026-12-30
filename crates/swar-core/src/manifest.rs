use crate::error::SwarError;
use crate::lang::Language;
use serde::{Deserialize, Serialize};

pub const PINNED_TINYASR_COMMIT: &str = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84";
pub const PINNED_HF_REVISION: &str = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239";
pub const HF_REPO: &str = "TelegramMessenger/TinyASR";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelArtifact {
    pub id: String,
    pub language: Option<Language>,
    pub remote_path: String,
    pub unpacked_filename: String,
    pub compressed_size: u64,
    pub compressed_sha256: String,
    pub max_unpacked_bytes: u64,
    pub license: String,
}

impl ModelArtifact {
    pub fn download_url(&self, revision: &str) -> String {
        format!(
            "https://huggingface.co/{HF_REPO}/resolve/{revision}/{}",
            self.remote_path
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelManifest {
    pub schema_version: u32,
    pub tinyasr_commit: String,
    pub hf_revision: String,
    pub artifacts: Vec<ModelArtifact>,
}

impl ModelManifest {
    /// Built-in pinned manifest verified against TelegramMessenger/TinyASR.
    pub fn pinned() -> Self {
        Self {
            schema_version: 1,
            tinyasr_commit: PINNED_TINYASR_COMMIT.to_string(),
            hf_revision: PINNED_HF_REVISION.to_string(),
            artifacts: vec![
                ModelArtifact {
                    id: "silero_vad".to_string(),
                    language: None,
                    remote_path: "models/silero_vad.onnx.gz".to_string(),
                    unpacked_filename: "silero_vad.onnx".to_string(),
                    compressed_size: 1_936_861,
                    compressed_sha256:
                        "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"
                            .to_string(),
                    max_unpacked_bytes: 16 * 1024 * 1024,
                    license: "MIT (Silero VAD)".to_string(),
                },
                ModelArtifact {
                    id: "bn".to_string(),
                    language: Some(Language::Bn),
                    remote_path: "models/bn.tzf.gz".to_string(),
                    unpacked_filename: "bn.tzf".to_string(),
                    compressed_size: 35_834_382,
                    compressed_sha256:
                        "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791"
                            .to_string(),
                    max_unpacked_bytes: 128 * 1024 * 1024,
                    license: "Apache-2.0 (TinyASR / YODAS v3 CC BY 3.0)".to_string(),
                },
                ModelArtifact {
                    id: "en".to_string(),
                    language: Some(Language::En),
                    remote_path: "models/en-ru-uk.tzf.gz".to_string(),
                    unpacked_filename: "en-ru-uk.tzf".to_string(),
                    compressed_size: 33_400_935,
                    compressed_sha256:
                        "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53"
                            .to_string(),
                    max_unpacked_bytes: 128 * 1024 * 1024,
                    license: "Apache-2.0 (TinyASR / YODAS v3 CC BY 3.0)".to_string(),
                },
            ],
        }
    }

    pub fn from_json_str(raw: &str) -> Result<Self, SwarError> {
        let m: Self = serde_json::from_str(raw)
            .map_err(|e| SwarError::ModelCorrupt(format!("invalid manifest json: {e}")))?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<(), SwarError> {
        if self.schema_version != 1 {
            return Err(SwarError::ModelCorrupt(format!(
                "unsupported manifest schema {}",
                self.schema_version
            )));
        }
        if self.hf_revision.len() != 40 || !self.hf_revision.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(SwarError::ModelCorrupt("invalid hf_revision hash".into()));
        }
        for a in &self.artifacts {
            if a.compressed_sha256.len() != 64
                || !a.compressed_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(SwarError::ModelCorrupt(format!(
                    "invalid sha256 for {}",
                    a.id
                )));
            }
            if a.unpacked_filename.contains('/')
                || a.unpacked_filename.contains("..")
                || a.unpacked_filename.is_empty()
            {
                return Err(SwarError::ModelCorrupt(format!(
                    "unsafe unpacked filename for {}",
                    a.id
                )));
            }
            if a.compressed_size == 0 || a.max_unpacked_bytes == 0 {
                return Err(SwarError::ModelCorrupt(format!(
                    "zero size limit for {}",
                    a.id
                )));
            }
        }
        Ok(())
    }

    pub fn vad(&self) -> Option<&ModelArtifact> {
        self.artifacts.iter().find(|a| a.id == "silero_vad")
    }

    pub fn for_language(&self, lang: Language) -> Option<&ModelArtifact> {
        self.artifacts.iter().find(|a| a.language == Some(lang))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_manifest_is_valid() {
        let m = ModelManifest::pinned();
        assert!(m.validate().is_ok());
        assert!(m.vad().is_some());
        assert!(m.for_language(Language::Bn).is_some());
        assert!(m.for_language(Language::En).is_some());
    }

    #[test]
    fn rejects_path_traversal_and_bad_hashes() {
        let mut m = ModelManifest::pinned();
        m.artifacts[0].unpacked_filename = "../evil.onnx".into();
        assert!(m.validate().is_err());

        let mut m2 = ModelManifest::pinned();
        m2.artifacts[1].compressed_sha256 = "not-a-sha256".into();
        assert!(m2.validate().is_err());
    }

    #[test]
    fn malformed_manifest_corpus_never_panics_or_accepts_invalid_schema() {
        let original = serde_json::to_vec(&ModelManifest::pinned()).unwrap();
        let mut seed = 0x7b03_2af1_u32;
        for index in 0..512 {
            let mut data = original.clone();
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let offset = (seed as usize) % data.len();
            data[offset] = (seed >> 8) as u8;
            if index % 3 == 0 {
                data.truncate(offset);
            }
            if let Ok(raw) = std::str::from_utf8(&data) {
                let _ = ModelManifest::from_json_str(raw);
            }
        }
        let mut wrong_schema = ModelManifest::pinned();
        wrong_schema.schema_version = 2;
        assert!(wrong_schema.validate().is_err());
    }
}
