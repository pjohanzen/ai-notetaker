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
  const destination = target.model
    ? `${target.providerLabel} (${target.host}, model ${target.model})`
    : `${target.providerLabel} (${target.host})`;
  return `Local-Only mode is on. Allowing this once will send ${whatWillBeSent} to ${destination}. This permission applies to this request only and is not saved.`;
}
