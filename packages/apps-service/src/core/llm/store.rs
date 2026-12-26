//! Persistence of BYOK providers and engine settings in `apps.db`.
//!
//! The API key of a provider is only ever stored encrypted (`api_key_enc`);
//! `api_key_hint` holds the masked form the settings screen shows. Nothing in
//! this module returns a decrypted key except [`ProviderRecord::api_key`],
//! which the drivers call right before one request.

use crate::core::{
    crypto::{mask_secret, MasterCipher},
    db::DbPool,
    error::ApiError,
    llm::{catalog::ProviderKind, ActiveEngine},
};
use rusqlite::{params, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// The schema of the `llm` app module: one row per provider plus the settings
/// shared by every app that calls a model.
pub const MIGRATION_SQL: &str = "
CREATE TABLE llm_providers (
  id            TEXT PRIMARY KEY,
  kind          TEXT NOT NULL,
  preset_id     TEXT NOT NULL DEFAULT '',
  display_name  TEXT NOT NULL DEFAULT '',
  base_url      TEXT NOT NULL DEFAULT '',
  api_key_enc   TEXT,
  api_key_hint  TEXT NOT NULL DEFAULT '',
  default_model TEXT NOT NULL DEFAULT '',
  models_json   TEXT NOT NULL DEFAULT '[]',
  enabled       INTEGER NOT NULL DEFAULT 1,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);

CREATE TABLE llm_settings (
  key        TEXT PRIMARY KEY,
  value      TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);";

const PROVIDER_COLS: &str = "id, kind, preset_id, display_name, base_url, api_key_enc, \
     api_key_hint, default_model, models_json, enabled, created_at, updated_at";

/// One configured provider as stored, with its key still encrypted.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRecord {
    pub id: String,
    pub kind: ProviderKind,
    pub preset_id: String,
    pub display_name: String,
    pub base_url: String,
    /// The `v1:<nonce>:<ciphertext>` envelope, or `None` for a keyless provider.
    pub api_key_enc: Option<String>,
    pub api_key_hint: String,
    pub default_model: String,
    pub models: Vec<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ProviderRecord {
    /// Decrypts the stored API key, if the provider has one.
    pub fn api_key(&self, cipher: &MasterCipher) -> Result<Option<String>, ApiError> {
        match self.api_key_enc.as_deref() {
            Some(encoded) if !encoded.is_empty() => cipher.decrypt(encoded).map(Some),
            _ => Ok(None),
        }
    }

    /// Whether this provider can serve a request as it is configured.
    pub fn is_usable(&self) -> bool {
        self.enabled
            && !self.base_url.trim().is_empty()
            && (!self.default_model.trim().is_empty() || !self.models.is_empty())
    }

    /// The model a request uses when it names none: the default, else the first.
    pub fn preferred_model(&self) -> Option<&str> {
        let default = self.default_model.trim();
        if !default.is_empty() {
            return Some(default);
        }
        self.models.first().map(String::as_str)
    }
}

/// The fields a caller may set when creating a provider.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewProvider {
    pub preset_id: Option<String>,
    pub kind: Option<ProviderKind>,
    pub display_name: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub default_model: Option<String>,
    pub models: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

/// The fields a caller may change on an existing provider. `None` keeps the
/// stored value; an empty `api_key` removes the stored key.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPatch {
    pub kind: Option<ProviderKind>,
    pub display_name: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub default_model: Option<String>,
    pub models: Option<Value>,
    pub enabled: Option<bool>,
}

/// The engine settings shared by every app that calls a model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LlmSettings {
    pub active_engine: Option<ActiveEngine>,
    pub default_provider_id: Option<String>,
    pub default_model: Option<String>,
    pub report_provider_id: Option<String>,
    pub report_model: Option<String>,
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn map_provider(row: &Row<'_>) -> rusqlite::Result<ProviderRecord> {
    let kind_raw: String = row.get(1)?;
    let models_raw: String = row.get(8)?;
    let models: Vec<String> = serde_json::from_str(&models_raw).unwrap_or_default();
    Ok(ProviderRecord {
        id: row.get(0)?,
        kind: ProviderKind::from_db(&kind_raw),
        preset_id: row.get(2)?,
        display_name: row.get(3)?,
        base_url: row.get(4)?,
        api_key_enc: row.get(5)?,
        api_key_hint: row.get(6)?,
        default_model: row.get(7)?,
        models,
        enabled: row.get::<_, i64>(9)? != 0,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

/// Every configured provider, oldest first.
pub async fn list_providers(db: &DbPool) -> Result<Vec<ProviderRecord>, ApiError> {
    db.run(|conn| {
        let sql =
            format!("SELECT {PROVIDER_COLS} FROM llm_providers ORDER BY created_at ASC, id ASC");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], map_provider)?;
        let mut providers = Vec::new();
        for row in rows {
            providers.push(row?);
        }
        Ok(providers)
    })
    .await
}

/// One provider by id, or `None` when it does not exist.
pub async fn get_provider(db: &DbPool, id: String) -> Result<Option<ProviderRecord>, ApiError> {
    db.run(move |conn| {
        let sql = format!("SELECT {PROVIDER_COLS} FROM llm_providers WHERE id = ?1");
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query_map(params![id], map_provider)?;
        match rows.next() {
            Some(row) => Ok(Some(row?)),
            None => Ok(None),
        }
    })
    .await
}

/// Stores one new provider, encrypting its key with `cipher`.
pub async fn create_provider(
    db: &DbPool,
    cipher: &MasterCipher,
    input: NewProvider,
) -> Result<ProviderRecord, ApiError> {
    let now = now_millis();
    let key = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    let record = ProviderRecord {
        id: Uuid::new_v4().to_string(),
        kind: input.kind.unwrap_or(ProviderKind::OpenaiCompat),
        preset_id: input.preset_id.unwrap_or_default().trim().to_string(),
        display_name: input.display_name.unwrap_or_default().trim().to_string(),
        base_url: input.base_url.unwrap_or_default().trim().to_string(),
        api_key_enc: match key {
            Some(key) => Some(cipher.encrypt(key)?),
            None => None,
        },
        api_key_hint: key.map(mask_secret).unwrap_or_default(),
        default_model: input.default_model.unwrap_or_default().trim().to_string(),
        models: input.models.unwrap_or_default(),
        enabled: input.enabled.unwrap_or(true),
        created_at: now,
        updated_at: now,
    };
    let stored = record.clone();
    db.run(move |conn| {
        conn.execute(
            "INSERT INTO llm_providers \
             (id, kind, preset_id, display_name, base_url, api_key_enc, api_key_hint, \
              default_model, models_json, enabled, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                stored.id,
                stored.kind.as_str(),
                stored.preset_id,
                stored.display_name,
                stored.base_url,
                stored.api_key_enc,
                stored.api_key_hint,
                stored.default_model,
                serde_json::to_string(&stored.models).unwrap_or_else(|_| "[]".to_string()),
                i64::from(stored.enabled),
                stored.created_at,
                stored.updated_at,
            ],
        )?;
        Ok(record)
    })
    .await
}

/// Applies `patch` to one provider, returning the updated record.
pub async fn update_provider(
    db: &DbPool,
    cipher: &MasterCipher,
    id: String,
    patch: ProviderPatch,
) -> Result<Option<ProviderRecord>, ApiError> {
    let Some(mut record) = get_provider(db, id.clone()).await? else {
        return Ok(None);
    };
    if let Some(kind) = patch.kind {
        record.kind = kind;
    }
    if let Some(name) = patch.display_name {
        record.display_name = name.trim().to_string();
    }
    if let Some(base_url) = patch.base_url {
        record.base_url = base_url.trim().to_string();
    }
    if let Some(model) = patch.default_model {
        record.default_model = model.trim().to_string();
    }
    if let Some(models) = patch.models.as_ref() {
        record.models = parse_models(Some(models));
    }
    if let Some(enabled) = patch.enabled {
        record.enabled = enabled;
    }
    if let Some(key) = patch.api_key {
        let key = key.trim();
        if key.is_empty() {
            record.api_key_enc = None;
            record.api_key_hint = String::new();
        } else {
            record.api_key_enc = Some(cipher.encrypt(key)?);
            record.api_key_hint = mask_secret(key);
        }
    }
    record.updated_at = now_millis();
    let stored = record.clone();
    db.run(move |conn| {
        conn.execute(
            "UPDATE llm_providers \
             SET kind = ?1, display_name = ?2, base_url = ?3, api_key_enc = ?4, api_key_hint = ?5, \
                 default_model = ?6, models_json = ?7, enabled = ?8, updated_at = ?9 \
             WHERE id = ?10",
            params![
                stored.kind.as_str(),
                stored.display_name,
                stored.base_url,
                stored.api_key_enc,
                stored.api_key_hint,
                stored.default_model,
                serde_json::to_string(&stored.models).unwrap_or_else(|_| "[]".to_string()),
                i64::from(stored.enabled),
                stored.updated_at,
                stored.id,
            ],
        )?;
        Ok(Some(record))
    })
    .await
}

/// Deletes one provider and the settings that point at it.
pub async fn delete_provider(db: &DbPool, id: String) -> Result<bool, ApiError> {
    db.run(move |conn| {
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM llm_providers WHERE id = ?1", params![id])?;
        let deleted = tx.changes() > 0;
        for key in ["default_provider_id", "report_provider_id"] {
            tx.execute(
                "DELETE FROM llm_settings WHERE key = ?1 AND value = ?2",
                params![key, id],
            )?;
        }
        tx.commit()?;
        Ok(deleted)
    })
    .await
}

/// The stored engine settings, with every key that was never written unset.
pub async fn load_settings(db: &DbPool) -> Result<LlmSettings, ApiError> {
    db.run(|conn| {
        let mut settings = LlmSettings::default();
        let mut stmt = conn.prepare("SELECT key, value FROM llm_settings")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, value) = row?;
            let value = value.trim().to_string();
            if value.is_empty() {
                continue;
            }
            match key.as_str() {
                "active_engine" => {
                    settings.active_engine = match value.as_str() {
                        "byok" => Some(ActiveEngine::Byok),
                        "dsh" => Some(ActiveEngine::Dsh),
                        _ => None,
                    }
                }
                "default_provider_id" => settings.default_provider_id = Some(value),
                "default_model" => settings.default_model = Some(value),
                "report_provider_id" => settings.report_provider_id = Some(value),
                "report_model" => settings.report_model = Some(value),
                _ => {}
            }
        }
        Ok(settings)
    })
    .await
}

/// The settings keys to write, as `(key, value)` pairs; `None` deletes a key.
fn settings_entries(settings: &LlmSettings) -> [(&'static str, Option<String>); 5] {
    [
        (
            "active_engine",
            settings.active_engine.map(|engine| match engine {
                ActiveEngine::Byok => "byok".to_string(),
                ActiveEngine::Dsh => "dsh".to_string(),
            }),
        ),
        ("default_provider_id", settings.default_provider_id.clone()),
        ("default_model", settings.default_model.clone()),
        ("report_provider_id", settings.report_provider_id.clone()),
        ("report_model", settings.report_model.clone()),
    ]
}

/// Writes every setting, deleting the keys whose value is unset.
pub async fn save_settings(db: &DbPool, settings: LlmSettings) -> Result<(), ApiError> {
    let now = now_millis();
    let entries = settings_entries(&settings);
    db.run(move |conn| {
        let tx = conn.transaction()?;
        for (key, value) in entries {
            match value {
                Some(value) => {
                    tx.execute(
                        "INSERT INTO llm_settings (key, value, updated_at) VALUES (?1, ?2, ?3) \
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                        params![key, value, now],
                    )?;
                }
                None => {
                    tx.execute("DELETE FROM llm_settings WHERE key = ?1", params![key])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    })
    .await
}

/// Whether the `llm` module has been migrated in this database. Module tests
/// that mount only the assistant or the report keep their legacy DSH path.
pub async fn tables_exist(db: &DbPool) -> Result<bool, ApiError> {
    db.run(|conn| {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'llm_settings')",
            [],
            |row| row.get(0),
        )?;
        Ok(exists)
    })
    .await
}

/// The settings as the API returns them: the stored values plus the engine
/// the service would actually use, so a client never has to repeat the rules.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_engine: Option<ActiveEngine>,
    pub effective_engine: ActiveEngine,
    pub availability: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_model: Option<String>,
}

/// The provider the settings screen may show, without any secret.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderView {
    pub id: String,
    pub kind: ProviderKind,
    pub preset_id: String,
    pub display_name: String,
    pub base_url: String,
    pub has_api_key: bool,
    pub api_key_hint: String,
    pub default_model: String,
    pub models: Vec<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<&ProviderRecord> for ProviderView {
    fn from(record: &ProviderRecord) -> Self {
        Self {
            id: record.id.clone(),
            kind: record.kind,
            preset_id: record.preset_id.clone(),
            display_name: record.display_name.clone(),
            base_url: record.base_url.clone(),
            has_api_key: record
                .api_key_enc
                .as_deref()
                .is_some_and(|key| !key.is_empty()),
            api_key_hint: record.api_key_hint.clone(),
            default_model: record.default_model.clone(),
            models: record.models.clone(),
            enabled: record.enabled,
            created_at: record.created_at,
            updated_at: record.updated_at,
        }
    }
}

/// The masked hint for a key the caller is about to store.
pub fn key_hint(key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        String::new()
    } else {
        mask_secret(key)
    }
}

/// Reads a `models` list that may arrive as a JSON array or a comma-separated
/// string, dropping blanks and duplicates.
pub fn parse_models(value: Option<&Value>) -> Vec<String> {
    let mut models = Vec::new();
    let mut push = |raw: &str| {
        let model = raw.trim();
        if !model.is_empty() && !models.iter().any(|existing| existing == model) {
            models.push(model.to_string());
        }
    };
    match value {
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(model) = item.as_str() {
                    push(model);
                }
            }
        }
        Some(Value::String(text)) => text.split(',').for_each(&mut push),
        _ => {}
    }
    models
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::crypto::MasterCipher;

    fn cipher() -> MasterCipher {
        MasterCipher::from_hex(&"a1".repeat(32)).unwrap()
    }

    async fn db() -> DbPool {
        let db = DbPool::open_in_memory().unwrap();
        db.apply_migrations(
            "llm",
            &[crate::core::app::Migration {
                version: 1,
                sql: MIGRATION_SQL,
            }],
        )
        .unwrap();
        db
    }

    #[tokio::test]
    async fn providers_round_trip_with_an_encrypted_key() {
        let db = db().await;
        let cipher = cipher();
        let created = create_provider(
            &db,
            &cipher,
            NewProvider {
                preset_id: Some("deepseek".to_string()),
                kind: Some(ProviderKind::OpenaiCompat),
                display_name: Some("DeepSeek".to_string()),
                base_url: Some("https://api.deepseek.com/v1".to_string()),
                api_key: Some("sk-secret-1234567890".to_string()),
                default_model: Some("deepseek-chat".to_string()),
                models: Some(vec!["deepseek-chat".to_string()]),
                enabled: None,
            },
        )
        .await
        .unwrap();

        let stored = get_provider(&db, created.id.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.api_key_hint, key_hint("sk-secret-1234567890"));
        assert!(!stored.api_key_hint.contains("1234567890"));
        assert!(stored.api_key_enc.as_deref().unwrap().starts_with("v1:"));
        assert!(!stored.api_key_enc.as_deref().unwrap().contains("sk-secret"));
        assert_eq!(
            stored.api_key(&cipher).unwrap().as_deref(),
            Some("sk-secret-1234567890")
        );
        assert!(stored.is_usable());
        assert_eq!(stored.preferred_model(), Some("deepseek-chat"));

        let view = ProviderView::from(&stored);
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["hasApiKey"], true);
        assert!(json.get("apiKey").is_none());
        assert!(!json.to_string().contains("sk-secret"));

        let patched = update_provider(
            &db,
            &cipher,
            created.id.clone(),
            ProviderPatch {
                default_model: Some("deepseek-reasoner".to_string()),
                ..ProviderPatch::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(patched.default_model, "deepseek-reasoner");
        assert_eq!(patched.api_key_enc, stored.api_key_enc);

        let cleared = update_provider(
            &db,
            &cipher,
            created.id.clone(),
            ProviderPatch {
                api_key: Some("  ".to_string()),
                ..ProviderPatch::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert!(cleared.api_key_enc.is_none());
        assert!(cleared.api_key_hint.is_empty());

        assert!(delete_provider(&db, created.id.clone()).await.unwrap());
        assert!(get_provider(&db, created.id).await.unwrap().is_none());
        assert!(!delete_provider(&db, "missing".to_string()).await.unwrap());
    }

    #[tokio::test]
    async fn settings_round_trip_and_clear() {
        let db = db().await;
        assert_eq!(load_settings(&db).await.unwrap(), LlmSettings::default());

        save_settings(
            &db,
            LlmSettings {
                active_engine: Some(ActiveEngine::Dsh),
                default_provider_id: Some("p1".to_string()),
                default_model: Some("m1".to_string()),
                report_provider_id: None,
                report_model: None,
            },
        )
        .await
        .unwrap();
        let loaded = load_settings(&db).await.unwrap();
        assert_eq!(loaded.active_engine, Some(ActiveEngine::Dsh));
        assert_eq!(loaded.default_provider_id.as_deref(), Some("p1"));
        assert_eq!(loaded.report_model, None);

        save_settings(&db, LlmSettings::default()).await.unwrap();
        assert_eq!(load_settings(&db).await.unwrap(), LlmSettings::default());
    }

    #[tokio::test]
    async fn deleting_a_provider_drops_the_settings_pointing_at_it() {
        let db = db().await;
        let cipher = cipher();
        let created = create_provider(
            &db,
            &cipher,
            NewProvider {
                display_name: Some("Local".to_string()),
                base_url: Some("http://127.0.0.1:11434/v1".to_string()),
                default_model: Some("qwen".to_string()),
                ..NewProvider::default()
            },
        )
        .await
        .unwrap();
        save_settings(
            &db,
            LlmSettings {
                default_provider_id: Some(created.id.clone()),
                report_provider_id: Some(created.id.clone()),
                ..LlmSettings::default()
            },
        )
        .await
        .unwrap();
        delete_provider(&db, created.id.clone()).await.unwrap();
        let settings = load_settings(&db).await.unwrap();
        assert_eq!(settings.default_provider_id, None);
        assert_eq!(settings.report_provider_id, None);
    }

    #[test]
    fn models_parse_from_arrays_and_strings() {
        let array = serde_json::json!(["a", " a ", "", "b"]);
        assert_eq!(parse_models(Some(&array)), vec!["a", "b"]);
        let text = serde_json::json!("x, y ,,x");
        assert_eq!(parse_models(Some(&text)), vec!["x", "y"]);
        assert!(parse_models(None).is_empty());
    }

    #[test]
    fn unusable_providers_are_recognized() {
        let mut record = ProviderRecord {
            id: "p".to_string(),
            kind: ProviderKind::OpenaiCompat,
            preset_id: String::new(),
            display_name: "P".to_string(),
            base_url: "https://example.test/v1".to_string(),
            api_key_enc: None,
            api_key_hint: String::new(),
            default_model: String::new(),
            models: vec!["m".to_string()],
            enabled: true,
            created_at: 0,
            updated_at: 0,
        };
        assert!(record.is_usable());
        assert_eq!(record.preferred_model(), Some("m"));
        record.enabled = false;
        assert!(!record.is_usable());
        record.enabled = true;
        record.base_url = " ".to_string();
        assert!(!record.is_usable());
    }
}
