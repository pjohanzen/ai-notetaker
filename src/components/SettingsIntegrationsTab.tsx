import { useEffect, useRef, useState } from "react";
import { copyToClipboard } from "../lib/clipboard";
import { formatAppError } from "../lib/errors";
import { formatMeetingDate } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { useWorkflowStore } from "../stores/workflowStore";
import {
  api,
  type McpConfig,
  type McpTestResult,
  type Webhook,
  type WebhookDelivery,
  type WebhookEvent,
  type WebhookHeader,
} from "../types/ipc";

const SUBSCRIBABLE_EVENTS: Array<{ value: WebhookEvent; label: string }> = [
  { value: "meeting.enhanced", label: "When notes are enhanced" },
  { value: "recipe.completed", label: "When a recipe finishes" },
];

function formatEventLabel(event: WebhookEvent): string {
  switch (event) {
    case "meeting.enhanced":
      return "Notes enhanced";
    case "recipe.completed":
      return "Recipe finished";
    case "test":
      return "Test";
  }
}

function formatDeliveryResult(delivery: WebhookDelivery): string {
  if (delivery.status === "delivered") {
    return delivery.response_status !== null
      ? `Delivered: ${delivery.response_status}`
      : "Delivered";
  }
  if (delivery.status === "blocked") {
    return "Blocked because the meeting is Local-Only.";
  }
  if (delivery.status === "failed") {
    const code = delivery.response_status !== null ? ` (${delivery.response_status})` : "";
    return delivery.error ? `Failed${code}: ${delivery.error}` : `Failed${code}`;
  }
  return "Sending…";
}

interface SettingsIntegrationsTabProps {
  mcpAllowLocalOnly: boolean;
  onMcpAllowLocalOnlyChange: (value: boolean) => void;
}

export function SettingsIntegrationsTab({
  mcpAllowLocalOnly,
  onMcpAllowLocalOnlyChange,
}: SettingsIntegrationsTabProps) {
  const announce = useAppStore((s) => s.announce);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);

  const webhooks = useWorkflowStore((s) => s.webhooks);
  const webhookError = useWorkflowStore((s) => s.webhookError);
  const deliveries = useWorkflowStore((s) => s.deliveries);
  const deliveryError = useWorkflowStore((s) => s.deliveryError);
  const loadWebhooks = useWorkflowStore((s) => s.loadWebhooks);
  const loadDeliveries = useWorkflowStore((s) => s.loadDeliveries);
  const createWebhook = useWorkflowStore((s) => s.createWebhook);
  const updateWebhook = useWorkflowStore((s) => s.updateWebhook);
  const deleteWebhook = useWorkflowStore((s) => s.deleteWebhook);
  const rotateWebhookSecret = useWorkflowStore((s) => s.rotateWebhookSecret);
  const sendTestWebhook = useWorkflowStore((s) => s.sendTestWebhook);
  const retryWebhookDelivery = useWorkflowStore((s) => s.retryWebhookDelivery);
  const clearWebhookError = useWorkflowStore((s) => s.clearWebhookError);

  // MCP state
  const [mcpConfig, setMcpConfig] = useState<McpConfig | null>(null);
  const [mcpConfigError, setMcpConfigError] = useState<string | null>(null);
  const [copiedMcp, setCopiedMcp] = useState(false);
  const [mcpCopyError, setMcpCopyError] = useState<string | null>(null);
  const [testingMcp, setTestingMcp] = useState(false);
  const [mcpTestResult, setMcpTestResult] = useState<McpTestResult | null>(null);
  const [mcpTestError, setMcpTestError] = useState<string | null>(null);

  // Webhook inline editor state
  const [editorMode, setEditorMode] = useState<"closed" | "create" | "edit">("closed");
  const [editingWebhookId, setEditingWebhookId] = useState<string | null>(null);
  const [savedHeaderNames, setSavedHeaderNames] = useState<string[]>([]);
  const [replaceHeaders, setReplaceHeaders] = useState(false);
  const [nameDraft, setNameDraft] = useState("");
  const [urlDraft, setUrlDraft] = useState("");
  const [enabledDraft, setEnabledDraft] = useState(true);
  const [eventsDraft, setEventsDraft] = useState<WebhookEvent[]>(["meeting.enhanced"]);
  const [headersDraft, setHeadersDraft] = useState<WebhookHeader[]>([]);
  const [savingWebhook, setSavingWebhook] = useState(false);

  // One-time signing secret: lives ONLY in this component's local state, cleared on Done
  // and on unmount (closing Settings or leaving the tab).
  const [revealedSecret, setRevealedSecret] = useState<{
    webhookName: string;
    value: string;
  } | null>(null);
  const [copiedSecret, setCopiedSecret] = useState(false);
  const [secretCopyError, setSecretCopyError] = useState<string | null>(null);

  // Per-row action state
  const [testingWebhookId, setTestingWebhookId] = useState<string | null>(null);
  const [testStatusByWebhook, setTestStatusByWebhook] = useState<Record<string, string>>({});
  const [retryingDeliveryId, setRetryingDeliveryId] = useState<string | null>(null);

  const timersRef = useRef<number[]>([]);

  useEffect(() => {
    let active = true;
    void api
      .mcpConfig()
      .then((cfg) => {
        if (active) {
          setMcpConfig(cfg);
          setMcpConfigError(null);
        }
      })
      .catch((error) => {
        if (active) {
          setMcpConfigError(formatAppError(error, "Could not load MCP configuration").message);
        }
      });

    void loadWebhooks();
    void loadDeliveries(null);

    return () => {
      active = false;
      setRevealedSecret(null);
      for (const timer of timersRef.current) {
        window.clearTimeout(timer);
      }
      timersRef.current = [];
    };
  }, [loadWebhooks, loadDeliveries]);

  const scheduleReset = (fn: () => void) => {
    const id = window.setTimeout(fn, 2000);
    timersRef.current.push(id);
  };

  const handleCopyMcpConfig = async () => {
    if (!mcpConfig) return;
    setMcpCopyError(null);
    const ok = await copyToClipboard(mcpConfig.config_json);
    if (ok) {
      setCopiedMcp(true);
      announce("Copied");
      scheduleReset(() => setCopiedMcp(false));
    } else {
      setMcpCopyError("Could not copy MCP JSON config to the clipboard.");
    }
  };

  const handleTestMcp = async () => {
    if (testingMcp) return;
    setTestingMcp(true);
    setMcpTestResult(null);
    setMcpTestError(null);
    try {
      const result = await api.testMcpServer();
      setMcpTestResult(result);
      if (!result.ok) {
        setMcpTestError(result.message || "MCP server test failed.");
      }
    } catch (error) {
      setMcpTestError(formatAppError(error, "Could not test MCP server").message);
    } finally {
      setTestingMcp(false);
    }
  };

  const openCreateForm = () => {
    clearWebhookError();
    setEditorMode("create");
    setEditingWebhookId(null);
    setSavedHeaderNames([]);
    setReplaceHeaders(true);
    setNameDraft("");
    setUrlDraft("");
    setEnabledDraft(true);
    setEventsDraft(["meeting.enhanced"]);
    setHeadersDraft([]);
  };

  const openEditForm = (webhook: Webhook) => {
    clearWebhookError();
    setEditorMode("edit");
    setEditingWebhookId(webhook.id);
    setSavedHeaderNames(webhook.header_names);
    setReplaceHeaders(false);
    setNameDraft(webhook.name);
    setUrlDraft(webhook.url);
    setEnabledDraft(webhook.enabled);
    setEventsDraft(webhook.event_types.filter((e) => e !== "test"));
    setHeadersDraft([]);
  };

  const closeEditor = () => {
    clearWebhookError();
    setEditorMode("closed");
    setEditingWebhookId(null);
    setSavedHeaderNames([]);
    setReplaceHeaders(false);
    setHeadersDraft([]);
  };

  const toggleEventDraft = (event: WebhookEvent) => {
    setEventsDraft((prev) =>
      prev.includes(event) ? prev.filter((e) => e !== event) : [...prev, event],
    );
  };

  const handleSaveWebhook = async () => {
    if (savingWebhook) return;
    setSavingWebhook(true);
    try {
      const cleanedHeaders = headersDraft
        .map((h) => ({ name: h.name.trim(), value: h.value }))
        .filter((h) => h.name.length > 0);

      if (editorMode === "create") {
        const result = await createWebhook({
          name: nameDraft.trim(),
          url: urlDraft.trim(),
          enabled: enabledDraft,
          event_types: eventsDraft,
          headers: cleanedHeaders.length > 0 ? cleanedHeaders : null,
        });
        if (result) {
          closeEditor();
          setRevealedSecret({
            webhookName: result.webhook.name,
            value: result.signing_secret,
          });
          setCopiedSecret(false);
          setSecretCopyError(null);
        }
      } else if (editorMode === "edit" && editingWebhookId) {
        const updated = await updateWebhook(editingWebhookId, {
          name: nameDraft.trim(),
          url: urlDraft.trim(),
          enabled: enabledDraft,
          event_types: eventsDraft,
          headers: replaceHeaders ? cleanedHeaders : null,
        });
        if (updated) {
          closeEditor();
        }
      }
    } finally {
      setSavingWebhook(false);
    }
  };

  const handleRotateSecret = async (webhook: Webhook) => {
    const result = await rotateWebhookSecret(webhook.id);
    if (result) {
      setRevealedSecret({
        webhookName: result.webhook.name,
        value: result.signing_secret,
      });
      setCopiedSecret(false);
      setSecretCopyError(null);
    }
  };

  const handleCopySecret = async () => {
    if (!revealedSecret) return;
    setSecretCopyError(null);
    const ok = await copyToClipboard(revealedSecret.value);
    if (ok) {
      setCopiedSecret(true);
      announce("Copied");
      scheduleReset(() => setCopiedSecret(false));
    } else {
      setSecretCopyError("Could not copy signing secret to the clipboard.");
    }
  };

  const handleSendTest = async (webhook: Webhook) => {
    if (testingWebhookId) return;
    setTestingWebhookId(webhook.id);
    try {
      const delivery = await sendTestWebhook(webhook.id);
      if (delivery) {
        setTestStatusByWebhook((prev) => ({
          ...prev,
          [webhook.id]: formatDeliveryResult(delivery),
        }));
      }
    } finally {
      setTestingWebhookId(null);
    }
  };

  const handleRetryDelivery = async (deliveryId: string) => {
    if (retryingDeliveryId) return;
    setRetryingDeliveryId(deliveryId);
    try {
      await retryWebhookDelivery(deliveryId);
    } finally {
      setRetryingDeliveryId(null);
    }
  };

  return (
    <div className="space-y-5">
      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Local MCP server</legend>
        <p className="text-xs text-muted">
          Other apps on this Mac (Claude Desktop, Gemini for Mac) can read your meetings through
          it. It is read-only and opens no network port.
        </p>

        <div className="space-y-1.5">
          <label htmlFor="mcp-binary-path" className="block text-xs text-muted">
            Server binary path
          </label>
          <div className="flex items-center gap-2">
            <input
              id="mcp-binary-path"
              type="text"
              readOnly
              value={mcpConfig?.binary_path ?? ""}
              className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-muted"
            />
            <button
              type="button"
              disabled={!mcpConfig}
              onClick={() => void handleCopyMcpConfig()}
              className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
            >
              {copiedMcp ? "Copied" : "Copy MCP JSON config"}
            </button>
          </div>
        </div>

        {mcpConfigError ? (
          <p className="text-xs text-record" role="alert">
            {mcpConfigError}
          </p>
        ) : null}
        {mcpCopyError ? (
          <p className="text-xs text-record" role="alert">
            {mcpCopyError}
          </p>
        ) : null}

        <div className="space-y-1">
          <label className="flex items-center gap-2 text-sm text-ink">
            <input
              type="checkbox"
              checked={mcpAllowLocalOnly}
              onChange={(e) => onMcpAllowLocalOnlyChange(e.target.checked)}
            />
            <span>Allow local MCP access to Local-Only meetings</span>
          </label>
          <p className="text-xs text-muted">
            When off, MCP apps never see Local-Only meetings.
          </p>
        </div>

        <div className="space-y-2">
          <button
            type="button"
            disabled={testingMcp}
            onClick={() => void handleTestMcp()}
            className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
          >
            {testingMcp ? "Testing…" : "Test MCP server"}
          </button>

          {mcpTestResult?.ok ? (
            <div
              role="status"
              className="space-y-1 rounded-control border border-line bg-paper px-3 py-2 text-xs text-muted"
            >
              <p className="font-medium text-ink">
                {[mcpTestResult.server_name, mcpTestResult.server_version]
                  .filter(Boolean)
                  .join(" ") || "MCP server responded"}
                {mcpTestResult.protocol_version
                  ? ` · Protocol ${mcpTestResult.protocol_version}`
                  : ""}
                <span className="tabular-nums"> · {mcpTestResult.elapsed_ms} ms</span>
              </p>
              <p className="tabular-nums">
                {mcpTestResult.tools.length}{" "}
                {mcpTestResult.tools.length === 1 ? "tool" : "tools"}
                {mcpTestResult.tools.length > 0 ? `: ${mcpTestResult.tools.join(", ")}` : ""}
              </p>
            </div>
          ) : null}

          {mcpTestError ? (
            <p className="text-xs text-record" role="alert">
              {mcpTestError}
            </p>
          ) : null}
        </div>
      </fieldset>

      <fieldset className="space-y-3 border-t border-line pt-4">
        <legend className="pr-2 text-sm font-medium text-ink">Webhooks</legend>

        {revealedSecret ? (
          <div className="space-y-2 rounded-control border border-line bg-paper p-3">
            <p className="text-xs font-medium text-ink">
              Signing secret for {revealedSecret.webhookName}
            </p>
            <div className="flex items-center gap-2">
              <label htmlFor="webhook-signing-secret" className="sr-only">
                Webhook signing secret
              </label>
              <input
                id="webhook-signing-secret"
                type="text"
                readOnly
                value={revealedSecret.value}
                className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 font-mono text-xs text-muted"
              />
              <button
                type="button"
                onClick={() => void handleCopySecret()}
                className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
              >
                {copiedSecret ? "Copied" : "Copy"}
              </button>
              <button
                type="button"
                onClick={() => {
                  setRevealedSecret(null);
                  setCopiedSecret(false);
                  setSecretCopyError(null);
                }}
                className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
              >
                Done
              </button>
            </div>
            <p className="text-xs text-muted">Copy it now. It is not shown again.</p>
            {secretCopyError ? (
              <p className="text-xs text-record" role="alert">
                {secretCopyError}
              </p>
            ) : null}
          </div>
        ) : null}

        {webhookError ? (
          <p className="text-xs text-record" role="alert">
            {webhookError}
          </p>
        ) : null}

        {webhooks.length === 0 && editorMode === "closed" ? (
          <p className="text-xs text-muted">
            Webhooks send meeting notes or recipe outputs to another tool. Every payload is signed
            with a secret.
          </p>
        ) : null}

        {webhooks.length > 0 ? (
          <ul className="space-y-2">
            {webhooks.map((webhook) => (
              <li
                key={webhook.id}
                className="space-y-2 rounded-control border border-line bg-paper p-3"
              >
                <div className="space-y-0.5">
                  <div className="flex items-baseline justify-between gap-2">
                    <p className="truncate text-sm font-medium text-ink">{webhook.name}</p>
                    <span className="shrink-0 text-xs text-muted">
                      {webhook.enabled ? "Enabled" : "Off"}
                    </span>
                  </div>
                  <p className="truncate text-xs text-muted">{webhook.url}</p>
                  <p className="text-xs text-muted">
                    Events:{" "}
                    {webhook.event_types.length > 0
                      ? webhook.event_types.map(formatEventLabel).join(", ")
                      : "Manual only"}
                  </p>
                  {webhook.header_names.length > 0 ? (
                    <p className="text-xs text-muted">
                      Headers: {webhook.header_names.join(", ")}
                    </p>
                  ) : null}
                </div>

                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    disabled={testingWebhookId === webhook.id}
                    onClick={() => void handleSendTest(webhook)}
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                  >
                    {testingWebhookId === webhook.id ? "Sending…" : "Send test payload"}
                  </button>
                  <button
                    type="button"
                    onClick={() => openEditForm(webhook)}
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                  >
                    Edit
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      setConfirmDialog({
                        title: `New signing secret for "${webhook.name}"?`,
                        body: "The current secret stops working at once. Deliveries fail to verify until you give the receiving tool the new one.",
                        confirmLabel: "Create new secret",
                        destructive: true,
                        onConfirm: async () => {
                          await handleRotateSecret(webhook);
                        },
                      })
                    }
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                  >
                    New signing secret
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      setConfirmDialog({
                        title: `Delete webhook "${webhook.name}"?`,
                        body: "This removes the webhook, its signing secret, and any saved headers. Past delivery records stay in the log.",
                        confirmLabel: "Delete webhook",
                        destructive: true,
                        onConfirm: async () => {
                          await deleteWebhook(webhook.id);
                        },
                      })
                    }
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                  >
                    Delete
                  </button>
                </div>

                {testStatusByWebhook[webhook.id] ? (
                  <p className="text-xs text-muted" role="status">
                    {testStatusByWebhook[webhook.id]}
                  </p>
                ) : null}
              </li>
            ))}
          </ul>
        ) : null}

        {editorMode === "closed" ? (
          <div>
            <button
              type="button"
              onClick={openCreateForm}
              className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
            >
              Add webhook
            </button>
          </div>
        ) : (
          <div className="space-y-3 rounded-control border border-line bg-paper p-3">
            <p className="text-xs font-medium text-ink">
              {editorMode === "create" ? "New webhook" : "Edit webhook"}
            </p>

            <div className="space-y-1">
              <label htmlFor="webhook-name" className="block text-xs text-muted">
                Name
              </label>
              <input
                id="webhook-name"
                type="text"
                value={nameDraft}
                onChange={(e) => setNameDraft(e.target.value)}
                placeholder="Notes archive"
                className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
              />
            </div>

            <div className="space-y-1">
              <label htmlFor="webhook-url" className="block text-xs text-muted">
                URL
              </label>
              <input
                id="webhook-url"
                type="url"
                value={urlDraft}
                onChange={(e) => setUrlDraft(e.target.value)}
                placeholder="https://example.com/webhook"
                className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
              />
              <p className="text-xs text-muted">
                Use HTTPS, or HTTP only for 127.0.0.1, [::1], or localhost.
              </p>
            </div>

            <label className="flex items-center gap-2 text-sm text-ink">
              <input
                type="checkbox"
                checked={enabledDraft}
                onChange={(e) => setEnabledDraft(e.target.checked)}
              />
              <span>Enabled</span>
            </label>

            <div className="space-y-1.5">
              <p className="text-xs text-muted">Send automatically</p>
              {SUBSCRIBABLE_EVENTS.map((ev) => (
                <label key={ev.value} className="flex items-center gap-2 text-sm text-ink">
                  <input
                    type="checkbox"
                    checked={eventsDraft.includes(ev.value)}
                    onChange={() => toggleEventDraft(ev.value)}
                  />
                  <span>{ev.label}</span>
                </label>
              ))}
            </div>

            <div className="space-y-2">
              <p className="text-xs text-muted">Custom headers (values are write-only)</p>
              {editorMode === "edit" && savedHeaderNames.length > 0 && !replaceHeaders ? (
                <div className="space-y-1.5">
                  <p className="text-xs text-muted">
                    Saved headers: {savedHeaderNames.join(", ")}
                  </p>
                  <button
                    type="button"
                    onClick={() => setReplaceHeaders(true)}
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                  >
                    Replace saved headers
                  </button>
                </div>
              ) : (
                <div className="space-y-2">
                  {editorMode === "edit" && savedHeaderNames.length > 0 ? (
                    <div className="flex items-center justify-between gap-2">
                      <p className="text-xs text-muted">
                        Replacing saved headers ({savedHeaderNames.join(", ")}).
                      </p>
                      <button
                        type="button"
                        onClick={() => {
                          setReplaceHeaders(false);
                          setHeadersDraft([]);
                        }}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Keep saved headers
                      </button>
                    </div>
                  ) : null}

                  {headersDraft.map((header, idx) => (
                    <div key={idx} className="flex items-center gap-1.5">
                      <label htmlFor={`webhook-header-name-${idx}`} className="sr-only">
                        Header name
                      </label>
                      <input
                        id={`webhook-header-name-${idx}`}
                        type="text"
                        value={header.name}
                        onChange={(e) =>
                          setHeadersDraft((prev) =>
                            prev.map((row, i) =>
                              i === idx ? { ...row, name: e.target.value } : row,
                            ),
                          )
                        }
                        placeholder="Header name"
                        className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
                      />
                      <label htmlFor={`webhook-header-value-${idx}`} className="sr-only">
                        Header value
                      </label>
                      <input
                        id={`webhook-header-value-${idx}`}
                        type="password"
                        value={header.value}
                        onChange={(e) =>
                          setHeadersDraft((prev) =>
                            prev.map((row, i) =>
                              i === idx ? { ...row, value: e.target.value } : row,
                            ),
                          )
                        }
                        placeholder="Value"
                        className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
                      />
                      <button
                        type="button"
                        onClick={() =>
                          setHeadersDraft((prev) => prev.filter((_, i) => i !== idx))
                        }
                        className="shrink-0 rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                      >
                        Remove
                      </button>
                    </div>
                  ))}

                  <button
                    type="button"
                    onClick={() =>
                      setHeadersDraft((prev) => [...prev, { name: "", value: "" }])
                    }
                    className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                  >
                    Add header
                  </button>
                </div>
              )}
            </div>

            <div className="flex items-center gap-2 pt-1">
              <button
                type="button"
                disabled={savingWebhook || !nameDraft.trim() || !urlDraft.trim()}
                onClick={() => void handleSaveWebhook()}
                className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
              >
                {savingWebhook
                  ? "Saving…"
                  : editorMode === "create"
                    ? "Create webhook"
                    : "Save webhook"}
              </button>
              <button
                type="button"
                onClick={closeEditor}
                className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
              >
                Cancel
              </button>
            </div>
          </div>
        )}

        <div className="space-y-2 border-t border-line pt-3">
          <h3 className="text-xs font-medium text-muted">Recent deliveries</h3>
          {deliveryError ? (
            <p className="text-xs text-record" role="alert">
              {deliveryError}
            </p>
          ) : null}
          {deliveries.length === 0 ? (
            <p className="text-xs text-muted">No deliveries yet.</p>
          ) : (
            <ul className="space-y-1.5">
              {deliveries.map((delivery) => (
                <li
                  key={delivery.id}
                  className="space-y-1 rounded-control border border-line bg-paper px-2.5 py-2 text-xs"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-medium text-ink">
                      {formatEventLabel(delivery.event)} · {delivery.trigger}
                    </span>
                    <span className="shrink-0 tabular-nums text-muted">
                      {formatMeetingDate(delivery.updated_at)}
                    </span>
                  </div>
                  <div className="flex flex-wrap items-center justify-between gap-2 text-muted">
                    <span className="tabular-nums">
                      {delivery.status === "blocked"
                        ? "Blocked because this meeting is Local-Only"
                        : [
                            delivery.status,
                            `${delivery.attempts} ${delivery.attempts === 1 ? "attempt" : "attempts"}`,
                            delivery.response_status !== null
                              ? `HTTP ${delivery.response_status}`
                              : null,
                          ]
                            .filter(Boolean)
                            .join(" · ")}
                    </span>
                    {delivery.status === "failed" ? (
                      <button
                        type="button"
                        disabled={retryingDeliveryId === delivery.id}
                        onClick={() => void handleRetryDelivery(delivery.id)}
                        className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                      >
                        {retryingDeliveryId === delivery.id ? "Retrying…" : "Retry"}
                      </button>
                    ) : null}
                  </div>
                  {delivery.status !== "blocked" && delivery.error ? (
                    <p className="text-xs text-record" role="alert">
                      {delivery.error}
                    </p>
                  ) : null}
                </li>
              ))}
            </ul>
          )}
        </div>
      </fieldset>
    </div>
  );
}
