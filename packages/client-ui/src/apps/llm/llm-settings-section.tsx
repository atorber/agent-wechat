import { useCallback, useEffect, useMemo, useState } from "react";
import { BrainCircuit, Plus, RefreshCw } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { AppsClient } from "../client.ts";
import { createLlmClient, type LlmProvider, type LlmProviderKind, type LlmProviderPreset, type LlmSettings, type LlmSettingsPatch } from "./llm-client.ts";
import { LlmAdvancedSection } from "./llm-advanced-section.tsx";
import { LlmDefaultsSection } from "./llm-defaults-section.tsx";
import { LlmProviderCard } from "./llm-provider-card.tsx";
import { LlmProviderForm } from "./llm-provider-form.tsx";
import "./llm-settings.css";

type EditMode = { type: "create"; preset: LlmProviderPreset } | { type: "edit"; provider: LlmProvider } | null;

function kindLabel(kind: LlmProviderKind): string {
  switch (kind) {
    case "openai_compat":
      return t("llm.kindOpenaiCompat");
    case "anthropic":
      return t("llm.kindAnthropic");
    case "ollama":
      return t("llm.kindOllama");
  }
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function presetForProvider(provider: LlmProvider, catalog: LlmProviderPreset[]): LlmProviderPreset {
  const known = catalog.find((preset) => preset.id === provider.presetId);
  if (known) return known;
  return {
    id: provider.presetId || "custom",
    displayName: provider.displayName,
    kind: provider.kind,
    baseUrl: provider.baseUrl,
    requiresApiKey: provider.kind !== "ollama",
    models: provider.models,
  };
}

function presetInitials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length >= 2) return `${words[0].charAt(0)}${words[1].charAt(0)}`.toUpperCase();
  return name.trim().slice(0, 2).toUpperCase() || "AI";
}

/** AI Models settings tab: provider presets, saved BYOK providers, defaults, and the advanced DSH switch. */
export function LLMSettingsSection({ client }: { client: AppsClient }) {
  const api = useMemo(() => createLlmClient(client), [client]);
  const [catalog, setCatalog] = useState<LlmProviderPreset[]>([]);
  const [providers, setProviders] = useState<LlmProvider[]>([]);
  const [settings, setSettings] = useState<LlmSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [settingsError, setSettingsError] = useState<string | null>(null);
  const [savingSettings, setSavingSettings] = useState(false);
  const [mode, setMode] = useState<EditMode>(null);

  const loadData = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const [nextCatalog, nextProviders, nextSettings] = await Promise.all([api.catalog(), api.providers(), api.settings()]);
      setCatalog(nextCatalog);
      setProviders(nextProviders);
      setSettings(nextSettings);
    } catch (error) {
      setLoadError(errorText(error));
    } finally {
      setLoading(false);
    }
  }, [api]);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  const refreshData = useCallback(async () => {
    const [nextProviders, nextSettings] = await Promise.all([api.providers(), api.settings()]);
    setProviders(nextProviders);
    setSettings(nextSettings);
  }, [api]);

  async function updateSettings(patch: LlmSettingsPatch) {
    setSavingSettings(true);
    setSettingsError(null);
    setNotice(null);
    try {
      const next = await api.updateSettings(patch);
      setSettings(next);
    } catch (error) {
      setSettingsError(t("llm.settingsSaveFailed", { message: errorText(error) }));
    } finally {
      setSavingSettings(false);
    }
  }

  async function handleSaved(saved: LlmProvider) {
    setMode(null);
    setNotice(t("llm.providerSaved", { name: saved.displayName }));
    try {
      await refreshData();
    } catch (error) {
      setLoadError(errorText(error));
    }
  }

  async function handleChanged() {
    setNotice(null);
    try {
      await refreshData();
    } catch (error) {
      setLoadError(errorText(error));
    }
  }

  const activeEditing =
    mode?.type === "edit"
      ? {
          preset: presetForProvider(mode.provider, catalog),
          provider: mode.provider,
        }
      : null;
  const activePreset = mode?.type === "create" ? mode.preset : (activeEditing?.preset ?? null);

  return (
    <div className="settings-pane-stack llm-settings">
      <div className="settings-pane-head">
        <div>
          <h3>{t("llm.title")}</h3>
          <p>{t("llm.subtitle")}</p>
        </div>
        <button type="button" className="secondary" onClick={() => void loadData()} disabled={loading}>
          {loading ? <Spinner size="xs" /> : <RefreshCw size={14} strokeWidth={1.8} aria-hidden="true" />}
          <span>{t("llm.refresh")}</span>
        </button>
      </div>

      {loading ? (
        <div className="llm-loading" role="status">
          <Spinner size="md" />
          <span>{t("llm.loading")}</span>
        </div>
      ) : loadError || !settings ? (
        <div className="llm-notice llm-notice--error" role="alert">
          <span>{t("llm.loadFailed", { message: loadError ?? t("llm.errorConnectionFailed") })}</span>
          <button type="button" className="secondary" onClick={() => void loadData()}>
            {t("llm.retry")}
          </button>
        </div>
      ) : (
        <>
          {mode && activePreset && (
            <div className="llm-form-panel">
              <LlmProviderForm
                key={mode.type === "edit" ? `edit-${mode.provider.id}` : `create-${activePreset.id}`}
                api={api}
                preset={activePreset}
                provider={activeEditing?.provider}
                onSaved={(saved) => void handleSaved(saved)}
                onCancel={() => setMode(null)}
              />
            </div>
          )}

          {notice && (
            <div className="llm-notice llm-notice--ok" role="status">
              <span>{notice}</span>
            </div>
          )}
          {settingsError && (
            <div className="llm-notice llm-notice--error" role="alert">
              <span>{settingsError}</span>
            </div>
          )}

          <div className="settings-group">
            <div className="settings-group-header">
              <span className="settings-group-eyebrow">{t("llm.addProviderTitle")}</span>
            </div>
            <p className="llm-group-hint">{t("llm.addProviderHint")}</p>
            <div className="llm-preset-grid">
              {catalog.map((preset) => (
                <button
                  key={preset.id}
                  type="button"
                  className={`llm-preset-card${mode?.type === "create" && mode.preset.id === preset.id ? " is-selected" : ""}`}
                  onClick={() => {
                    setMode({ type: "create", preset });
                    setNotice(null);
                  }}
                >
                  <span className="llm-preset-mark" aria-hidden="true">
                    {presetInitials(preset.displayName)}
                  </span>
                  <span className="llm-preset-body">
                    <span className="llm-preset-title">
                      <strong>{preset.displayName}</strong>
                      <Plus size={14} strokeWidth={1.9} aria-hidden="true" />
                    </span>
                    <span className="llm-preset-meta">{kindLabel(preset.kind)}</span>
                    <span className="llm-preset-models">{preset.models.length > 0 ? preset.models.slice(0, 2).join(" · ") : t("llm.noPresetModels")}</span>
                  </span>
                </button>
              ))}
            </div>
          </div>

          <div className="settings-group">
            <div className="settings-group-header">
              <span className="settings-group-eyebrow">{t("llm.providersTitle")}</span>
              <span className="settings-badge">{t("llm.providerCount", { count: providers.length })}</span>
            </div>
            {providers.length === 0 ? (
              <div className="settings-card llm-empty-card">
                <span className="llm-empty-icon" aria-hidden="true">
                  <BrainCircuit size={18} strokeWidth={1.7} />
                </span>
                <div>
                  <strong>{t("llm.providersEmptyTitle")}</strong>
                  <p>{t("llm.providersEmpty")}</p>
                </div>
              </div>
            ) : (
              <div className="llm-provider-list">
                {providers.map((provider) => (
                  <LlmProviderCard
                    key={provider.id}
                    api={api}
                    provider={provider}
                    onEdit={() => {
                      setMode({ type: "edit", provider });
                      setNotice(null);
                    }}
                    onChanged={handleChanged}
                  />
                ))}
              </div>
            )}
          </div>

          <LlmDefaultsSection providers={providers} settings={settings} busy={savingSettings} onUpdate={updateSettings} />
          <LlmAdvancedSection settings={settings} busy={savingSettings} onUpdate={updateSettings} />
        </>
      )}
    </div>
  );
}
