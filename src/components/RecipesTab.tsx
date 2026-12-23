import { useEffect, useMemo, useRef, useState } from "react";
import {
  ENHANCED_MARKDOWN_CLASS,
  PLAIN_TEXT_CITATIONS_CLASS,
  renderEnhancedMarkdown,
  renderPlainTextWithCitations,
} from "../lib/citations";
import { copyToClipboard } from "../lib/clipboard";
import { formatMeetingDate } from "../lib/time";
import { useAppStore } from "../stores/appStore";
import { usePlayerStore } from "../stores/playerStore";
import { useWorkflowStore } from "../stores/workflowStore";
import {
  RECIPE_INSTRUCTIONS_MAX_CHARS,
  RECIPE_NAME_MAX_CHARS,
  type Recipe,
  type RecipeFormat,
  type RecipeRun,
} from "../types/ipc";
import { CopyMenu } from "./CopyMenu";

function copyLabelForFormat(format: RecipeFormat): string {
  switch (format) {
    case "markdown":
      return "Copy Markdown";
    case "plain_text":
      return "Copy text";
    case "json":
      return "Copy JSON";
  }
}

function prettyJson(raw: string): string {
  try {
    return JSON.stringify(JSON.parse(raw), null, 2);
  } catch {
    return raw;
  }
}

function RecipeRunOutput({
  run,
  onPlayMs,
}: {
  run: RecipeRun;
  onPlayMs: (ms: number) => void;
}) {
  const html = useMemo(() => {
    if (run.output_format === "markdown") {
      return renderEnhancedMarkdown(run.output);
    }
    if (run.output_format === "plain_text") {
      return renderPlainTextWithCitations(run.output);
    }
    return "";
  }, [run.output, run.output_format]);

  if (run.output_format === "json") {
    return (
      <pre className="overflow-x-auto rounded-control border border-line bg-rail p-3 font-mono text-xs text-ink">
        {prettyJson(run.output)}
      </pre>
    );
  }

  const handleClick = (event: React.MouseEvent<HTMLDivElement>) => {
    const target = event.target;
    if (!(target instanceof Element)) return;

    if (target.closest("a")) {
      event.preventDefault();
      return;
    }

    const citation = target.closest("button.citation");
    if (citation instanceof HTMLButtonElement) {
      const msRaw = citation.getAttribute("data-ms");
      if (msRaw !== null) {
        const ms = Number.parseInt(msRaw, 10);
        if (Number.isFinite(ms) && ms >= 0) {
          onPlayMs(ms);
        }
      }
    }
  };

  return (
    <div onClick={handleClick}>
      <div
        className={
          run.output_format === "markdown" ? ENHANCED_MARKDOWN_CLASS : PLAIN_TEXT_CITATIONS_CLASS
        }
        dangerouslySetInnerHTML={{ __html: html }}
      />
    </div>
  );
}

export function RecipesTab() {
  const activeMeeting = useAppStore((s) => s.activeMeeting);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);
  const openSettings = useAppStore((s) => s.openSettings);
  const announce = useAppStore((s) => s.announce);
  const playFrom = usePlayerStore((s) => s.playFrom);

  const recipes = useWorkflowStore((s) => s.recipes);
  const recipeError = useWorkflowStore((s) => s.recipeError);
  const runs = useWorkflowStore((s) => s.runs);
  const loadingRuns = useWorkflowStore((s) => s.loadingRuns);
  const runningRecipe = useWorkflowStore((s) => s.runningRecipe);
  const runError = useWorkflowStore((s) => s.runError);
  const webhooks = useWorkflowStore((s) => s.webhooks);
  const loadRecipes = useWorkflowStore((s) => s.loadRecipes);
  const loadRecipeRuns = useWorkflowStore((s) => s.loadRecipeRuns);
  const loadWebhooks = useWorkflowStore((s) => s.loadWebhooks);
  const runRecipe = useWorkflowStore((s) => s.runRecipe);
  const createRecipe = useWorkflowStore((s) => s.createRecipe);
  const updateRecipe = useWorkflowStore((s) => s.updateRecipe);
  const deleteRecipe = useWorkflowStore((s) => s.deleteRecipe);
  const deleteRecipeRun = useWorkflowStore((s) => s.deleteRecipeRun);
  const sendWebhook = useWorkflowStore((s) => s.sendWebhook);

  const [selectedRecipeId, setSelectedRecipeId] = useState("");

  // Per-run copy and webhook send UI state
  const [copiedRunId, setCopiedRunId] = useState<string | null>(null);
  const [copyErrorByRun, setCopyErrorByRun] = useState<Record<string, string>>({});
  const [sendingPickerRunId, setSendingPickerRunId] = useState<string | null>(null);
  const [selectedWebhookId, setSelectedWebhookId] = useState("");
  const [sendingRunId, setSendingRunId] = useState<string | null>(null);
  const [sendStatusByRun, setSendStatusByRun] = useState<Record<string, string>>({});
  const [sendErrorByRun, setSendErrorByRun] = useState<Record<string, string>>({});

  // Custom recipe editor state
  const [editorMode, setEditorMode] = useState<"closed" | "create" | "edit">("closed");
  const [editingRecipeId, setEditingRecipeId] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState("");
  const [instructionsDraft, setInstructionsDraft] = useState("");
  const [formatDraft, setFormatDraft] = useState<RecipeFormat>("markdown");
  const [savingRecipe, setSavingRecipe] = useState(false);

  const timersRef = useRef<number[]>([]);

  useEffect(() => {
    void loadRecipes();
    void loadWebhooks();
  }, [loadRecipes, loadWebhooks]);

  useEffect(() => {
    if (!activeMeeting?.id) return;
    void loadRecipeRuns(activeMeeting.id);
    setSendingPickerRunId(null);
    setSendStatusByRun({});
    setSendErrorByRun({});
  }, [activeMeeting?.id, loadRecipeRuns]);

  useEffect(() => {
    return () => {
      for (const timer of timersRef.current) {
        window.clearTimeout(timer);
      }
      timersRef.current = [];
    };
  }, []);

  const builtInRecipes = useMemo(() => recipes.filter((r) => r.built_in), [recipes]);
  const customRecipes = useMemo(() => recipes.filter((r) => !r.built_in), [recipes]);

  useEffect(() => {
    if (recipes.length === 0) {
      setSelectedRecipeId("");
      return;
    }
    if (!recipes.some((r) => r.id === selectedRecipeId)) {
      setSelectedRecipeId((builtInRecipes[0] ?? recipes[0])!.id);
    }
  }, [recipes, builtInRecipes, selectedRecipeId]);

  useEffect(() => {
    if (webhooks.length > 0 && !webhooks.some((w) => w.id === selectedWebhookId)) {
      setSelectedWebhookId(webhooks[0]!.id);
    }
  }, [webhooks, selectedWebhookId]);

  if (!activeMeeting) {
    return null;
  }

  const isLocalOnlyMeeting = activeMeeting.local_only;

  const handleCopyRun = async (run: RecipeRun) => {
    setCopyErrorByRun((prev) => {
      const next = { ...prev };
      delete next[run.id];
      return next;
    });
    const ok = await copyToClipboard(run.output);
    if (ok) {
      setCopiedRunId(run.id);
      announce("Copied");
      const id = window.setTimeout(() => {
        setCopiedRunId((curr) => (curr === run.id ? null : curr));
      }, 2000);
      timersRef.current.push(id);
    } else {
      setCopyErrorByRun((prev) => ({
        ...prev,
        [run.id]: "Could not copy output to the clipboard.",
      }));
    }
  };

  const handleSendToWebhook = async (run: RecipeRun) => {
    if (isLocalOnlyMeeting || !selectedWebhookId || sendingRunId) return;
    setSendingRunId(run.id);
    setSendErrorByRun((prev) => {
      const next = { ...prev };
      delete next[run.id];
      return next;
    });
    setSendStatusByRun((prev) => {
      const next = { ...prev };
      delete next[run.id];
      return next;
    });

    try {
      const { delivery, error } = await sendWebhook(selectedWebhookId, activeMeeting.id, run.id);
      if (error) {
        setSendErrorByRun((prev) => ({ ...prev, [run.id]: error }));
      } else if (delivery) {
        const target = webhooks.find((w) => w.id === selectedWebhookId);
        setSendStatusByRun((prev) => ({
          ...prev,
          [run.id]: target ? `Sent to ${target.name}.` : "Sent to webhook.",
        }));
        setSendingPickerRunId(null);
      }
    } finally {
      setSendingRunId(null);
    }
  };

  const openCreateRecipe = () => {
    setEditorMode("create");
    setEditingRecipeId(null);
    setNameDraft("");
    setInstructionsDraft("");
    setFormatDraft("markdown");
  };

  const openEditRecipe = (recipe: Recipe) => {
    setEditorMode("edit");
    setEditingRecipeId(recipe.id);
    setNameDraft(recipe.name);
    setInstructionsDraft(recipe.instructions);
    setFormatDraft(recipe.output_format);
  };

  const closeRecipeEditor = () => {
    setEditorMode("closed");
    setEditingRecipeId(null);
  };

  const handleSaveRecipe = async (e: React.FormEvent) => {
    e.preventDefault();
    if (savingRecipe || !nameDraft.trim() || !instructionsDraft.trim()) return;
    setSavingRecipe(true);
    try {
      const draft = {
        name: nameDraft.trim(),
        instructions: instructionsDraft.trim(),
        output_format: formatDraft,
      };
      if (editorMode === "create") {
        const created = await createRecipe(draft);
        if (created) {
          setSelectedRecipeId(created.id);
          closeRecipeEditor();
        }
      } else if (editorMode === "edit" && editingRecipeId) {
        const updated = await updateRecipe(editingRecipeId, draft);
        if (updated) {
          closeRecipeEditor();
        }
      }
    } finally {
      setSavingRecipe(false);
    }
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5 lg:px-16">
      <div className="max-w-2xl space-y-6">
        <section className="space-y-2">
          <div className="flex flex-wrap items-end gap-2">
            <div className="min-w-48 flex-1 space-y-1">
              <label htmlFor="recipe-select" className="block text-xs font-medium text-muted">
                Recipe
              </label>
              <select
                id="recipe-select"
                value={selectedRecipeId}
                onChange={(e) => setSelectedRecipeId(e.target.value)}
                disabled={recipes.length === 0 || runningRecipe}
                className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink disabled:opacity-40"
              >
                {builtInRecipes.length > 0 ? (
                  <optgroup label="Built-in">
                    {builtInRecipes.map((r) => (
                      <option key={r.id} value={r.id}>
                        {r.name}
                      </option>
                    ))}
                  </optgroup>
                ) : null}
                {customRecipes.length > 0 ? (
                  <optgroup label="Your recipes">
                    {customRecipes.map((r) => (
                      <option key={r.id} value={r.id}>
                        {r.name}
                      </option>
                    ))}
                  </optgroup>
                ) : null}
              </select>
            </div>
            <button
              type="button"
              disabled={!selectedRecipeId || runningRecipe}
              onClick={() => void runRecipe(activeMeeting.id, selectedRecipeId)}
              className="rounded-control bg-ink px-3.5 py-1.5 text-sm font-medium text-paper hover:opacity-90 disabled:opacity-50"
            >
              {runningRecipe ? "Running…" : "Run recipe"}
            </button>
          </div>

          {runError ? (
            <p className="text-xs text-record" role="alert">
              {runError}
            </p>
          ) : null}
        </section>

        <section className="space-y-3 border-t border-line pt-4">
          <h2 className="text-xs font-medium text-muted">Past runs</h2>
          {loadingRuns && runs.length === 0 ? (
            <p className="text-xs text-muted">Loading recipe outputs…</p>
          ) : runs.length === 0 ? (
            <p className="text-xs text-muted">
              No recipe outputs yet. Choose a recipe above and run it on this meeting.
            </p>
          ) : (
            <ul className="space-y-4">
              {runs.map((run) => {
                const pickerOpen = sendingPickerRunId === run.id;
                return (
                  <li
                    key={run.id}
                    className="space-y-3 rounded-control border border-line bg-paper p-4"
                  >
                    <div className="flex flex-wrap items-baseline justify-between gap-2 border-b border-line pb-2">
                      <h3 className="text-sm font-medium text-ink">{run.recipe_name}</h3>
                      <p className="text-xs tabular-nums text-muted">
                        {formatMeetingDate(run.created_at)} · {run.llm_provider} · {run.llm_model}
                      </p>
                    </div>

                    <RecipeRunOutput
                      run={run}
                      onPlayMs={(ms) => playFrom(activeMeeting.id, ms, null)}
                    />

                    <div className="space-y-2 border-t border-line pt-2.5">
                      {run.output_format === "markdown" ? (
                        <CopyMenu
                          meetingId={activeMeeting.id}
                          source={{ kind: "recipe_run", run_id: run.id }}
                          extraActions={
                            <>
                              <button
                                type="button"
                                disabled={isLocalOnlyMeeting}
                                onClick={() =>
                                  setSendingPickerRunId((curr) => (curr === run.id ? null : run.id))
                                }
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                              >
                                Send to webhook
                              </button>

                              <button
                                type="button"
                                onClick={() =>
                                  setConfirmDialog({
                                    title: `Delete "${run.recipe_name}" output?`,
                                    body: "This permanently deletes this saved recipe output. Your meeting notes stay untouched.",
                                    confirmLabel: "Delete output",
                                    destructive: true,
                                    onConfirm: async () => {
                                      await deleteRecipeRun(run.id);
                                    },
                                  })
                                }
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                              >
                                Delete
                              </button>
                            </>
                          }
                        />
                      ) : (
                        <div className="flex flex-wrap items-center gap-1.5">
                          <button
                            type="button"
                            onClick={() => void handleCopyRun(run)}
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                          >
                            {copiedRunId === run.id
                              ? "Copied"
                              : copyLabelForFormat(run.output_format)}
                          </button>

                          <button
                            type="button"
                            disabled={isLocalOnlyMeeting}
                            onClick={() =>
                              setSendingPickerRunId((curr) => (curr === run.id ? null : run.id))
                            }
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                          >
                            Send to webhook
                          </button>

                          <button
                            type="button"
                            onClick={() =>
                              setConfirmDialog({
                                title: `Delete "${run.recipe_name}" output?`,
                                body: "This permanently deletes this saved recipe output. Your meeting notes stay untouched.",
                                confirmLabel: "Delete output",
                                destructive: true,
                                onConfirm: async () => {
                                  await deleteRecipeRun(run.id);
                                },
                              })
                            }
                            className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                          >
                            Delete
                          </button>
                        </div>
                      )}

                      {isLocalOnlyMeeting ? (
                        <p className="text-xs text-muted">
                          Local-Only meetings never leave this Mac.
                        </p>
                      ) : null}

                      {!isLocalOnlyMeeting && pickerOpen ? (
                        <div className="rounded-control border border-line bg-rail p-2.5 text-xs">
                          {webhooks.length === 0 ? (
                            <div className="flex items-center justify-between gap-2">
                              <span className="text-muted">No webhooks configured.</span>
                              <button
                                type="button"
                                onClick={() => openSettings("integrations")}
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                              >
                                Open Settings
                              </button>
                            </div>
                          ) : (
                            <div className="flex flex-wrap items-center gap-2">
                              <label htmlFor={`webhook-pick-${run.id}`} className="text-muted">
                                Webhook
                              </label>
                              <select
                                id={`webhook-pick-${run.id}`}
                                value={selectedWebhookId}
                                onChange={(e) => setSelectedWebhookId(e.target.value)}
                                className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
                              >
                                {webhooks.map((w) => (
                                  <option key={w.id} value={w.id}>
                                    {w.name}
                                    {w.enabled ? "" : " (Off)"}
                                  </option>
                                ))}
                              </select>
                              <button
                                type="button"
                                disabled={!selectedWebhookId || sendingRunId === run.id}
                                onClick={() => void handleSendToWebhook(run)}
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40"
                              >
                                {sendingRunId === run.id ? "Sending…" : "Send"}
                              </button>
                              <button
                                type="button"
                                onClick={() => setSendingPickerRunId(null)}
                                className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                              >
                                Cancel
                              </button>
                            </div>
                          )}
                        </div>
                      ) : null}

                      {copyErrorByRun[run.id] ? (
                        <p className="text-xs text-record" role="alert">
                          {copyErrorByRun[run.id]}
                        </p>
                      ) : null}
                      {sendErrorByRun[run.id] ? (
                        <p className="text-xs text-record" role="alert">
                          {sendErrorByRun[run.id]}
                        </p>
                      ) : null}
                      {sendStatusByRun[run.id] ? (
                        <p className="text-xs text-muted" role="status">
                          {sendStatusByRun[run.id]}
                        </p>
                      ) : null}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        <section className="space-y-3 border-t border-line pt-4">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-xs font-medium text-muted">Your recipes</h2>
            {editorMode === "closed" ? (
              <button
                type="button"
                onClick={openCreateRecipe}
                className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
              >
                New recipe
              </button>
            ) : null}
          </div>

          {recipeError ? (
            <p className="text-xs text-record" role="alert">
              {recipeError}
            </p>
          ) : null}

          {customRecipes.length === 0 && editorMode === "closed" ? (
            <p className="text-xs text-muted">
              No custom recipes yet. Create one to run your own prompt on any meeting.
            </p>
          ) : null}

          {customRecipes.length > 0 ? (
            <ul className="space-y-2">
              {customRecipes.map((recipe) => (
                <li
                  key={recipe.id}
                  className="flex items-center justify-between gap-2 rounded-control border border-line bg-paper px-3 py-2"
                >
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-sm font-medium text-ink">{recipe.name}</p>
                    <p className="text-xs text-muted">{recipe.output_format.replace("_", " ")}</p>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => openEditRecipe(recipe)}
                      className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail"
                    >
                      Edit
                    </button>
                    <button
                      type="button"
                      onClick={() =>
                        setConfirmDialog({
                          title: `Delete recipe "${recipe.name}"?`,
                          body: "Deleting this recipe removes it from your list. Past outputs from it stay on their meetings.",
                          confirmLabel: "Delete recipe",
                          destructive: true,
                          onConfirm: async () => {
                            await deleteRecipe(recipe.id);
                          },
                        })
                      }
                      className="rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-record hover:bg-rail"
                    >
                      Delete
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          ) : null}

          {editorMode !== "closed" ? (
            <form
              onSubmit={(e) => void handleSaveRecipe(e)}
              className="space-y-3 rounded-control border border-line bg-paper p-3"
            >
              <p className="text-xs font-medium text-ink">
                {editorMode === "create" ? "New recipe" : "Edit recipe"}
              </p>

              <div className="space-y-1">
                <label htmlFor="recipe-name-input" className="block text-xs text-muted">
                  Name
                </label>
                <input
                  id="recipe-name-input"
                  type="text"
                  maxLength={RECIPE_NAME_MAX_CHARS}
                  value={nameDraft}
                  onChange={(e) => setNameDraft(e.target.value)}
                  placeholder="Follow-up email"
                  className="w-full rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
                />
              </div>

              <div className="space-y-1">
                <div className="flex items-baseline justify-between gap-2">
                  <label htmlFor="recipe-instructions-input" className="block text-xs text-muted">
                    Instructions
                  </label>
                  <span className="text-xs tabular-nums text-muted">
                    {instructionsDraft.length} / {RECIPE_INSTRUCTIONS_MAX_CHARS}
                  </span>
                </div>
                <textarea
                  id="recipe-instructions-input"
                  rows={5}
                  maxLength={RECIPE_INSTRUCTIONS_MAX_CHARS}
                  value={instructionsDraft}
                  onChange={(e) => setInstructionsDraft(e.target.value)}
                  placeholder="Describe what to extract or write from this meeting…"
                  className="w-full rounded-control border border-line bg-paper px-2.5 py-1.5 text-sm text-ink placeholder:text-muted"
                />
              </div>

              <div className="space-y-1">
                <label htmlFor="recipe-format-select" className="block text-xs text-muted">
                  Output format
                </label>
                <select
                  id="recipe-format-select"
                  value={formatDraft}
                  onChange={(e) => setFormatDraft(e.target.value as RecipeFormat)}
                  className="rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink"
                >
                  <option value="markdown">Markdown</option>
                  <option value="plain_text">Plain text</option>
                  <option value="json">JSON</option>
                </select>
              </div>

              <div className="flex items-center gap-2">
                <button
                  type="submit"
                  disabled={savingRecipe || !nameDraft.trim() || !instructionsDraft.trim()}
                  className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
                >
                  {savingRecipe ? "Saving…" : "Save recipe"}
                </button>
                <button
                  type="button"
                  onClick={closeRecipeEditor}
                  className="rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail"
                >
                  Cancel
                </button>
              </div>
            </form>
          ) : null}
        </section>
      </div>
    </div>
  );
}
