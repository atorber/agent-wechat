import { useCallback, useEffect, useState, type FormEvent } from "react";
import { t } from "../../i18n.ts";
import { Spinner } from "../../primitives/spinner.tsx";
import { Switch } from "../../primitives/switch.tsx";
import { Icon } from "../../ui.tsx";
import {
  createPushRule,
  deletePushRule,
  listPushDeliveries,
  listPushRules,
  testPushRule,
  updatePushRule,
  type PushDelivery,
  type PushRule,
  type PushRuleDraft,
  type PushRulePatch,
  type PushRuleScopeMode,
  type PushRuleTargetKind,
  type PushRuleTestResult,
} from "./push-rules-client.ts";
import "./push-rules.css";

function scopeLabel(scope: PushRuleScopeMode): string {
  switch (scope) {
    case "selected":
      return t("pushRules.scopeSelected");
    case "all":
      return t("pushRules.scopeAll");
    default:
      return t("pushRules.scopeWorkCircle");
  }
}

function targetLabel(target: PushRuleTargetKind): string {
  switch (target) {
    case "dingtalk":
      return t("pushRules.targetDingtalk");
    case "wecom":
      return t("pushRules.targetWecom");
    case "generic_json":
      return t("pushRules.targetGenericJson");
    default:
      return t("pushRules.targetFeishu");
  }
}

function errorMessage(error: unknown): string {
  return typeof error === "string" ? error : error instanceof Error ? error.message : t("pushRules.operationFailed");
}

type TestState = { status: "idle" | "sending" | "done"; result?: PushRuleTestResult };

function fallbackTestState(): TestState {
  return { status: "idle" };
}

/** Renders a saved push rule with enable/edit/delete and one-click test card. */
function PushRuleCard({
  rule,
  serverId,
  accountId,
  busy,
  onToggle,
  onDelete,
  onEdit,
}: {
  rule: PushRule;
  serverId: string;
  accountId: string;
  busy: boolean;
  onToggle: (next: boolean) => void;
  onDelete: () => void;
  onEdit: () => void;
}) {
  const [test, setTest] = useState<TestState>(fallbackTestState);
  const sendTest = async () => {
    setTest({ status: "sending" });
    try {
      const result = await testPushRule({ serverId, accountId, ruleId: rule.id });
      setTest({ status: "done", result });
    } catch (error) {
      setTest({ status: "done", result: { ok: false, httpStatus: undefined, latencyMs: 0, message: errorMessage(error) } });
    }
  };

  return (
    <div className="push-rule-card">
      <div className="push-rule-main">
        <div className="push-rule-head">
          <strong className="push-rule-name">{rule.name}</strong>
          <Switch label={t("pushRules.enabledLabel", { name: rule.name })} checked={rule.enabled} disabled={busy} loading={busy} onChange={onToggle} />
        </div>
        <span className="push-rule-meta">
          {scopeLabel(rule.scopeMode)} · {targetLabel(rule.targetKind)} · {rule.webhookUrlHint}
        </span>
        <span className="push-rule-triggers">{ruleHint(rule)}</span>
      </div>
      <div className="push-rule-actions">
        <button type="button" className="secondary" disabled={busy || test.status === "sending"} onClick={() => void sendTest()}>
          {test.status === "sending" ? t("pushRules.testSending") : t("pushRules.sendTest")}
        </button>
        <button type="button" className="icon-button-only" disabled={busy} onClick={onEdit} aria-label={t("pushRules.edit")}>
          <Icon name="settings" />
        </button>
        <button type="button" className="icon-button-only" disabled={busy} onClick={onDelete} aria-label={t("pushRules.delete")}>
          <Icon name="trash" />
        </button>
        {test.result && (
          <span className={test.result.ok ? "push-test-ok" : "push-test-failed"} role="status">
            {test.result.ok ? t("pushRules.testOk", { latencyMs: String(test.result.latencyMs) }) : t("pushRules.testFailed", { message: test.result.message })}
          </span>
        )}
      </div>
    </div>
  );
}

function ruleHint(rule: PushRule): string {
  const flags: string[] = [];
  if (rule.keywords.length > 0) flags.push(`${t("pushRules.keywords")}: ${rule.keywords.join(", ")}`);
  if (rule.matchMentionMe) flags.push(t("pushRules.mentionMe"));
  if (rule.matchFiles) flags.push(t("pushRules.files"));
  if (rule.matchLinks) flags.push(t("pushRules.links"));
  if (flags.length === 0) return t("pushRules.triggersAll");
  return flags.join(" · ");
}

function DeliveryLog({ deliveries, rules }: { deliveries: PushDelivery[]; rules: PushRule[] }) {
  if (deliveries.length === 0) {
    return <p className="push-rules-empty">{t("pushRules.noDeliveries")}</p>;
  }
  const ruleName = (ruleId: string) => rules.find((rule) => rule.id === ruleId)?.name ?? ruleId;
  return (
    <ul className="push-deliveries">
      {deliveries.map((delivery) => (
        <li key={delivery.id} className="push-delivery">
          <span className={delivery.status === "sent" ? "push-delivery-sent" : "push-delivery-failed"}>
            {delivery.status === "sent" ? t("pushRules.deliverySent") : t("pushRules.deliveryFailed")}
          </span>
          <span className="push-delivery-meta">
            {ruleName(delivery.ruleId)}
            {delivery.errorMessage ? ` · ${delivery.errorMessage}` : ""}
          </span>
          <time className="push-delivery-time" dateTime={new Date(delivery.createdAt).toISOString()}>
            {new Date(delivery.createdAt).toLocaleTimeString()}
          </time>
        </li>
      ))}
    </ul>
  );
}

/** The visual push-rules manager rendered inside the Message Push settings tab. */
export function PushRulesManager({ serverId, accountId }: { serverId: string; accountId: string }) {
  const [rules, setRules] = useState<PushRule[] | null>(null);
  const [deliveries, setDeliveries] = useState<PushDelivery[]>([]);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [busyRuleId, setBusyRuleId] = useState<string | null>(null);
  const [editing, setEditing] = useState<PushRule | null | "new">(null);

  const ready = Boolean(serverId && accountId);

  const refresh = useCallback(async () => {
    if (!serverId || !accountId) return;
    setLoading(true);
    setError("");
    try {
      const [nextRules, nextDeliveries] = await Promise.all([listPushRules(serverId, accountId), listPushDeliveries(serverId, accountId)]);
      setRules(nextRules);
      setDeliveries(nextDeliveries);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setLoading(false);
    }
  }, [serverId, accountId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  if (!ready) {
    return (
      <p className="connection-error" role="status">
        {t("pushRules.unavailable")}
      </p>
    );
  }

  const save = async (draft: PushRuleDraft, patch: PushRulePatch) => {
    if (editing === "new") {
      await createPushRule(draft);
    } else if (editing) {
      await updatePushRule(editing.id, serverId, accountId, patch);
    }
    setEditing(null);
    await refresh();
  };

  const toggleRule = async (rule: PushRule, next: boolean) => {
    setBusyRuleId(rule.id);
    setError("");
    try {
      await updatePushRule(rule.id, serverId, accountId, { enabled: next });
      await refresh();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusyRuleId(null);
    }
  };

  const removeRule = async (rule: PushRule) => {
    setBusyRuleId(rule.id);
    setError("");
    try {
      await deletePushRule(rule.id, serverId, accountId);
      await refresh();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusyRuleId(null);
    }
  };

  const editingRule = editing !== null && editing !== "new" ? editing : null;

  return (
    <div className="push-rules">
      <div className="settings-group-heading">
        <h4>{t("pushRules.title")}</h4>
        <p className="settings-hint">{t("pushRules.description")}</p>
      </div>

      {error && (
        <p role="alert" className="connection-error">
          {error}
        </p>
      )}

      {editing !== null && <PushRuleForm serverId={serverId} accountId={accountId} rule={editingRule} onCancel={() => setEditing(null)} onSave={save} />}

      {rules === null ? (
        <div className="push-rules-loading" role="status">
          <Spinner size="sm" label={t("pushRules.loading")} />
        </div>
      ) : rules.length === 0 ? (
        <p className="push-rules-empty">{t("pushRules.noRules")}</p>
      ) : (
        <div className="push-rules-list">
          {rules.map((rule) => (
            <PushRuleCard
              key={rule.id}
              rule={rule}
              serverId={serverId}
              accountId={accountId}
              busy={busyRuleId === rule.id}
              onToggle={(next) => void toggleRule(rule, next)}
              onDelete={() => void removeRule(rule)}
              onEdit={() => setEditing(rule)}
            />
          ))}
        </div>
      )}

      {editing === null && (
        <button type="button" className="primary push-rules-add" disabled={loading} onClick={() => setEditing("new")}>
          <Icon name="plus" />
          {t("pushRules.addRule")}
        </button>
      )}

      <div className="settings-group-heading">
        <h4>{t("pushRules.deliveryLog")}</h4>
      </div>
      <DeliveryLog deliveries={deliveries} rules={rules ?? []} />
    </div>
  );
}

type FormState = {
  name: string;
  scopeMode: PushRuleScopeMode;
  threadIdsText: string;
  keywordsText: string;
  matchMentionMe: boolean;
  matchFiles: boolean;
  matchLinks: boolean;
  targetKind: PushRuleTargetKind;
  webhookUrl: string;
  enabled: boolean;
};

function PushRuleForm({
  serverId,
  accountId,
  rule,
  onCancel,
  onSave,
}: {
  serverId: string;
  accountId: string;
  rule: PushRule | null;
  onCancel: () => void;
  onSave: (draft: PushRuleDraft, patch: PushRulePatch) => Promise<void>;
}) {
  const [form, setForm] = useState<FormState>(() =>
    rule
      ? {
          name: rule.name,
          scopeMode: rule.scopeMode,
          threadIdsText: rule.threadIds.join(", "),
          keywordsText: rule.keywords.join(", "),
          matchMentionMe: rule.matchMentionMe,
          matchFiles: rule.matchFiles,
          matchLinks: rule.matchLinks,
          targetKind: rule.targetKind,
          webhookUrl: "",
          enabled: rule.enabled,
        }
      : {
          name: "",
          scopeMode: "work_circle",
          threadIdsText: "",
          keywordsText: "",
          matchMentionMe: false,
          matchFiles: false,
          matchLinks: false,
          targetKind: "feishu",
          webhookUrl: "",
          enabled: true,
        },
  );
  const [saving, setSaving] = useState(false);
  const [test, setTest] = useState<TestState>(fallbackTestState());
  const [formError, setFormError] = useState("");

  const set = <K extends keyof FormState>(key: K, value: FormState[K]) => setForm((current) => ({ ...current, [key]: value }));

  const splitList = (value: string) =>
    value
      .split(",")
      .map((item) => item.trim())
      .filter(Boolean);

  const buildDraft = (): PushRuleDraft => ({
    serverId,
    accountId,
    name: form.name,
    scopeMode: form.scopeMode,
    threadIds: splitList(form.threadIdsText),
    keywords: splitList(form.keywordsText),
    matchMentionMe: form.matchMentionMe,
    matchFiles: form.matchFiles,
    matchLinks: form.matchLinks,
    targetKind: form.targetKind,
    webhookUrl: form.webhookUrl,
  });

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (saving) return;
    if (!form.name.trim()) {
      setFormError(t("pushRules.nameRequired"));
      return;
    }
    if (!rule && !form.webhookUrl.trim()) {
      setFormError(t("pushRules.webhookRequired"));
      return;
    }
    setSaving(true);
    setFormError("");
    try {
      const draft = buildDraft();
      const patch: PushRulePatch = {
        name: draft.name,
        scopeMode: draft.scopeMode,
        threadIds: draft.threadIds,
        keywords: draft.keywords,
        matchMentionMe: draft.matchMentionMe,
        matchFiles: draft.matchFiles,
        matchLinks: draft.matchLinks,
        targetKind: draft.targetKind,
        ...(form.webhookUrl.trim() ? { webhookUrl: draft.webhookUrl } : {}),
      };
      await onSave(draft, patch);
    } catch (error) {
      setFormError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  };

  const sendTest = async () => {
    if (!form.webhookUrl.trim() && !rule) {
      setFormError(t("pushRules.webhookRequired"));
      return;
    }
    setTest({ status: "sending" });
    try {
      const trimmedUrl = form.webhookUrl.trim();
      const result = await testPushRule({
        serverId,
        accountId,
        ...(trimmedUrl
          ? { targetKind: form.targetKind, webhookUrl: trimmedUrl, ruleName: form.name }
          : rule
            ? { ruleId: rule.id, targetKind: form.targetKind, ruleName: form.name }
            : { targetKind: form.targetKind, webhookUrl: form.webhookUrl, ruleName: form.name }),
      });
      setTest({ status: "done", result });
    } catch (error) {
      setTest({ status: "done", result: { ok: false, httpStatus: undefined, latencyMs: 0, message: errorMessage(error) } });
    }
  };

  return (
    <form className="push-rule-form" onSubmit={(event) => void submit(event)}>
      <label>
        {t("pushRules.name")}
        <input type="text" value={form.name} onChange={(event) => set("name", event.target.value)} placeholder={t("pushRules.namePlaceholder")} />
      </label>

      <label>
        {t("pushRules.scope")}
        <select value={form.scopeMode} onChange={(event) => set("scopeMode", event.target.value as PushRuleScopeMode)}>
          <option value="work_circle">{t("pushRules.scopeWorkCircle")}</option>
          <option value="selected">{t("pushRules.scopeSelected")}</option>
          <option value="all">{t("pushRules.scopeAll")}</option>
        </select>
      </label>

      {form.scopeMode === "selected" && (
        <label>
          {t("pushRules.selectedThreads")}
          <input
            type="text"
            value={form.threadIdsText}
            onChange={(event) => set("threadIdsText", event.target.value)}
            placeholder={t("pushRules.selectedThreadsHelp")}
          />
        </label>
      )}

      <fieldset className="push-rules-checkgroup">
        <legend>{t("pushRules.triggers")}</legend>
        <small className="push-rules-check-help">{t("pushRules.triggersHelp")}</small>
        <label>
          {t("pushRules.keywords")}
          <input
            type="text"
            value={form.keywordsText}
            onChange={(event) => set("keywordsText", event.target.value)}
            placeholder={t("pushRules.keywordsHelp")}
          />
        </label>
        <label className="push-check">
          <input type="checkbox" checked={form.matchMentionMe} onChange={(event) => set("matchMentionMe", event.target.checked)} />
          {t("pushRules.mentionMe")}
        </label>
        <label className="push-check">
          <input type="checkbox" checked={form.matchFiles} onChange={(event) => set("matchFiles", event.target.checked)} />
          {t("pushRules.files")}
        </label>
        <label className="push-check">
          <input type="checkbox" checked={form.matchLinks} onChange={(event) => set("matchLinks", event.target.checked)} />
          {t("pushRules.links")}
        </label>
      </fieldset>

      <label>
        {t("pushRules.target")}
        <select value={form.targetKind} onChange={(event) => set("targetKind", event.target.value as PushRuleTargetKind)}>
          <option value="feishu">{t("pushRules.targetFeishu")}</option>
          <option value="dingtalk">{t("pushRules.targetDingtalk")}</option>
          <option value="wecom">{t("pushRules.targetWecom")}</option>
          <option value="generic_json">{t("pushRules.targetGenericJson")}</option>
        </select>
      </label>

      <label>
        {t("pushRules.webhookUrl")}
        <input
          type="url"
          inputMode="url"
          autoComplete="off"
          spellCheck={false}
          value={form.webhookUrl}
          onChange={(event) => set("webhookUrl", event.target.value)}
          placeholder={rule ? t("pushRules.webhookKeepCurrent") : t("pushRules.webhookUrlPlaceholder")}
        />
        <small>{t("pushRules.webhookUrlHelp")}</small>
        {rule && <small>{t("pushRules.currentWebhook", { hint: rule.webhookUrlHint })}</small>}
      </label>

      {formError && (
        <p role="alert" className="connection-error">
          {formError}
        </p>
      )}

      <div className="push-rule-form-actions">
        <button type="submit" className="primary" disabled={saving}>
          {saving ? t("pushRules.saving") : t("pushRules.save")}
        </button>
        <button type="button" className="secondary" disabled={saving || test.status === "sending"} onClick={() => void sendTest()}>
          {test.status === "sending" ? t("pushRules.testSending") : t("pushRules.sendTest")}
        </button>
        <button type="button" className="secondary" disabled={saving} onClick={onCancel}>
          {t("pushRules.cancel")}
        </button>
        {test.result && (
          <span className={test.result.ok ? "push-test-ok" : "push-test-failed"} role="status">
            {test.result.ok ? t("pushRules.testOk", { latencyMs: String(test.result.latencyMs) }) : t("pushRules.testFailed", { message: test.result.message })}
          </span>
        )}
      </div>
    </form>
  );
}
