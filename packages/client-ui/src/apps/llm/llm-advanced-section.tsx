import { useState } from "react";
import { ChevronDown, ChevronRight, Server } from "lucide-react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import { Switch } from "../../primitives/switch.tsx";
import type { LlmSettings, LlmSettingsPatch } from "./llm-client.ts";

/** Collapsible Advanced section holding the opt-in local dsh agent mode switch. */
export function LlmAdvancedSection({
  settings,
  busy,
  onUpdate,
}: {
  settings: LlmSettings;
  busy: boolean;
  onUpdate: (patch: LlmSettingsPatch) => Promise<void>;
}) {
  const engine = settings.effectiveEngine;
  const [open, setOpen] = useState(() => settings.activeEngine === "dsh" || engine === "dsh");
  const dshOn = settings.activeEngine === "dsh" || (settings.activeEngine === undefined && engine === "dsh");
  const detected = settings.dsh.detected;
  const engineLabel = engine === "dsh" ? t("llm.engineDsh") : t("llm.engineByok");

  return (
    <div className="settings-group llm-advanced-group">
      <button type="button" className="llm-advanced-toggle" aria-expanded={open} onClick={() => setOpen((value) => !value)}>
        {open ? <ChevronDown size={15} strokeWidth={1.9} aria-hidden="true" /> : <ChevronRight size={15} strokeWidth={1.9} aria-hidden="true" />}
        <span className="settings-group-eyebrow">{t("llm.advancedTitle")}</span>
        <span className="llm-advanced-summary">{t("llm.engineSummary", { engine: engineLabel })}</span>
      </button>
      {open && (
        <>
          <p className="llm-group-hint">{t("llm.advancedHint")}</p>
          <div className="settings-card llm-advanced-card">
            <div className="llm-agent-switch-row">
              <div className="llm-agent-switch-copy">
                <strong>{t("llm.agentMode")}</strong>
                <small>{t("llm.agentModeHint")}</small>
              </div>
              <Switch
                label={t("llm.agentMode")}
                checked={dshOn}
                disabled={busy}
                loading={busy}
                onChange={(next) => void onUpdate({ activeEngine: next ? "dsh" : "byok" })}
              />
            </div>
            <div className={`llm-dsh-status${detected ? " is-detected" : ""}`}>
              <span className="llm-dsh-status-icon" aria-hidden="true">
                <Server size={14} strokeWidth={1.8} />
              </span>
              <div className="llm-dsh-status-copy">
                <strong>{detected ? t("llm.dshDetected") : t("llm.dshNotDetected")}</strong>
                {detected && settings.dsh.dshPath && (
                  <small className="llm-dsh-path">
                    <span>{t("llm.dshPathLabel")}</span>
                    <code>{settings.dsh.dshPath}</code>
                  </small>
                )}
                <small>{detected ? t("llm.dshDetectedHint") : t("llm.dshMissingHint")}</small>
              </div>
              {busy && <Spinner size="xs" />}
            </div>
          </div>
        </>
      )}
    </div>
  );
}
