import { useEffect, useState } from "react";
import { desktopInvoke } from "./desktop.ts";
import { t } from "./i18n.ts";

type WebhookState = {
  enabled: boolean;
  url: string | null;
  active: boolean;
  status: string;
};

const message = (error: unknown) => (typeof error === "string" ? error : error instanceof Error ? error.message : t("desktopUi.operationCouldNotCompleted"));

/** Independent desktop Webhook settings section: Webhook -> Webhook message push. */
export function WebhookSettings() {
  const [state, setState] = useState<WebhookState | null>(null);
  const [url, setUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");

  useEffect(() => {
    let cancelled = false;
    async function load(initial: boolean) {
      try {
        const value = await desktopInvoke<WebhookState | null>("webhook_settings");
        if (cancelled || !value) return;
        setState(value);
        if (initial) setUrl(value.url ?? "");
      } catch (err) {
        if (!cancelled) setError(message(err));
      }
    }
    void load(true);
    const timer = window.setInterval(() => {
      void load(false);
    }, 5000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);

  async function apply(args: { enabled?: boolean; url?: string }, saved = false) {
    if (busy || !state) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const value = await desktopInvoke<WebhookState | null>("webhook_settings", args);
      if (!value) return;
      setState(value);
      if (saved) {
        setUrl(value.url ?? "");
        setNotice(t("desktopUi.saved"));
      }
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="webhook-settings" aria-label={t("desktopUi.webhook")}>
      <div className="setting">
        <strong>{t("desktopUi.webhook")}</strong>
      </div>
      <div className="setting">
        <span>
          {t("desktopUi.webhookPush")}
          <small>{t("desktopUi.webhookPushHelp")}</small>
          {state?.status ? <small role="status">{state.status}</small> : null}
        </span>
        <input
          type="checkbox"
          aria-label={t("desktopUi.webhookPush")}
          checked={state?.enabled ?? false}
          disabled={busy || !state || (!state.enabled && !state.url)}
          onChange={(e) => void apply({ enabled: e.target.checked })}
        />
      </div>
      <form
        className="webhook-settings-url"
        onSubmit={(e) => {
          e.preventDefault();
          void apply({ url }, true);
        }}
      >
        <label>
          {t("desktopUi.webhookUrl")}
          <input
            type="url"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://example.com/hooks/wechat"
            value={url}
            disabled={busy || !state}
            onChange={(e) => setUrl(e.target.value)}
            aria-describedby="desktop-webhook-help"
          />
        </label>
        <div className="webhook-settings-actions">
          <small id="desktop-webhook-help">{t("desktopUi.webhookUrlHelp")}</small>
          <button type="submit" className="secondary" disabled={busy || !state || url.trim() === (state.url ?? "")}>
            {t("desktopUi.save")}
          </button>
        </div>
      </form>
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p role="alert" className="connection-error">
          {error}
        </p>
      )}
    </section>
  );
}
