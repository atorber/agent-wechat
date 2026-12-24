use crate::core::secure_fs;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const PERMISSION_PRESET_PATCH: &str = r#"
- id: permission
  name: "@deepseek-ai/dsh-permission-presets"
  config:
    defaultPreset: workspace-write
"#;

const ALLOWED_LLM_PLUGINS: &[&str] = &[
    "@deepseek-ai/dsh-llm-pi-ai",
    "@deepseek-ai/dsh-llm-pi-ai/provider",
    "@deepseek-ai/dsh-llm-deepseek-api-key",
    "@deepseek-ai/dsh-llm-deepseek",
];

/// How long an approval or question may wait for the user before the service
/// gives up on it and tells DSH the user did not answer.
pub const USER_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// The environment the runtime resolver reads, captured once when the options
/// are built so that a request never reads the process environment.
#[derive(Clone, Debug, Default)]
pub struct RuntimeEnv {
    pub dsh_home: Option<OsString>,
    pub home: Option<OsString>,
    pub path: Option<OsString>,
    pub dsh_bin: Option<OsString>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

impl RuntimeEnv {
    /// The current process environment.
    pub fn from_process() -> Self {
        Self {
            dsh_home: env::var_os("DSH_HOME"),
            home: env::var_os("HOME").or_else(|| env::var_os("USERPROFILE")),
            path: env::var_os("PATH"),
            dsh_bin: env::var_os("APPS_DSH_BIN"),
            provider: env::var("APPS_DSH_PROVIDER").ok(),
            model: env::var("APPS_DSH_MODEL").ok(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct AssistantRuntimeOptions {
    pub dsh_bin: Option<PathBuf>,
    pub dsh_home: Option<PathBuf>,
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    /// The environment the resolver reads, snapshotted at construction.
    pub env: RuntimeEnv,
    /// How long an approval or question waits for the user.
    pub user_response_timeout: Duration,
}

impl Default for AssistantRuntimeOptions {
    fn default() -> Self {
        Self {
            dsh_bin: None,
            dsh_home: None,
            default_provider: None,
            default_model: None,
            env: RuntimeEnv::from_process(),
            user_response_timeout: USER_RESPONSE_TIMEOUT,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub models: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ExtractedDshCatalog {
    pub patch_yaml: String,
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    pub providers: Vec<ProviderCatalogEntry>,
}

#[derive(Clone, Debug)]
pub struct ResolvedRuntimeConfig {
    pub dsh_bin: Option<PathBuf>,
    pub dsh_home: PathBuf,
    pub workspace_dir: PathBuf,
    pub patch_path: PathBuf,
    pub provider: String,
    pub model: String,
    pub providers: Vec<ProviderCatalogEntry>,
}

pub fn resolve_dsh_home(options: &AssistantRuntimeOptions) -> PathBuf {
    if let Some(ref home) = options.dsh_home {
        return home.clone();
    }
    if let Some(env_home) = options.env.dsh_home.as_ref().filter(|v| !v.is_empty()) {
        return PathBuf::from(env_home);
    }
    if let Some(home) = options.env.home.as_ref() {
        return PathBuf::from(home).join(".dsh");
    }
    PathBuf::from(".dsh")
}

pub fn discover_dsh_binary(
    saved_path: Option<&str>,
    options: &AssistantRuntimeOptions,
) -> Option<PathBuf> {
    if let Some(raw) = saved_path.map(str::trim).filter(|s| !s.is_empty()) {
        let path = PathBuf::from(raw);
        if is_executable_file(&path) {
            return Some(path);
        }
        return None;
    }
    if let Some(ref bin) = options.dsh_bin {
        if is_executable_file(bin) {
            return Some(bin.clone());
        }
        return None;
    }
    if let Some(env_bin) = options.env.dsh_bin.as_ref().filter(|v| !v.is_empty()) {
        let path = PathBuf::from(env_bin);
        if is_executable_file(&path) {
            return Some(path);
        }
    }
    if let Some(found) = find_in_path("dsh", options.env.path.as_ref()) {
        return Some(found);
    }
    find_in_common_locations(options.env.home.as_ref())
}

fn find_in_path(name: &str, path_var: Option<&OsString>) -> Option<PathBuf> {
    let path_var = path_var?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(windows)]
        {
            for ext in ["cmd", "exe", "bat"] {
                let win_candidate = dir.join(format!("{name}.{ext}"));
                if is_executable_file(&win_candidate) {
                    return Some(win_candidate);
                }
            }
        }
    }
    None
}

fn find_in_common_locations(home: Option<&OsString>) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = home.map(PathBuf::from) {
        let nvm_dir = home.join(".nvm/versions/node");
        if let Ok(entries) = fs::read_dir(nvm_dir) {
            let mut nvm_bins: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path().join("bin/dsh"))
                .collect();
            nvm_bins.sort_by(|a, b| b.cmp(a));
            candidates.extend(nvm_bins);
        }
        candidates.push(home.join(".volta/bin/dsh"));
        candidates.push(home.join(".local/bin/dsh"));
        candidates.push(home.join(".npm-global/bin/dsh"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/dsh"));
    candidates.push(PathBuf::from("/usr/local/bin/dsh"));
    candidates.into_iter().find(|p| is_executable_file(p))
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1].to_string();
    }
    trimmed.to_string()
}

fn strip_inline_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => {
                if idx == 0 || line.as_bytes()[idx - 1].is_ascii_whitespace() {
                    return &line[..idx];
                }
            }
            _ => {}
        }
    }
    line
}

fn split_top_level_yaml_items(content: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    for line in content.lines() {
        if line.starts_with("- ") {
            if !current.is_empty() {
                items.push(std::mem::take(&mut current));
            }
            current.push_str(line);
            current.push('\n');
        } else if !current.is_empty() {
            current.push_str(line);
            current.push('\n');
        }
    }
    if !current.is_empty() {
        items.push(current);
    }
    items
}

fn block_field(block: &str, key: &str) -> Option<String> {
    let prefix = format!("  {key}:");
    for line in block.lines().skip(1) {
        if let Some(rest) = line.strip_prefix(&prefix) {
            let cleaned = strip_inline_yaml_comment(rest).trim();
            if !cleaned.is_empty() {
                return Some(unquote_yaml_scalar(cleaned));
            }
        }
    }
    None
}

fn block_config_field(block: &str, key: &str) -> Option<String> {
    let prefix = format!("    {key}:");
    for line in block.lines().skip(1) {
        if let Some(rest) = line.strip_prefix(&prefix) {
            let cleaned = strip_inline_yaml_comment(rest).trim();
            if !cleaned.is_empty() {
                return Some(unquote_yaml_scalar(cleaned));
            }
        }
    }
    None
}

fn parse_pi_ai_providers(block: &str) -> Vec<ProviderCatalogEntry> {
    let mut providers: Vec<ProviderCatalogEntry> = Vec::new();
    let mut in_providers = false;
    let mut current: Option<ProviderCatalogEntry> = None;
    let mut in_models = false;

    for raw_line in block.lines() {
        let line = strip_inline_yaml_comment(raw_line).trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.bytes().take_while(|b| *b == b' ').count();
        let trimmed = line.trim();

        if !in_providers {
            if indent == 4 && trimmed == "providers:" {
                in_providers = true;
            }
            continue;
        }
        if indent <= 4 {
            break;
        }
        if indent == 6 && trimmed.ends_with(':') {
            if let Some(done) = current.take() {
                providers.push(done);
            }
            let id = unquote_yaml_scalar(trimmed.trim_end_matches(':'));
            in_models = false;
            current = Some(ProviderCatalogEntry {
                display_name: id.clone(),
                id,
                models: Vec::new(),
            });
            continue;
        }
        let Some(ref mut entry) = current else {
            continue;
        };
        if indent == 8 {
            if let Some(rest) = trimmed.strip_prefix("displayName:") {
                let name = unquote_yaml_scalar(rest);
                if !name.is_empty() {
                    entry.display_name = name;
                }
                in_models = false;
            } else {
                in_models = trimmed == "models:";
            }
        } else if in_models && indent == 10 {
            if let Some(rest) = trimmed.strip_prefix("- id:") {
                let model_id = unquote_yaml_scalar(rest);
                if !model_id.is_empty() && !entry.models.contains(&model_id) {
                    entry.models.push(model_id);
                }
            }
        }
    }
    if let Some(done) = current.take() {
        providers.push(done);
    }
    providers
}

fn parse_pi_ai_single_provider(block: &str) -> Option<ProviderCatalogEntry> {
    let provider_id = block_config_field(block, "provider")?;
    let display_name =
        block_config_field(block, "displayName").unwrap_or_else(|| provider_id.clone());
    let mut models = Vec::new();
    let mut in_models = false;
    for raw_line in block.lines() {
        let line = strip_inline_yaml_comment(raw_line).trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.bytes().take_while(|b| *b == b' ').count();
        let trimmed = line.trim();
        if indent == 4 && trimmed == "models:" {
            in_models = true;
            continue;
        }
        if in_models && indent <= 4 {
            in_models = false;
        }
        if in_models && indent == 6 {
            if let Some(rest) = trimmed.strip_prefix("- id:") {
                let model_id = unquote_yaml_scalar(rest);
                if !model_id.is_empty() && !models.contains(&model_id) {
                    models.push(model_id);
                }
            }
        }
    }
    Some(ProviderCatalogEntry {
        id: provider_id,
        display_name,
        models,
    })
}

pub fn parse_cordis_patch_yaml(content: &str) -> ExtractedDshCatalog {
    let mut kept_blocks = Vec::new();
    let mut default_provider = None;
    let mut default_model = None;
    let mut providers: Vec<ProviderCatalogEntry> = Vec::new();
    let mut seen_providers = HashSet::new();

    for block in split_top_level_yaml_items(content) {
        let name = block_field(&block, "name");
        let disabled = block_field(&block, "disabled").as_deref() == Some("true");
        if name.as_deref() == Some("@deepseek-ai/dsh-agent-default-model") && !disabled {
            default_provider = block_config_field(&block, "provider");
            default_model = block_config_field(&block, "model");
            continue;
        }
        if disabled {
            continue;
        }
        let Some(plugin_name) = name else {
            continue;
        };
        if !ALLOWED_LLM_PLUGINS.contains(&plugin_name.as_str()) {
            continue;
        }
        if plugin_name == "@deepseek-ai/dsh-llm-pi-ai" {
            for entry in parse_pi_ai_providers(&block) {
                if seen_providers.insert(entry.id.clone()) {
                    providers.push(entry);
                }
            }
        } else if plugin_name == "@deepseek-ai/dsh-llm-pi-ai/provider" {
            if let Some(entry) = parse_pi_ai_single_provider(&block) {
                if seen_providers.insert(entry.id.clone()) {
                    providers.push(entry);
                }
            }
        }
        kept_blocks.push(block);
    }

    if seen_providers.insert("deepseek-official".to_string()) {
        providers.push(ProviderCatalogEntry {
            id: "deepseek-official".to_string(),
            display_name: "DeepSeek Official".to_string(),
            models: vec!["deepseek-chat".to_string(), "deepseek-reasoner".to_string()],
        });
    }

    let mut patch_yaml = String::from("# Generated by apps-service for DSH SDK profile\n");
    for block in kept_blocks {
        patch_yaml.push_str(&block);
    }
    patch_yaml.push_str(PERMISSION_PRESET_PATCH);

    ExtractedDshCatalog {
        patch_yaml,
        default_provider,
        default_model,
        providers,
    }
}

pub fn extract_cordis_llm_patch(
    dsh_home: &Path,
    out_patch_path: &Path,
) -> Result<ExtractedDshCatalog> {
    let source = ["web", "desktop", "sdk"]
        .iter()
        .map(|profile| {
            dsh_home
                .join("profiles")
                .join(profile)
                .join("cordis.patch.yml")
        })
        .find(|path| path.is_file());

    let content = match source {
        Some(path) => fs::read_to_string(&path)
            .with_context(|| format!("read DSH profile patch {}", path.display()))?,
        None => String::new(),
    };

    let catalog = parse_cordis_patch_yaml(&content);
    if let Some(parent) = out_patch_path.parent() {
        secure_fs::create_dir_owner_only(parent)
            .with_context(|| format!("create assistant config directory {}", parent.display()))?;
    }
    secure_fs::write_owner_only(out_patch_path, &catalog.patch_yaml)
        .with_context(|| format!("write assistant DSH patch {}", out_patch_path.display()))?;
    Ok(catalog)
}

pub fn select_default_route(
    catalog: &ExtractedDshCatalog,
    options: &AssistantRuntimeOptions,
    saved_provider: Option<&str>,
    saved_model: Option<&str>,
) -> (String, String) {
    let sp = saved_provider.map(str::trim).filter(|s| !s.is_empty());
    let sm = saved_model.map(str::trim).filter(|s| !s.is_empty());
    if let (Some(p), Some(m)) = (sp, sm) {
        return (p.to_string(), m.to_string());
    }

    let op = options
        .default_provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let om = options
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(p), Some(m)) = (op, om) {
        return (p.to_string(), m.to_string());
    }

    let env_p = options.env.provider.as_deref();
    let env_m = options.env.model.as_deref();
    if let (Some(p), Some(m)) = (
        env_p.map(str::trim).filter(|s| !s.is_empty()),
        env_m.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        return (p.to_string(), m.to_string());
    }

    if let (Some(p), Some(m)) = (
        catalog.default_provider.as_deref(),
        catalog.default_model.as_deref(),
    ) {
        let supported =
            p == "deepseek-official" || catalog.providers.iter().any(|entry| entry.id == p);
        if supported {
            return (p.to_string(), m.to_string());
        }
    }

    let non_fallback: Vec<&ProviderCatalogEntry> = catalog
        .providers
        .iter()
        .filter(|entry| entry.id != "deepseek-official" && !entry.models.is_empty())
        .collect();
    let preferred_provider = non_fallback
        .iter()
        .find(|entry| entry.id == "qianfan-2")
        .or_else(|| non_fallback.iter().find(|entry| entry.id == "qianfan"))
        .or_else(|| non_fallback.first())
        .copied();

    if let Some(entry) = preferred_provider {
        let preferred_model = entry
            .models
            .iter()
            .find(|m| m.as_str() == "deepseek-v4.1-flash-1214")
            .or_else(|| entry.models.iter().find(|m| m.contains("deepseek")))
            .or_else(|| entry.models.first());
        if let Some(model) = preferred_model {
            return (entry.id.clone(), model.clone());
        }
    }

    ("deepseek-official".to_string(), "deepseek-chat".to_string())
}

pub fn resolve_runtime_config(
    data_dir: &Path,
    options: &AssistantRuntimeOptions,
    saved_dsh_path: Option<&str>,
    saved_provider: Option<&str>,
    saved_model: Option<&str>,
) -> Result<ResolvedRuntimeConfig> {
    // DSH runs with the assistant workspace as its working directory, so every path
    // handed to it must be absolute: a relative `--data-dir`, `DSH_HOME` or `dshPath`
    // would otherwise be resolved a second time against the workspace and point at a
    // file that does not exist.
    let assistant_dir = absolute(&data_dir.join("assistant"))?;
    let workspace_dir = assistant_dir.join("workspace");
    let patch_path = assistant_dir.join("dsh-llm.patch.yml");
    secure_fs::create_dir_owner_only(&workspace_dir)
        .with_context(|| format!("create assistant workspace {}", workspace_dir.display()))?;

    let dsh_home = absolute(&resolve_dsh_home(options))?;
    let catalog = extract_cordis_llm_patch(&dsh_home, &patch_path)?;
    let (provider, model) = select_default_route(&catalog, options, saved_provider, saved_model);
    let dsh_bin = discover_dsh_binary(saved_dsh_path, options)
        .map(|path| absolute(&path))
        .transpose()?;

    Ok(ResolvedRuntimeConfig {
        dsh_bin,
        dsh_home,
        workspace_dir,
        patch_path,
        provider,
        model,
        providers: catalog.providers,
    })
}

/// Makes `path` absolute against the service's working directory, dropping redundant
/// `.` components without resolving symlinks or `..`.
fn absolute(path: &Path) -> Result<PathBuf> {
    std::path::absolute(path)
        .with_context(|| format!("resolve absolute path for {}", path.display()))
}

/// Resolve the runtime configuration off the async runtime. The resolver reads
/// the DSH profile, writes the generated patch and looks for the `dsh` binary,
/// all of which block, so a handler must not run it inline.
pub async fn resolve_runtime_config_async(
    data_dir: PathBuf,
    options: AssistantRuntimeOptions,
    saved_dsh_path: Option<String>,
    saved_provider: Option<String>,
    saved_model: Option<String>,
) -> Result<ResolvedRuntimeConfig> {
    tokio::task::spawn_blocking(move || {
        resolve_runtime_config(
            &data_dir,
            &options,
            saved_dsh_path.as_deref(),
            saved_provider.as_deref(),
            saved_model.as_deref(),
        )
    })
    .await
    .context("resolve the DSH runtime configuration")?
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn relative_paths_become_absolute_without_dot_components() {
        let resolved = absolute(Path::new("./data/assistant")).unwrap();
        assert!(resolved.is_absolute());
        assert!(resolved.ends_with("data/assistant"));
        assert!(!resolved.to_string_lossy().contains("/./"));
    }

    #[test]
    fn absolute_paths_are_unchanged() {
        let path = if cfg!(windows) {
            r"C:\data\assistant"
        } else {
            "/data/assistant"
        };
        assert_eq!(absolute(Path::new(path)).unwrap(), PathBuf::from(path));
    }

    #[test]
    fn relative_data_dir_yields_absolute_runtime_paths() {
        let unique = format!(
            "target/assistant-relative-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let data_dir = PathBuf::from(&unique).join("data");
        let dsh_home = data_dir.join("dsh-home");
        fs::create_dir_all(&dsh_home).unwrap();
        let options = AssistantRuntimeOptions {
            dsh_bin: None,
            dsh_home: Some(dsh_home),
            default_provider: None,
            default_model: None,
            ..AssistantRuntimeOptions::default()
        };

        let cfg = resolve_runtime_config(&data_dir, &options, None, None, None).unwrap();

        assert!(cfg.dsh_home.is_absolute());
        assert!(cfg.workspace_dir.is_absolute());
        assert!(cfg.patch_path.is_absolute());
        assert!(cfg.patch_path.is_file());
        assert_eq!(
            cfg.workspace_dir,
            cfg.patch_path.parent().unwrap().join("workspace")
        );
        fs::remove_dir_all(PathBuf::from(&unique)).unwrap();
    }
}
