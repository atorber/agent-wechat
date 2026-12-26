import { useState } from "react";
import { Pencil, Trash2, Zap } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { LlmApi, LlmProvider, LlmProviderKind, LlmTestResult } from "./llm-client.ts";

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

function hostLabel(baseUrl: string): string {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl || t("llm.customEndpoint");
  }
}

/** One saved BYOK provider: identity, safe key hint, endpoint summary, and inline test/edit/delete actions. */
export function LlmProviderCard({
  api,
  provider,
  onEdit,
  onChanged,
}: {
  api: LlmApi;
  provider: LlmProvider;
  onEdit: () => void;
  onChanged: () => Promise<void>;
}) {
  const [testing, setTesting] = useState(false);
  const [probe, setProbe] = useState<LlmTestResult | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  async function test() {
    setTesting(true);
    setProbe(null);
    try {
      setProbe(await api.testProvider(provider.id));
    } catch (error) {
      setProbe({ ok: false, message: errorText(error) });
    } finally {
      setTesting(false);
    }
  }

  async function remove() {
    if (deleting) return;
    setDeleting(true);
    setDeleteError(null);
    try {
      await api.deleteProvider(provider.id);
      await onChanged();
    } catch (error) {
      setDeleteError(t("llm.providerDeleteFailed", { message: errorText(error) }));
    } finally {
      setDeleting(false);
    }
  }

  return (
    <article className="llm-provider-card">
      <div className="llm-provider-card-head">
        <div className="llm-provider-card-identity">
          <span className="llm-provider-mark" aria-hidden="true">
            {provider.displayName.trim().charAt(0).toUpperCase() || "A"}
          </span>
          <div className="llm-provider-card-title">
            <strong>{provider.displayName}</strong>
            <span className="llm-provider-badges">
              <span className="settings-badge settings-badge--accent">{kindLabel(provider.kind)}</span>
              <span className={`settings-badge${provider.enabled ? " settings-badge--ok" : ""}`}>
                {provider.enabled ? t("llm.enabled") : t("llm.disabled")}
              </span>
            </span>
          </div>
        </div>
        <div className="llm-provider-actions">
          <button type="button" className="secondary" onClick={() => void test()} disabled={testing || deleting}>
            {testing ? <Spinner size="xs" /> : <Zap size={14} strokeWidth={1.8} aria-hidden="true" />}
            <span>{testing ? t("llm.testing") : t("llm.testConnection")}</span>
          </button>
          <button type="button" className="text-button" onClick={onEdit} disabled={testing || deleting}>
            <Pencil size={14} strokeWidth={1.8} aria-hidden="true" />
            <span>{t("llm.providerEdit")}</span>
          </button>
          <button type="button" className="text-button llm-danger-link" onClick={() => void remove()} disabled={testing || deleting}>
            {deleting ? <Spinner size="xs" /> : <Trash2 size={14} strokeWidth={1.8} aria-hidden="true" />}
            <span>{deleting ? t("llm.providerDeleting") : t("llm.providerDelete")}</span>
          </button>
        </div>
      </div>

      <dl className="llm-provider-meta">
        <div>
          <dt>{t("llm.apiKey")}</dt>
          <dd>{provider.hasApiKey ? t("llm.keyConfigured", { hint: provider.apiKeyHint || t("llm.hiddenKey") }) : t("llm.noKey")}</dd>
        </div>
        <div>
          <dt>{t("llm.baseUrl")}</dt>
          <dd title={provider.baseUrl}>{hostLabel(provider.baseUrl)}</dd>
        </div>
        <div>
          <dt>{t("llm.model")}</dt>
          <dd>{provider.defaultModel || provider.models[0] || t("llm.chooseModel")}</dd>
        </div>
      </dl>

      {probe && (
        <div className={`llm-notice ${probe.ok ? "llm-notice--ok" : "llm-notice--error"}`} role={probe.ok ? "status" : "alert"}>
          <span>
            {probe.ok
              ? probe.model
                ? t("llm.testSuccessWithModel", { model: probe.model, latencyMs: probe.latencyMs })
                : t("llm.testSuccess", { latencyMs: probe.latencyMs })
              : t("llm.testFailed", { message: probe.message || probe.errorCode || t("llm.errorConnectionFailed") })}
          </span>
        </div>
      )}
      {deleteError && (
        <div className="llm-notice llm-notice--error" role="alert">
          <span>{deleteError}</span>
        </div>
      )}
    </article>
  );
}
