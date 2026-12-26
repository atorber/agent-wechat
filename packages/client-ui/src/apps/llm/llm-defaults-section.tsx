import { useMemo } from "react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import type { LlmProvider, LlmSettings, LlmSettingsPatch } from "./llm-client.ts";

function modelList(provider: LlmProvider | null, current: string | undefined): string[] {
  if (!provider) return [];
  const out: string[] = [];
  for (const value of [provider.defaultModel, ...provider.models, current ?? ""]) {
    const model = value.trim();
    if (model && !out.includes(model)) out.push(model);
  }
  return out;
}

function firstModel(provider: LlmProvider): string {
  return provider.defaultModel.trim() || provider.models[0] || "";
}

/** Default model and optional Daily Report override selectors, saved as soon as a choice changes. */
export function LlmDefaultsSection({
  providers,
  settings,
  busy,
  onUpdate,
}: {
  providers: LlmProvider[];
  settings: LlmSettings;
  busy: boolean;
  onUpdate: (patch: LlmSettingsPatch) => Promise<void>;
}) {
  const enabled = useMemo(() => providers.filter((provider) => provider.enabled), [providers]);
  const defaultProvider = enabled.find((provider) => provider.id === settings.defaultProviderId) ?? null;
  const defaultModels = modelList(defaultProvider, settings.defaultModel);
  const defaultModelValue = settings.defaultModel && defaultModels.includes(settings.defaultModel) ? settings.defaultModel : (defaultModels[0] ?? "");

  const reportProvider = enabled.find((provider) => provider.id === settings.reportProviderId) ?? null;
  const reportModels = modelList(reportProvider, settings.reportModel);
  const reportModelValue = settings.reportModel && reportModels.includes(settings.reportModel) ? settings.reportModel : (reportModels[0] ?? "");

  function selectDefaultProvider(id: string) {
    const provider = enabled.find((item) => item.id === id);
    void onUpdate(provider ? { defaultProviderId: provider.id, defaultModel: firstModel(provider) || null } : { defaultProviderId: null, defaultModel: null });
  }

  function selectReportProvider(id: string) {
    const provider = enabled.find((item) => item.id === id);
    void onUpdate(provider ? { reportProviderId: provider.id, reportModel: firstModel(provider) || null } : { reportProviderId: null, reportModel: null });
  }

  return (
    <>
      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("llm.defaultsTitle")}</span>
          {busy && <Spinner size="xs" />}
        </div>
        <p className="llm-group-hint">{t("llm.defaultsHint")}</p>
        <div className="settings-card llm-defaults-card">
          {enabled.length === 0 ? (
            <p className="llm-empty-note">{t("llm.providersEmpty")}</p>
          ) : (
            <>
              <div className="llm-default-row">
                <label htmlFor="llm-default-provider">{t("llm.defaultProvider")}</label>
                <select
                  id="llm-default-provider"
                  className="llm-select"
                  value={defaultProvider?.id ?? ""}
                  disabled={busy}
                  onChange={(event) => selectDefaultProvider(event.target.value)}
                >
                  <option value="">{t("llm.chooseProvider")}</option>
                  {enabled.map((provider) => (
                    <option key={provider.id} value={provider.id}>
                      {provider.displayName}
                    </option>
                  ))}
                </select>
              </div>
              <div className="llm-default-row">
                <label htmlFor="llm-default-model">{t("llm.model")}</label>
                {defaultModels.length > 0 ? (
                  <select
                    id="llm-default-model"
                    className="llm-select"
                    value={defaultModelValue}
                    disabled={busy || !defaultProvider}
                    onChange={(event) => void onUpdate({ defaultModel: event.target.value || null })}
                  >
                    {defaultModels.map((model) => (
                      <option key={model} value={model}>
                        {model}
                      </option>
                    ))}
                  </select>
                ) : (
                  <input id="llm-default-model" className="llm-input" value="" placeholder={t("llm.chooseModel")} disabled />
                )}
              </div>
            </>
          )}
        </div>
      </div>

      <div className="settings-group">
        <div className="settings-group-header">
          <span className="settings-group-eyebrow">{t("llm.reportOverrideTitle")}</span>
        </div>
        <p className="llm-group-hint">{t("llm.reportOverrideHint")}</p>
        <div className="settings-card llm-defaults-card">
          {enabled.length === 0 ? (
            <p className="llm-empty-note">{t("llm.providersEmpty")}</p>
          ) : (
            <>
              <div className="llm-default-row">
                <label htmlFor="llm-report-provider">{t("llm.defaultProvider")}</label>
                <select
                  id="llm-report-provider"
                  className="llm-select"
                  value={reportProvider?.id ?? ""}
                  disabled={busy}
                  onChange={(event) => selectReportProvider(event.target.value)}
                >
                  <option value="">{t("llm.useDefault")}</option>
                  {enabled.map((provider) => (
                    <option key={provider.id} value={provider.id}>
                      {provider.displayName}
                    </option>
                  ))}
                </select>
              </div>
              <div className="llm-default-row">
                <label htmlFor="llm-report-model">{t("llm.model")}</label>
                {reportProvider && reportModels.length > 0 ? (
                  <select
                    id="llm-report-model"
                    className="llm-select"
                    value={reportModelValue}
                    disabled={busy}
                    onChange={(event) => void onUpdate({ reportModel: event.target.value || null })}
                  >
                    {reportModels.map((model) => (
                      <option key={model} value={model}>
                        {model}
                      </option>
                    ))}
                  </select>
                ) : (
                  <input id="llm-report-model" className="llm-input" value="" placeholder={t("llm.chooseModel")} disabled />
                )}
              </div>
            </>
          )}
        </div>
      </div>
    </>
  );
}
