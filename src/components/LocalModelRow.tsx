import type { ModelId, ModelInfo, ModelProgress } from "../types/ipc";

/** Decimal, like the sizes in Finder. */
function formatMegabytes(bytes: number): number {
  return Math.max(0, Math.round(bytes / 1_000_000));
}

interface LocalModelRowProps {
  model: ModelInfo;
  progress?: ModelProgress;
  error?: string;
  selectable?: boolean;
  selected?: boolean;
  radioName?: string;
  onSelect?: (id: ModelId) => void;
  onDownload: (id: ModelId) => void;
  onCancel: (id: ModelId) => void;
  onDelete: (id: ModelId) => void;
}

export function LocalModelRow({
  model,
  progress,
  error,
  selectable = false,
  selected = false,
  radioName = "whisper_model",
  onSelect,
  onDownload,
  onCancel,
  onDelete,
}: LocalModelRowProps) {
  const isInstalled = model.status.state === "installed";
  const isDownloading = model.status.state === "downloading";
  const totalBytes = progress && progress.total_bytes > 0 ? progress.total_bytes : model.size_bytes;
  const receivedBytes =
    progress !== undefined
      ? progress.received_bytes
      : model.status.state === "downloading"
        ? model.status.received_bytes
        : 0;
  const totalMb = formatMegabytes(totalBytes);
  const receivedMb = formatMegabytes(receivedBytes);

  return (
    <li className="space-y-2 rounded-control border border-line bg-paper p-3">
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-0.5">
          <div className="flex items-center gap-2">
            {selectable ? (
              <input
                type="radio"
                id={`model-${model.id}`}
                name={radioName}
                value={model.id}
                checked={selected}
                disabled={!isInstalled}
                onChange={() => onSelect?.(model.id)}
              />
            ) : null}
            {selectable ? (
              <label htmlFor={`model-${model.id}`} className="text-sm font-medium text-ink">
                {model.name}
              </label>
            ) : (
              <span className="text-sm font-medium text-ink">{model.name}</span>
            )}
            <span className="text-xs tabular-nums text-muted">{formatMegabytes(model.size_bytes)} MB</span>
          </div>
          <p className="text-xs text-muted">{model.description}</p>
          <p className="text-xs text-muted">{model.attribution}</p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          {isInstalled ? (
            <>
              <span className="text-xs text-muted">Installed</span>
              <button
                type="button"
                onClick={() => onDelete(model.id)}
                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail disabled:opacity-40"
              >
                Delete
              </button>
            </>
          ) : isDownloading ? (
            <button
              type="button"
              onClick={() => onCancel(model.id)}
              className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
            >
              Cancel
            </button>
          ) : (
            <button
              type="button"
              onClick={() => onDownload(model.id)}
              className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
            >
              Download
            </button>
          )}
        </div>
      </div>

      {isDownloading ? (
        <div className="space-y-1">
          <progress
            aria-label={`Downloading ${model.name}`}
            value={Math.min(receivedBytes, totalBytes || receivedBytes)}
            max={totalBytes > 0 ? totalBytes : undefined}
            className="h-2 w-full accent-ink"
          />
          <p className="text-xs tabular-nums text-muted" role="status">
            {totalMb > 0 ? `${receivedMb} of ${totalMb} MB` : `${receivedMb} MB`}
          </p>
        </div>
      ) : null}

      {error ? (
        <p className="text-xs text-record" role="alert">
          {error}
        </p>
      ) : null}
    </li>
  );
}
