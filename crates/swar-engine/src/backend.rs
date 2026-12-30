use std::path::Path;
use swar_core::{AsrEvent, Language, SwarError};

/// Contract for adding an offline recognizer without changing audio capture,
/// transcript handling, delivery, or the GTK application. A backend owns its
/// model/session implementation and emits Swar's normalized ASR events.
///
/// Backend crates must document model licenses, runtime dependencies, thread
/// safety, memory use, and model file/hash installation before integration.
pub trait AsrBackend: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn supports_language(&self, language: Language) -> bool;
    fn load(&self, model_path: &Path, threads: usize) -> Result<Box<dyn AsrSession>, SwarError>;
}

pub trait AsrSession: Send {
    fn push(&mut self, pcm_16k: &[f32]) -> Result<Vec<AsrEvent>, SwarError>;
    fn finish(&mut self) -> Result<Vec<AsrEvent>, SwarError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ContractBackend;
    impl AsrBackend for ContractBackend {
        fn id(&self) -> &'static str {
            "test-offline"
        }
        fn display_name(&self) -> &'static str {
            "Test offline backend"
        }
        fn supports_language(&self, language: Language) -> bool {
            language == Language::En
        }
        fn load(&self, _: &Path, _: usize) -> Result<Box<dyn AsrSession>, SwarError> {
            Ok(Box::new(ContractSession))
        }
    }
    struct ContractSession;
    impl AsrSession for ContractSession {
        fn push(&mut self, _: &[f32]) -> Result<Vec<AsrEvent>, SwarError> {
            Ok(Vec::new())
        }
        fn finish(&mut self) -> Result<Vec<AsrEvent>, SwarError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn third_party_backend_contract_is_object_safe_and_language_scoped() {
        let backend: Box<dyn AsrBackend> = Box::new(ContractBackend);
        assert_eq!(backend.id(), "test-offline");
        assert!(backend.supports_language(Language::En));
        assert!(!backend.supports_language(Language::Bn));
        assert!(backend.load(Path::new("model"), 1).is_ok());
    }
}
