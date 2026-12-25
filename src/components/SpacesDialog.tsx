import { useEffect, useState } from "react";
import { useAppStore } from "../stores/appStore";
import { useSpacesStore } from "../stores/spacesStore";
import { useWorkflowStore } from "../stores/workflowStore";
import type { Space } from "../types/ipc";
import { Dialog } from "./Dialog";
import { formatMeetingCount } from "./SpeakerPicker";

const SMALL_BUTTON =
  "rounded-control border border-line bg-paper px-2 py-0.5 text-xs text-ink hover:bg-rail disabled:opacity-40";

function SpaceRow({ space, hasSpacesBelow }: { space: Space; hasSpacesBelow: boolean }) {
  const recipes = useWorkflowStore((s) => s.recipes);
  const rename = useSpacesStore((s) => s.rename);
  const remove = useSpacesStore((s) => s.remove);
  const setDefaultRecipe = useSpacesStore((s) => s.setDefaultRecipe);
  const setConfirmDialog = useAppStore((s) => s.setConfirmDialog);

  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(space.name);
  const [busy, setBusy] = useState(false);
  const selectId = `space-recipe-${space.path}`;
  const renameId = `space-rename-${space.path}`;

  const commitRename = async () => {
    if (busy || !draft.trim()) return;
    setBusy(true);
    const ok = await rename(space.path, draft);
    setBusy(false);
    if (ok) setRenaming(false);
  };

  // Kept when a recipe is gone, so a saved choice is never changed by looking at it.
  const recipeKnown =
    space.default_recipe_id === null || recipes.some((r) => r.id === space.default_recipe_id);

  return (
    <li className="space-y-2 rounded-control border border-line bg-paper p-3">
      {renaming ? (
        <div className="flex items-center gap-2">
          <label htmlFor={renameId} className="sr-only">
            New name for {space.path}
          </label>
          <input
            id={renameId}
            type="text"
            value={draft}
            autoFocus
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void commitRename();
              } else if (e.key === "Escape") {
                // Closes the form, not the whole dialog.
                e.preventDefault();
                e.stopPropagation();
                setRenaming(false);
              }
            }}
            className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink"
          />
          <button
            type="button"
            disabled={busy || !draft.trim()}
            onClick={() => void commitRename()}
            className={SMALL_BUTTON}
          >
            Save
          </button>
          <button type="button" onClick={() => setRenaming(false)} className={SMALL_BUTTON}>
            Cancel
          </button>
        </div>
      ) : (
        <div className="space-y-0.5">
          <p className="truncate text-sm font-medium text-ink">{space.path}</p>
          <p className="text-xs tabular-nums text-muted">{formatMeetingCount(space.meetings)}</p>
        </div>
      )}

      {!renaming ? (
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => {
              setDraft(space.name);
              setRenaming(true);
            }}
            className={SMALL_BUTTON}
          >
            Rename
          </button>
          {space.meetings === 0 && !hasSpacesBelow ? (
            <button
              type="button"
              onClick={() =>
                setConfirmDialog({
                  title: `Delete "${space.path}"?`,
                  body: "Deletes the empty folder. A folder that holds other files is kept.",
                  confirmLabel: "Delete",
                  onConfirm: async () => {
                    await remove(space.path);
                  },
                })
              }
              className={`${SMALL_BUTTON} text-record`}
            >
              Delete
            </button>
          ) : null}
        </div>
      ) : null}

      <div className="flex items-center gap-2">
        <label htmlFor={selectId} className="shrink-0 text-xs text-muted">
          Recipe to start with
        </label>
        <select
          id={selectId}
          value={space.default_recipe_id ?? ""}
          onChange={(e) => void setDefaultRecipe(space.path, e.target.value || null)}
          className="w-full min-w-0 rounded-control border border-line bg-paper px-2 py-1 text-xs text-ink"
        >
          <option value="">None</option>
          {!recipeKnown && space.default_recipe_id ? (
            <option value={space.default_recipe_id}>{space.default_recipe_id}</option>
          ) : null}
          {recipes.map((recipe) => (
            <option key={recipe.id} value={recipe.id}>
              {recipe.name}
            </option>
          ))}
        </select>
      </div>
    </li>
  );
}

export function SpacesDialog() {
  const spaces = useSpacesStore((s) => s.spaces);
  const error = useSpacesStore((s) => s.error);
  const load = useSpacesStore((s) => s.load);
  const create = useSpacesStore((s) => s.create);
  const clearError = useSpacesStore((s) => s.clearError);
  const loadRecipes = useWorkflowStore((s) => s.loadRecipes);
  const setSpacesDialogOpen = useAppStore((s) => s.setSpacesDialogOpen);

  const [newPath, setNewPath] = useState("");
  const [creating, setCreating] = useState(false);

  useEffect(() => {
    clearError();
    void load();
    void loadRecipes();
  }, [clearError, load, loadRecipes]);

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (creating || !newPath.trim()) return;
    setCreating(true);
    const created = await create(newPath);
    setCreating(false);
    if (created) setNewPath("");
  };

  return (
    <Dialog
      title="Spaces"
      description="Each Space is a folder in your vault."
      onClose={() => setSpacesDialogOpen(false)}
      footer={
        <div className="space-y-2">
          <form onSubmit={(e) => void handleCreate(e)} className="space-y-1">
            <label htmlFor="new-space-path" className="block text-xs font-medium text-ink">
              New Space
            </label>
            <div className="flex items-center gap-2">
              <input
                id="new-space-path"
                type="text"
                value={newPath}
                onChange={(e) => setNewPath(e.target.value)}
                placeholder="Clients/Acme"
                className="min-w-0 flex-1 rounded-control border border-line bg-paper px-2.5 py-1 text-sm text-ink placeholder:text-muted"
              />
              <button
                type="submit"
                disabled={creating || !newPath.trim()}
                className="shrink-0 rounded-control border border-line bg-paper px-3 py-1 text-xs text-ink hover:bg-rail disabled:opacity-40"
              >
                {creating ? "Creating…" : "Create"}
              </button>
            </div>
            <p className="text-xs text-muted">Changes here are saved at once.</p>
          </form>
          {error ? (
            <p className="text-xs text-record" role="alert">
              {error}
            </p>
          ) : null}
        </div>
      }
    >
      <div className="space-y-4">
        {spaces.length === 0 ? (
          <p className="text-xs text-muted">
            No Spaces yet. Create one below, or make a folder in your vault.
          </p>
        ) : (
          <ul className="space-y-2">
            {spaces.map((space) => (
              <SpaceRow
                key={space.path}
                space={space}
                hasSpacesBelow={spaces.some((s) => s.path.startsWith(`${space.path}/`))}
              />
            ))}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
