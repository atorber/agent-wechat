import { useId, useState, type FormEvent } from "react";
import { ChevronDown, ChevronRight, Eye, EyeOff, KeyRound, Zap } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { LlmApi, LlmProvider, LlmProviderPreset, LlmTestResult } from "./llm-client.ts";

const OTHER_MODEL = "__other__";

export type LlmProviderFormProps = {
  api: LlmApi;
  preset: LlmProviderPreset;
  provider?: LlmProvider;
  onSaved: (provider: LlmProvider) => void;
  onCancel: () => void;
};

function uniqueModels(...groups: (readonly string[] | undefined)[]): string[] {
  const out: string[] = [];
  for (const value of groups.flat()) {
    const model = value?.trim();
    if (model && !out.includes(model)) out.push(model);
  }
  return out;
}

function splitModels(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((item) => item.trim())
    .filter(Boolean);
}

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Creates or edits one BYOK provider, with a one-click connection probe. */
export function LlmProviderForm({ api, preset, provider, onSaved, onCancel }: LlmProviderFormProps) {
  const modelInputId = useId();
  const editing = Boolean(provider);
  const suggested = uniqueModels(preset.models, provider?.models);
  const initialModel = provider?.defaultModel || preset.models[0] || suggested[0] || "";
  const [displayName, setDisplayName] = useState(provider?.displayName || preset.displayName);
  const [baseUrl, setBaseUrl] = useState(provider?.baseUrl || preset.baseUrl);
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [selectedModel, setSelectedModel] = useState(
    suggested.includes(initialModel) ? initialModel : initialModel ? OTHER_MODEL : suggested[0] || OTHER_MODEL,
  );
  const [customModel, setCustomModel] = useState(initialModel);
  const [modelsText, setModelsText] = useState((provider?.models ?? preset.models).join(", "));
  const [advancedOpen, setAdvancedOpen] = useState(!baseUrl || !suggested.length);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [probe, setProbe] = useState<{ ok: true; latencyMs: number; model?: string } | { ok: false; message: string } | null>(null);

  const model = selectedModel === OTHER_MODEL ? customModel.trim() : selectedModel;
  const keyRequired = preset.requiresApiKey && !(editing && provider?.hasApiKey);
  const canSave = displayName.trim().length > 0 && baseUrl.trim().length > 0 && model.length > 0 && (!keyRequired || apiKey.trim().length > 0);

  async function runTest() {
    if (!baseUrl.trim() || !model) {
      setProbe({ ok: false, message: t("llm.errorEndpointModelRequired") });
      return;
    }
    setTesting(true);
    setProbe(null);
    try {
      const result: LlmTestResult =
        provider && !apiKey.trim() && provider.hasApiKey
          ? await api.testProvider(provider.id)
          : await api.testUnsaved({
              kind: preset.kind,
              baseUrl: baseUrl.trim(),
              model,
              ...(apiKey.trim() ? { apiKey: apiKey.trim() } : {}),
            });
      if (result.ok) {
        setProbe({ ok: true, latencyMs: result.latencyMs, model: result.model });
      } else {
        setProbe({ ok: false, message: result.message || result.errorCode || t("llm.errorConnectionFailed") });
      }
    } catch (err) {
      setProbe({ ok: false, message: errorText(err) });
    } finally {
      setTesting(false);
    }
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSave || saving) return;
    setSaving(true);
    setError(null);
    const models = uniqueModels(splitModels(modelsText), suggested, [model]);
    try {
      const payload = {
        displayName: displayName.trim(),
        baseUrl: baseUrl.trim(),
        defaultModel: model,
        models,
        ...(apiKey.trim() ? { apiKey: apiKey.trim() } : {}),
      };
      const saved = provider
        ? await api.updateProvider(provider.id, payload)
        : await api.createProvider({
            ...payload,
            presetId: preset.id,
            kind: preset.kind,
          });
      setApiKey("");
      onSaved(saved);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <form className="llm-provider-form" onSubmit={(event) => void save(event)} noValidate>
      <div className="llm-provider-form-head">
        <div>
          <h4>{editing ? t("llm.editProvider") : t("llm.addProvider", { name: preset.displayName })}</h4>
          <p>{t("llm.providerFormHint")}</p>
        </div>
        <button type="button" className="text-button" onClick={onCancel} disabled={saving || testing}>
          {t("llm.cancel")}
        </button>
      </div>

      <div className="llm-provider-form-grid">
        <label className="llm-field">
          <span>{t("llm.displayName")}</span>
          <input className="llm-input" value={displayName} onChange={(event) => setDisplayName(event.target.value)} disabled={saving} />
        </label>

        <label className="llm-field llm-field--wide">
          <span>{t("llm.apiKey")}</span>
          <div className="llm-key-input-wrap">
            <KeyRound size={14} strokeWidth={1.8} aria-hidden="true" />
            <input
              className="llm-input llm-key-input"
              type={showKey ? "text" : "password"}
              value={apiKey}
              autoComplete="off"
              spellCheck={false}
              disabled={saving}
              placeholder={
                editing && provider?.hasApiKey
                  ? t("llm.keepApiKey", { hint: provider.apiKeyHint || t("llm.hiddenKey") })
                  : preset.requiresApiKey
                    ? t("llm.enterApiKey")
                    : t("llm.optionalApiKey")
              }
              onChange={(event) => setApiKey(event.target.value)}
            />
            <button
              type="button"
              className="llm-icon-btn"
              aria-label={showKey ? t("llm.hideApiKey") : t("llm.showApiKey")}
              title={showKey ? t("llm.hideApiKey") : t("llm.showApiKey")}
              onClick={() => setShowKey((shown) => !shown)}
            >
              {showKey ? <EyeOff size={14} strokeWidth={1.8} aria-hidden="true" /> : <Eye size={14} strokeWidth={1.8} aria-hidden="true" />}
            </button>
          </div>
          {editing && provider?.hasApiKey && <small>{t("llm.keepApiKeyHint", { hint: provider.apiKeyHint || t("llm.hiddenKey") })}</small>}
          {!preset.requiresApiKey && <small>{t("llm.ollamaNoKey")}</small>}
        </label>

        <div className="llm-field llm-field--wide">
          <label htmlFor={modelInputId}>{t("llm.model")}</label>
          {suggested.length > 0 ? (
            <select id={modelInputId} className="llm-input" value={selectedModel} onChange={(event) => setSelectedModel(event.target.value)} disabled={saving}>
              {suggested.map((item) => (
                <option key={item} value={item}>
                  {item}
                </option>
              ))}
              <option value={OTHER_MODEL}>{t("llm.otherModel")}</option>
            </select>
          ) : null}
          {(suggested.length === 0 || selectedModel === OTHER_MODEL) && (
            <input
              id={suggested.length === 0 ? modelInputId : undefined}
              className="llm-input"
              value={customModel}
              placeholder={t("llm.modelPlaceholder")}
              spellCheck={false}
              disabled={saving}
              onChange={(event) => setCustomModel(event.target.value)}
            />
          )}
        </div>
      </div>

      <button type="button" className="llm-disclosure-btn" aria-expanded={advancedOpen} onClick={() => setAdvancedOpen((open) => !open)}>
        {advancedOpen ? <ChevronDown size={14} strokeWidth={1.9} aria-hidden="true" /> : <ChevronRight size={14} strokeWidth={1.9} aria-hidden="true" />}
        <span>{t("llm.advancedConfig")}</span>
      </button>
      {advancedOpen && (
        <div className="llm-provider-form-grid llm-advanced-config">
          <label className="llm-field llm-field--wide">
            <span>{t("llm.baseUrl")}</span>
            <input
              className="llm-input"
              value={baseUrl}
              placeholder={preset.id === "ark" ? t("llm.arkEndpointPlaceholder") : t("llm.baseUrlPlaceholder")}
              spellCheck={false}
              disabled={saving}
              onChange={(event) => setBaseUrl(event.target.value)}
            />
            <small>{t("llm.baseUrlHint")}</small>
          </label>
          <label className="llm-field llm-field--wide">
            <span>{t("llm.availableModels")}</span>
            <input
              className="llm-input"
              value={modelsText}
              placeholder={t("llm.availableModelsPlaceholder")}
              disabled={saving}
              onChange={(event) => setModelsText(event.target.value)}
            />
            <small>{t("llm.availableModelsHint")}</small>
          </label>
        </div>
      )}

      {error && (
        <div className="llm-notice llm-notice--error" role="alert">
          <span>{t("llm.saveFailed", { message: error })}</span>
        </div>
      )}
      {probe && (
        <div className={`llm-notice ${probe.ok ? "llm-notice--ok" : "llm-notice--error"}`} role={probe.ok ? "status" : "alert"}>
          <span>
            {probe.ok
              ? probe.model
                ? t("llm.testSuccessWithModel", { model: probe.model, latencyMs: probe.latencyMs })
                : t("llm.testSuccess", { latencyMs: probe.latencyMs })
              : t("llm.testFailed", { message: probe.message })}
          </span>
        </div>
      )}

      <div className="llm-form-actions">
        <button type="button" className="secondary" onClick={() => void runTest()} disabled={saving || testing}>
          {testing ? <Spinner size="xs" /> : <Zap size={14} strokeWidth={1.8} aria-hidden="true" />}
          <span>{testing ? t("llm.testing") : t("llm.testConnection")}</span>
        </button>
        <button type="submit" className="primary" disabled={!canSave || saving}>
          {saving && <Spinner size="xs" />}
          <span>{saving ? t("llm.saving") : editing ? t("llm.saveChanges") : t("llm.saveProvider")}</span>
        </button>
      </div>
    </form>
  );
}
