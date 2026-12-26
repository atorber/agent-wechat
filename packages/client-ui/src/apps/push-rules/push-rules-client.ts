//! Typed client for the `push-rules` app module in `apps-service`.

import { appsClient } from "../client.ts";

export type PushRuleScopeMode = "work_circle" | "selected" | "all";
export type PushRuleTargetKind = "feishu" | "dingtalk" | "wecom" | "generic_json";

/** One saved push rule as returned by the backend (no webhook URL, only its hint). */
export type PushRule = {
  id: string;
  serverId: string;
  accountId: string;
  name: string;
  enabled: boolean;
  scopeMode: PushRuleScopeMode;
  threadIds: string[];
  keywords: string[];
  matchMentionMe: boolean;
  matchFiles: boolean;
  matchLinks: boolean;
  targetKind: PushRuleTargetKind;
  webhookUrlHint: string;
  createdAt: number;
  updatedAt: number;
};

/** The fields a rule editor collects; `enabled` defaults to true on create. */
export type PushRuleDraft = {
  serverId: string;
  accountId: string;
  name: string;
  enabled?: boolean;
  scopeMode: PushRuleScopeMode;
  threadIds: string[];
  keywords: string[];
  matchMentionMe: boolean;
  matchFiles: boolean;
  matchLinks: boolean;
  targetKind: PushRuleTargetKind;
  webhookUrl: string;
};

export type PushRulePatch = Partial<Omit<PushRuleDraft, "serverId" | "accountId">>;

/** One recent delivery outcome shown in the delivery log. */
export type PushDelivery = {
  id: string;
  ruleId: string;
  messageId: string;
  status: "sent" | "failed";
  httpStatus?: number;
  errorMessage?: string;
  createdAt: number;
};

export type PushRuleTestResult = {
  ok: boolean;
  httpStatus?: number;
  latencyMs: number;
  message: string;
};

export type PushRuleTestRequest = {
  serverId: string;
  accountId: string;
  ruleId?: string;
  targetKind?: PushRuleTargetKind;
  webhookUrl?: string;
  ruleName?: string;
};

function enc(value: string): string {
  return encodeURIComponent(value);
}

export function listPushRules(serverId: string, accountId: string): Promise<PushRule[]> {
  return appsClient
    .request<{ rules: PushRule[] }>("GET", `/v1/apps/push-rules/rules?serverId=${enc(serverId)}&accountId=${enc(accountId)}`)
    .then((res) => res.rules);
}

export function createPushRule(draft: PushRuleDraft): Promise<PushRule> {
  return appsClient.request<{ rule: PushRule }>("POST", "/v1/apps/push-rules/rules", draft).then((res) => res.rule);
}

export function updatePushRule(id: string, serverId: string, accountId: string, patch: PushRulePatch): Promise<PushRule> {
  return appsClient
    .request<{ rule: PushRule }>("PATCH", `/v1/apps/push-rules/rules/${enc(id)}?serverId=${enc(serverId)}&accountId=${enc(accountId)}`, patch)
    .then((res) => res.rule);
}

export function deletePushRule(id: string, serverId: string, accountId: string): Promise<void> {
  return appsClient.request<void>("DELETE", `/v1/apps/push-rules/rules/${enc(id)}?serverId=${enc(serverId)}&accountId=${enc(accountId)}`);
}

export function testPushRule(request: PushRuleTestRequest): Promise<PushRuleTestResult> {
  return appsClient.request<PushRuleTestResult>("POST", "/v1/apps/push-rules/test", request);
}

export function listPushDeliveries(serverId: string, accountId: string, limit = 20): Promise<PushDelivery[]> {
  return appsClient
    .request<{ deliveries: PushDelivery[] }>("GET", `/v1/apps/push-rules/deliveries?serverId=${enc(serverId)}&accountId=${enc(accountId)}&limit=${limit}`)
    .then((res) => res.deliveries);
}
