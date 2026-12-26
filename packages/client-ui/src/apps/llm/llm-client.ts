import type { AppsClient } from "../client.ts";

/** Wire protocols supported by the apps-service LLM engine. */
export type LlmProviderKind = "openai_compat" | "anthropic" | "ollama";

/** One built-in provider preset offered by the apps-service. */
export type LlmProviderPreset = {
  id: string;
  displayName: string;
  kind: LlmProviderKind;
  baseUrl: string;
  requiresApiKey: boolean;
  models: string[];
};

/** A saved provider as returned by the API. It never contains a plaintext key. */
export type LlmProvider = {
  id: string;
  kind: LlmProviderKind;
  presetId: string;
  displayName: string;
  baseUrl: string;
  hasApiKey: boolean;
  apiKeyHint: string;
  defaultModel: string;
  models: string[];
  enabled: boolean;
  createdAt: number;
  updatedAt: number;
};

export type LlmProviderCreateInput = {
  presetId?: string;
  kind: LlmProviderKind;
  displayName: string;
  baseUrl: string;
  apiKey?: string;
  defaultModel: string;
  models: string[];
  enabled?: boolean;
};

export type LlmProviderUpdateInput = {
  kind?: LlmProviderKind;
  displayName?: string;
  baseUrl?: string;
  apiKey?: string;
  defaultModel?: string;
  models?: string[];
  enabled?: boolean;
};

export type LlmTestInput = {
  kind: LlmProviderKind;
  baseUrl: string;
  apiKey?: string;
  model: string;
};

export type LlmTestResult = { ok: true; latencyMs: number; model?: string } | { ok: false; errorCode?: string; message?: string };

/** Stored engine choice plus the resolved engine and DSH detection. */
export type LlmSettings = {
  activeEngine?: "byok" | "dsh";
  effectiveEngine: "byok" | "dsh";
  availability: "ready" | "unconfigured" | string;
  defaultProviderId?: string;
  defaultModel?: string;
  reportProviderId?: string;
  reportModel?: string;
  dsh: {
    detected: boolean;
    dshPath?: string;
  };
};

export type LlmSettingsPatch = {
  activeEngine?: "byok" | "dsh";
  defaultProviderId?: string | null;
  defaultModel?: string | null;
  reportProviderId?: string | null;
  reportModel?: string | null;
};

/** Typed access to `/v1/apps/llm` through the shared apps-service transport. */
export function createLlmClient(client: AppsClient) {
  return {
    async catalog(): Promise<LlmProviderPreset[]> {
      const res = await client.request<{ presets: LlmProviderPreset[] }>("GET", "/v1/apps/llm/catalog");
      return res.presets;
    },

    async providers(): Promise<LlmProvider[]> {
      const res = await client.request<{ providers: LlmProvider[] }>("GET", "/v1/apps/llm/providers");
      return res.providers;
    },

    async createProvider(input: LlmProviderCreateInput): Promise<LlmProvider> {
      const res = await client.request<{ provider: LlmProvider }>("POST", "/v1/apps/llm/providers", input);
      return res.provider;
    },

    async updateProvider(id: string, input: LlmProviderUpdateInput): Promise<LlmProvider> {
      const res = await client.request<{ provider: LlmProvider }>("PATCH", `/v1/apps/llm/providers/${encodeURIComponent(id)}`, input);
      return res.provider;
    },

    async deleteProvider(id: string): Promise<void> {
      await client.request<{ ok: boolean }>("DELETE", `/v1/apps/llm/providers/${encodeURIComponent(id)}`);
    },

    async testProvider(id: string): Promise<LlmTestResult> {
      return client.request<LlmTestResult>("POST", `/v1/apps/llm/providers/${encodeURIComponent(id)}/test`);
    },

    async testUnsaved(input: LlmTestInput): Promise<LlmTestResult> {
      return client.request<LlmTestResult>("POST", "/v1/apps/llm/test", input);
    },

    async settings(): Promise<LlmSettings> {
      return client.request<LlmSettings>("GET", "/v1/apps/llm/settings");
    },

    async updateSettings(patch: LlmSettingsPatch): Promise<LlmSettings> {
      return client.request<LlmSettings>("PATCH", "/v1/apps/llm/settings", patch);
    },
  };
}

export type LlmApi = ReturnType<typeof createLlmClient>;
