//! Built-in provider presets for the BYOK (bring your own key) engine.
//!
//! A preset only seeds the provider form: base URL, wire protocol (`kind`),
//! whether an API key is required and a few suggested model ids. Every stored
//! provider keeps its own copy of these values, so editing one never changes
//! the preset.

use serde::{Deserialize, Serialize};

/// The wire protocol one provider speaks.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI Chat Completions (`/chat/completions`), used by most providers.
    OpenaiCompat,
    /// Anthropic Messages API (`/v1/messages`).
    Anthropic,
    /// A local Ollama server, which speaks the OpenAI-compatible API without a key.
    Ollama,
}

impl ProviderKind {
    /// The value stored in `llm_providers.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenaiCompat => "openai_compat",
            Self::Anthropic => "anthropic",
            Self::Ollama => "ollama",
        }
    }

    /// Parses a stored `llm_providers.kind`, defaulting to OpenAI-compatible.
    pub fn from_db(raw: &str) -> Self {
        match raw {
            "anthropic" => Self::Anthropic,
            "ollama" => Self::Ollama,
            _ => Self::OpenaiCompat,
        }
    }

    /// Whether a provider of this kind must carry an API key to be usable.
    pub fn requires_api_key(self) -> bool {
        !matches!(self, Self::Ollama)
    }
}

/// One built-in provider preset offered by the AI Models settings screen.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPreset {
    pub id: &'static str,
    pub display_name: &'static str,
    pub kind: ProviderKind,
    pub base_url: &'static str,
    pub requires_api_key: bool,
    pub models: &'static [&'static str],
}

/// Every preset, in the order the settings screen shows them.
pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "deepseek",
        display_name: "DeepSeek",
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://api.deepseek.com/v1",
        requires_api_key: true,
        models: &["deepseek-chat", "deepseek-reasoner"],
    },
    ProviderPreset {
        id: "dashscope",
        display_name: "通义千问 DashScope",
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        requires_api_key: true,
        models: &["qwen-plus", "qwen-max", "qwen-turbo"],
    },
    ProviderPreset {
        id: "moonshot",
        display_name: "Kimi Moonshot",
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://api.moonshot.cn/v1",
        requires_api_key: true,
        models: &["moonshot-v1-8k", "moonshot-v1-32k"],
    },
    ProviderPreset {
        id: "ark",
        display_name: "火山方舟 / 豆包",
        kind: ProviderKind::OpenaiCompat,
        base_url: "",
        requires_api_key: true,
        models: &[],
    },
    ProviderPreset {
        id: "openai",
        display_name: "OpenAI",
        kind: ProviderKind::OpenaiCompat,
        base_url: "https://api.openai.com/v1",
        requires_api_key: true,
        models: &[],
    },
    ProviderPreset {
        id: "anthropic",
        display_name: "Claude / Anthropic",
        kind: ProviderKind::Anthropic,
        base_url: "https://api.anthropic.com",
        requires_api_key: true,
        models: &[],
    },
    ProviderPreset {
        id: "ollama",
        display_name: "Ollama",
        kind: ProviderKind::Ollama,
        base_url: "http://127.0.0.1:11434/v1",
        requires_api_key: false,
        models: &[],
    },
    ProviderPreset {
        id: "custom",
        display_name: "Custom",
        kind: ProviderKind::OpenaiCompat,
        base_url: "",
        requires_api_key: true,
        models: &[],
    },
];

/// The preset with this id, when it is one of the built-in ones.
pub fn preset(id: &str) -> Option<&'static ProviderPreset> {
    PRESETS.iter().find(|entry| entry.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_cover_every_supported_provider() {
        let ids: Vec<&str> = PRESETS.iter().map(|entry| entry.id).collect();
        assert_eq!(
            ids,
            [
                "deepseek",
                "dashscope",
                "moonshot",
                "ark",
                "openai",
                "anthropic",
                "ollama",
                "custom"
            ]
        );
        assert_eq!(
            preset("deepseek").unwrap().base_url,
            "https://api.deepseek.com/v1"
        );
        assert_eq!(preset("anthropic").unwrap().kind, ProviderKind::Anthropic);
        assert!(!preset("ollama").unwrap().requires_api_key);
        assert!(preset("unknown-provider").is_none());
    }

    #[test]
    fn kinds_round_trip_through_the_database() {
        for kind in [
            ProviderKind::OpenaiCompat,
            ProviderKind::Anthropic,
            ProviderKind::Ollama,
        ] {
            assert_eq!(ProviderKind::from_db(kind.as_str()), kind);
        }
        assert_eq!(
            ProviderKind::from_db("nonsense"),
            ProviderKind::OpenaiCompat
        );
        assert!(!ProviderKind::Ollama.requires_api_key());
        assert!(ProviderKind::Anthropic.requires_api_key());
    }
}
