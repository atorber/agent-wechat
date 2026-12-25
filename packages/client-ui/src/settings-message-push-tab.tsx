import { t } from "./i18n.ts";
import type { DesktopSettingsStore } from "./settings-desktop-store.ts";
import { DesktopWebhookSettings } from "./settings-webhook.tsx";

/** Settings tab that owns the desktop message-push webhook preferences. */
export function SettingsMessagePushTab({ store }: { store: DesktopSettingsStore }) {
  return (
    <div className="settings-pane-stack">
      <div className="settings-pane-head">
        <div>
          <h3>{t("settings.tabMessagePush")}</h3>
        </div>
      </div>

      <div className="settings-group desktop-preferences">
        <div className="settings-card">
          <DesktopWebhookSettings store={store} />
        </div>
        {store.notice && (
          <p className="settings-status-note" role="status">
            {store.notice}
          </p>
        )}
        {store.error && (
          <p role="alert" className="connection-error">
            {store.error}
          </p>
        )}
      </div>
    </div>
  );
}
