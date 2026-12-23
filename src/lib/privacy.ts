import type { LlmProviderKind, Settings } from "../types/ipc";

export interface LlmTargetInfo {
  providerLabel: string;
  host: string;
  model: string;
}

const DEFAULT_HOSTS: Record<LlmProviderKind, string> = {
  anthropic: "api.anthropic.com",
  openai_compatible: "api.openai.com",
  ollama: "127.0.0.1:11434",
};

const PROVIDER_LABELS: Record<LlmProviderKind, string> = {
  anthropic: "Anthropic",
  openai_compatible: "OpenAI-compatible",
  ollama: "Ollama",
};

export function describeLlmTarget(settings: Settings | null): LlmTargetInfo {
  if (!settings) {
    return {
      providerLabel: "configured AI provider",
      host: "remote host",
      model: "",
    };
  }

  const providerLabel = PROVIDER_LABELS[settings.llm_provider];
  const rawBase = settings.llm_base_url?.trim();
  let host = DEFAULT_HOSTS[settings.llm_provider];
  if (rawBase) {
    try {
      const parsed = new URL(rawBase);
      host = parsed.host || rawBase;
    } catch {
      host = rawBase;
    }
  }

  return {
    providerLabel,
    host,
    model: settings.llm_model.trim(),
  };
}

export function buildCloudBlockedBody(
  whatWillBeSent: string,
  settings: Settings | null,
): string {
  const target = describeLlmTarget(settings);
  const where = target.model ? `${target.host}, model ${target.model}` : target.host;
  // A server on this Mac is only blocked when its model runs elsewhere.
  const onThisMac = /^(localhost|127\.|\[::1\])/.test(target.host);
  const destination = `${target.providerLabel} (${where})${
    onThisMac ? ", which passes it on to a cloud service" : ""
  }`;
  const reason =
    settings?.privacy_mode === "local_only"
      ? "Local-Only mode is on."
      : "This involves a meeting recorded in Local-Only mode.";
  return `${reason} Allowing this once will send ${whatWillBeSent} to ${destination}. This permission applies to this request only and is not saved.`;
}

export function extractHost(url: string): string {
  try {
    const parsed = new URL(url);
    return parsed.host || url;
  } catch {
    return url;
  }
}

export function buildWebhookCloudBlockedBody(
  webhookUrl: string,
  whatWillBeSent: string,
): string {
  const host = extractHost(webhookUrl);
  return `Local-Only mode is on. Allowing this once will send ${whatWillBeSent} to ${host}. This permission applies to this request only and is not saved.`;
}
