import { useMemoryStore } from "../stores/memoryStore";
import type {
  EmbeddingProviderKind,
  LlmProviderKind,
  SecretId,
  SecretsStatus,
} from "../types/ipc";
import { SecretRow } from "./SecretRow";

interface SettingsAiTabProps {
  llmProvider: LlmProviderKind;
  llmBaseUrl: string;
  llmModel: string;
  embeddingProvider: EmbeddingProviderKind;
  embeddingBaseUrl: string;
  embeddingModel: string;
  /** The search settings differ from the saved ones, which "Update now" would use. */
  searchUnsaved: boolean;
  secretsStatus: SecretsStatus | null;
  onLlmProviderChange: (provider: LlmProviderKind) => void;
  onLlmBaseUrlChange: (value: string) => void;
  onLlmModelChange: (value: string) => void;
  onEmbeddingProviderChange: (provider: EmbeddingProviderKind) => void;
  onEmbeddingBaseUrlChange: (value: string) => void;
  onEmbeddingModelChange: (value: string) => void;
  onSaveSecret: (id: SecretId, value: string | null) => Promise<boolean>;
}

export function SettingsAiTab({
  llmProvider,
  llmBaseUrl,
  llmModel,
  embeddingProvider,
  embeddingBaseUrl,
  embeddingModel,
  searchUnsaved,
  secretsStatus,
  onLlmProviderChange,
  onLlmBaseUrlChange,
  onLlmModelChange,
  onEmbeddingProviderChange,
  onEmbeddingBaseUrlChange,
  onEmbeddingModelChange,
  onSaveSecret,
}: SettingsAiTabProps) {
  const memoryStatus = useMemoryStore((s) => s.status);
  const updatingStatus = useMemoryStore((s) => s.updatingStatus);
  const statusError = useMemoryStore((s) => s.statusError);
  const updateMemory = useMemoryStore((s) => s.updateMemory);

  const llmSecretId: SecretId | null =
    llmProvider === "anthropic"
      ? "anthropic"
      : llmProvider === "openai_compatible"
        ? "openai_compatible"
        : null;

  return (
    <div className="space-y-5">
      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Note enhancement (LLM)</legend>
        <div className="grid grid-cols-2 gap-3">
          <div className="space-y-1">
            <label htmlFor="llm-provider" className="block text-xs font-medium text-ink">
              Provider
            </label>
            <select
              id="llm-provider"
              value={llmProvider}
              onChange={(e) => onLlmProviderChange(e.target.value as LlmProviderKind)}
              className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
            >
              <option value="anthropic">Anthropic</option>
              <option value="openai_compatible">OpenAI-compatible</option>
              <option value="ollama">Ollama</option>
            </select>
          </div>
          <div className="space-y-1">
            <label htmlFor="llm-model" className="block text-xs font-medium text-ink">
              Model
            </label>
            <input
              id="llm-model"
              type="text"
              value={llmModel}
              onChange={(e) => onLlmModelChange(e.target.value)}
              placeholder="Model name"
              className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
          </div>
        </div>

        <div className="space-y-1">
          <label htmlFor="llm-base-url" className="block text-xs font-medium text-ink">
            Base URL (optional)
          </label>
          <input
            id="llm-base-url"
            type="url"
            value={llmBaseUrl}
            onChange={(e) => onLlmBaseUrlChange(e.target.value)}
            placeholder={
              llmProvider === "ollama"
                ? "http://localhost:11434"
                : "Leave blank to use provider default"
            }
            className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
          />
        </div>

        {llmSecretId ? (
          <SecretRow
            id={llmSecretId}
            label={llmProvider === "anthropic" ? "Anthropic API key" : "OpenAI-compatible API key"}
            saved={Boolean(secretsStatus?.[llmSecretId])}
            onSave={onSaveSecret}
          />
        ) : (
          <p className="text-xs text-muted">Ollama needs no API key.</p>
        )}
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Search across meetings</legend>
        <div className="grid grid-cols-2 gap-3">
          <div className="space-y-1">
            <label htmlFor="embedding-provider" className="block text-xs font-medium text-ink">
              Embedding provider
            </label>
            <select
              id="embedding-provider"
              value={embeddingProvider}
              onChange={(e) => onEmbeddingProviderChange(e.target.value as EmbeddingProviderKind)}
              className="w-full rounded-control border border-line bg-paper px-2 py-1 text-sm text-ink"
            >
              <option value="none">Off</option>
              <option value="openai_compatible">OpenAI-compatible</option>
              <option value="ollama">Ollama</option>
            </select>
          </div>
          <div className="space-y-1">
            <label htmlFor="embedding-model" className="block text-xs font-medium text-ink">
              Embedding model
            </label>
            <input
              id="embedding-model"
              type="text"
              value={embeddingModel}
              disabled={embeddingProvider === "none"}
              onChange={(e) => onEmbeddingModelChange(e.target.value)}
              placeholder="Model name"
              className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted disabled:opacity-50"
            />
          </div>
        </div>

        {embeddingProvider !== "none" ? (
          <div className="space-y-1">
            <label htmlFor="embedding-base-url" className="block text-xs font-medium text-ink">
              Embedding base URL (optional)
            </label>
            <input
              id="embedding-base-url"
              type="url"
              value={embeddingBaseUrl}
              onChange={(e) => onEmbeddingBaseUrlChange(e.target.value)}
              placeholder={
                embeddingProvider === "ollama"
                  ? "http://localhost:11434"
                  : "Leave blank to use provider default"
              }
              className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
            />
          </div>
        ) : null}

        {embeddingProvider === "openai_compatible" ? (
          <SecretRow
            id="embeddings"
            label="Embeddings API key"
            saved={Boolean(secretsStatus?.embeddings)}
            onSave={onSaveSecret}
          />
        ) : null}

        <div className="flex items-start justify-between gap-3 rounded-control border border-line bg-paper p-3 text-xs">
          <div className="space-y-1">
            {memoryStatus ? (
              <p className="tabular-nums text-ink" role="status">
                {memoryStatus.embedded.toLocaleString()} of {memoryStatus.chunks.toLocaleString()}{" "}
                passages ready
              </p>
            ) : (
              <p className="text-muted">Search index status unavailable.</p>
            )}
            {searchUnsaved ? (
              <p className="text-muted">Save settings to use this model.</p>
            ) : memoryStatus?.mode === "keyword_only" && memoryStatus.reason ? (
              <p className="text-muted">{memoryStatus.reason}</p>
            ) : null}
            {statusError ? (
              <p className="text-record" role="alert">
                {statusError}
              </p>
            ) : null}
          </div>
          <button
            type="button"
            disabled={updatingStatus || searchUnsaved || embeddingProvider === "none"}
            onClick={() => void updateMemory()}
            className="shrink-0 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            {updatingStatus ? "Updating…" : "Update now"}
          </button>
        </div>
      </fieldset>
    </div>
  );
}
