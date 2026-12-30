use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Bn,
    En,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::Bn, Language::En];

    pub const fn code(self) -> &'static str {
        match self {
            Language::Bn => "bn",
            Language::En => "en",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Language::Bn => "বাংলা",
            Language::En => "English",
        }
    }

    pub const fn english_name(self) -> &'static str {
        match self {
            Language::Bn => "Bangla",
            Language::En => "English",
        }
    }

    pub const fn model_filename(self) -> &'static str {
        match self {
            Language::Bn => "bn.tzf",
            Language::En => "en-ru-uk.tzf",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Language::Bn => Language::En,
            Language::En => Language::Bn,
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Language {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "bn" | "bangla" | "bengali" | "বাংলা" => Ok(Language::Bn),
            "en" | "english" => Ok(Language::En),
            other => Err(format!(
                "unsupported language '{other}' (expected 'bn' or 'en')"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_language_codes() {
        assert_eq!("bn".parse::<Language>(), Ok(Language::Bn));
        assert_eq!("BN".parse::<Language>(), Ok(Language::Bn));
        assert_eq!("bangla".parse::<Language>(), Ok(Language::Bn));
        assert_eq!("en".parse::<Language>(), Ok(Language::En));
        assert!("fr".parse::<Language>().is_err());
    }
}
