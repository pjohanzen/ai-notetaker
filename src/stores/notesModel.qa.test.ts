import { describe, expect, it, vi } from "vitest";
import type { Meeting, MeetingDetail, Settings } from "../types/ipc";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => `asset://localhost/${path}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { useAppStore } from "./appStore";
import { useRecordingStore } from "./recordingStore";

const BASE_SETTINGS: Settings = {
  vault_path: "/vault",
  stt_model: "nova-3",
  llm_provider: "anthropic",
  llm_base_url: null,
  llm_model: "claude-sonnet-4-5",
  audio_retention: "days_14",
  privacy_mode: "cloud_fast",
  whisper_model: "whisper_base",
  embedding_provider: "none",
  embedding_base_url: null,
  embedding_model: "",
  mcp_allow_local_only: false,
  voice_strictness: "balanced",
  copilot_enabled: false,
  tray_enabled: true,
  keep_running_in_tray: false,
  meeting_detection_enabled: true,
  global_hotkey: null,
  stt_language: null,
  echo_suppression: false,
  disclosure_notice:
    "I'm using a local AI note taker for this call. Let me know if you'd prefer I turn it off.",
  inbox_enabled: false,
  inbox_path: null,
  inbox_space: "",
  inbox_local_only: false,
  inbox_after_import: "leave",
};

function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function makeMeeting(id: string, seq: number, status: Meeting["status"] = "ready"): Meeting {
  return {
    id,
    title: `Meeting ${id}`,
    created_at: `2026-01-05T09:${String(seq).padStart(2, "0")}:00Z`,
    duration_sec: 60,
    audio_path: `/tmp/${id}.m4a`,
    audio_expires_at: null,
    status,
    vault_path: `/vault/${id}.md`,
    local_only: false,
    space: "",
    audio_layout: "me_others",
  };
}

interface DiskFile {
  meeting: Meeting;
  rawNotes: string;
  enhancedNotes: string | null;
  deleted: boolean;
}

interface PendingOp {
  id: number;
  label: string;
  kind: string;
  execute: (allowRandomFailure: boolean) => void;
}

interface FailureReport {
  seed: number;
  rule: string;
  detail: string;
  steps: string[];
}

function extractOwnerId(text: string): string | null {
  const m = /^(?:typed|init|outside):([^:]+):/.exec(text);
  return m ? m[1]! : null;
}

/** Enough for the longest chain of queued saves: nobody can type between two promise callbacks. */
async function flushMicrotasks(rounds = 200): Promise<void> {
  for (let i = 0; i < rounds; i++) {
    await Promise.resolve();
  }
}

async function runSequence(seed: number, stepCount: number): Promise<FailureReport | null> {
  const rand = mulberry32(seed);
  const pick = <T,>(arr: T[]): T => arr[Math.floor(rand() * arr.length)]!;
  const chance = (p: number): boolean => rand() < p;

  invokeMock.mockReset();
  useAppStore.getState().resetForTests();

  const files = new Map<string, DiskFile>();
  let meetingSeq = 0;
  for (const id of ["m1", "m2", "m3"]) {
    meetingSeq += 1;
    files.set(id, {
      meeting: makeMeeting(id, meetingSeq),
      rawNotes: `init:${id}:0`,
      enhancedNotes: null,
      deleted: false,
    });
  }

  let recordingMeetingId: string | null = null;
  let opSeq = 0;
  let typeSeq = 0;
  let outsideSeq = 0;
  let windowClosed = false;
  let windowCloseAllowedByLeaveAnyway = false;

  const pendingOps: PendingOp[] = [];
  const steps: string[] = [];
  let violation: FailureReport | null = null;

  // Oracle tracking:
  // Rule 1: latest typed text per meeting not yet saved to disk and not discarded by
  // Reload / Leave without saving / Delete.
  const unsavedTyped = new Map<string, string>();
  // Rule 3: outside edit currently on disk that has neither been loaded into the editor
  // nor authorized for overwrite by "Keep mine".
  const protectedOutside = new Map<string, string>();
  // If the user clicked "Keep mine" on meeting m, record how many keepMine calls are authorized
  // (or which outside text was on disk when clicked).
  const keepMineAuthorized = new Map<string, number>();

  const fail = (rule: string, detail: string) => {
    if (!violation) {
      violation = { seed, rule, detail, steps: [...steps] };
    }
  };

  const makeDetailFromFile = (f: DiskFile): MeetingDetail => ({
    meeting: { ...f.meeting },
    raw_notes: f.rawNotes,
    enhanced_notes: f.enhancedNotes,
    segments: [],
    anchors: [],
    speakers: [],
    attendees: [],
    enhanced_origins: [],
  });

  const enqueue = (label: string, kind: string, execute: (allowRandomFailure: boolean) => void) => {
    opSeq += 1;
    pendingOps.push({ id: opSeq, label: `#${opSeq}:${label}`, kind, execute });
  };

  invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
    if (cmd === "list_commitments" || cmd === "list_speakers" || cmd === "list_models") {
      return Promise.resolve([]);
    }
    if (cmd === "list_meetings") {
      return new Promise<Meeting[]>((resolve, reject) => {
        enqueue("list_meetings", cmd, (allowFail) => {
          if (allowFail && chance(0.1)) {
            reject({ kind: "storage", message: "list failed" });
            return;
          }
          resolve(
            [...files.values()].filter((f) => !f.deleted).map((f) => ({ ...f.meeting })),
          );
        });
      });
    }
    if (cmd === "get_meeting") {
      const id = String(args?.id ?? "");
      return new Promise<MeetingDetail>((resolve, reject) => {
        enqueue(`get_meeting(${id})`, cmd, (allowFail) => {
          const f = files.get(id);
          if (!f || f.deleted) {
            reject({ kind: "not_found", message: `Meeting ${id} not found` });
            return;
          }
          if (allowFail && chance(0.15)) {
            reject({ kind: "storage", message: `Read failed for ${id}` });
            return;
          }
          resolve(makeDetailFromFile(f));
        });
      });
    }
    if (cmd === "save_raw_notes") {
      const id = String(args?.id ?? "");
      const rawNotes = String(args?.rawNotes ?? "");
      const baseRawNotes =
        args?.baseRawNotes === undefined || args?.baseRawNotes === null
          ? null
          : String(args.baseRawNotes);

      // Rule 2 check at invocation time: never even attempt to save another meeting's text.
      const owner = extractOwnerId(rawNotes);
      if (owner !== null && owner !== id) {
        fail("Rule 2", `save_raw_notes(${id}) received text belonging to ${owner}: "${rawNotes}"`);
      }

      return new Promise<void>((resolve, reject) => {
        enqueue(
          `disk:save_raw_notes(${id}, raw="${rawNotes}", base=${baseRawNotes === null ? "null" : `"${baseRawNotes}"`})`,
          cmd,
          (allowFail) => {
            const f = files.get(id);
            let err: { kind: string; message: string } | null = null;
            if (!f || f.deleted) {
              err = { kind: "not_found", message: `File ${id} missing` };
            } else {
              const normalizedRaw = rawNotes.replace(/\r\n/g, "\n");
              if (baseRawNotes !== null && baseRawNotes.replace(/\r\n/g, "\n") !== f.rawNotes) {
                err = {
                  kind: "conflict",
                  message: "This meeting's notes were changed in another app.",
                };
              } else if (allowFail && chance(0.2)) {
                err = { kind: "storage", message: "Disk full" };
              } else {
                // Rule 3 check: are we overwriting a protected outside edit without Keep mine?
                const outside = protectedOutside.get(id);
                if (outside !== undefined && f.rawNotes === outside && normalizedRaw !== outside) {
                  const keepCount = keepMineAuthorized.get(id) ?? 0;
                  if (baseRawNotes === null && keepCount > 0) {
                    keepMineAuthorized.set(id, keepCount - 1);
                    protectedOutside.delete(id);
                  } else if (baseRawNotes === outside) {
                    // User already loaded the outside edit as base and edited on top of it.
                    protectedOutside.delete(id);
                  } else {
                    fail(
                      "Rule 3",
                      `save_raw_notes(${id}) overwrote outside edit "${outside}" with "${normalizedRaw}" (base=${String(baseRawNotes)}, keepCount=${keepCount})`,
                    );
                  }
                } else if (baseRawNotes === null && (keepMineAuthorized.get(id) ?? 0) > 0) {
                  keepMineAuthorized.set(id, (keepMineAuthorized.get(id) ?? 1) - 1);
                }

                f.rawNotes = normalizedRaw;
                if (unsavedTyped.get(id) === normalizedRaw) {
                  unsavedTyped.delete(id);
                }
              }
            }

            // Phase 2: deliver IPC reply later (or immediately half the time)
            if (allowFail && chance(0.5)) {
              enqueue(`reply:save_raw_notes(${id}, ${err ? err.kind : "ok"})`, "reply", () => {
                if (err) reject(err);
                else resolve(undefined);
              });
            } else {
              if (err) reject(err);
              else resolve(undefined);
            }
          },
        );
      });
    }
    if (cmd === "start_recording") {
      return new Promise<Meeting>((resolve, reject) => {
        enqueue("start_recording", cmd, (allowFail) => {
          if (recordingMeetingId !== null) {
            reject({ kind: "busy", message: "Already recording" });
            return;
          }
          if (allowFail && chance(0.2)) {
            reject(
              chance(0.5)
                ? { kind: "microphone_denied", message: "Mic denied" }
                : { kind: "audio", message: "Audio device failed" },
            );
            return;
          }
          meetingSeq += 1;
          const id = `rec-${meetingSeq}`;
          const m = makeMeeting(id, meetingSeq, "recording");
          files.set(id, { meeting: m, rawNotes: "", enhancedNotes: null, deleted: false });
          recordingMeetingId = id;
          resolve({ ...m });
        });
      });
    }
    if (cmd === "stop_recording") {
      return new Promise<Meeting>((resolve, reject) => {
        enqueue("stop_recording", cmd, (allowFail) => {
          if (recordingMeetingId === null) {
            reject({ kind: "invalid_input", message: "Not recording" });
            return;
          }
          if (allowFail && chance(0.15)) {
            reject({ kind: "audio", message: "Stop failed" });
            return;
          }
          const f = files.get(recordingMeetingId)!;
          recordingMeetingId = null;
          f.meeting = { ...f.meeting, status: "ready" };
          resolve({ ...f.meeting });
        });
      });
    }
    if (cmd === "delete_meeting") {
      const id = String(args?.id ?? "");
      return new Promise<void>((resolve, reject) => {
        enqueue(`delete_meeting(${id})`, cmd, (allowFail) => {
          const f = files.get(id);
          if (!f || f.deleted) {
            reject({ kind: "not_found", message: "Already deleted" });
            return;
          }
          if (allowFail && chance(0.1)) {
            reject({ kind: "storage", message: "Delete failed" });
            return;
          }
          f.deleted = true;
          if (recordingMeetingId === id) recordingMeetingId = null;
          unsavedTyped.delete(id);
          protectedOutside.delete(id);
          resolve(undefined);
        });
      });
    }
    if (cmd === "enhance_notes") {
      const id = String(args?.id ?? "");
      return new Promise<MeetingDetail>((resolve, reject) => {
        enqueue(`enhance_notes(${id})`, cmd, (allowFail) => {
          const f = files.get(id);
          if (!f || f.deleted) {
            reject({ kind: "not_found", message: "Missing" });
            return;
          }
          if (allowFail && chance(0.2)) {
            reject({ kind: "llm", message: "LLM failed" });
            return;
          }
          f.enhancedNotes = `Enhanced ${id}`;
          resolve(makeDetailFromFile(f));
        });
      });
    }
    return Promise.resolve(undefined);
  });

  // Initial state: m1 is open and clean.
  const m1 = files.get("m1")!;
  const initialMeetings = [...files.values()].map((f) => ({ ...f.meeting }));
  useAppStore.setState({
    bootstrapped: true,
    settings: { ...BASE_SETTINGS },
    meetings: initialMeetings,
    activeMeetingId: "m1",
    activeMeeting: { ...m1.meeting },
    rawNotes: m1.rawNotes,
    savedRawNotes: m1.rawNotes,
    isDirty: false,
    externalConflict: false,
    notesVersion: 0,
  });

  const checkInvariants = () => {
    const state = useAppStore.getState();

    // Update protectedOutside if editor now holds the outside text as savedRawNotes.
    if (state.activeMeetingId && protectedOutside.get(state.activeMeetingId) === state.savedRawNotes) {
      protectedOutside.delete(state.activeMeetingId);
    }

    // Rule 2 on screen: activeMeeting's rawNotes must never belong to another meeting.
    if (state.activeMeetingId) {
      const screenOwner = extractOwnerId(state.rawNotes);
      if (screenOwner !== null && screenOwner !== state.activeMeetingId) {
        fail(
          "Rule 2",
          `Screen shows meeting ${state.activeMeetingId} with text belonging to ${screenOwner}: "${state.rawNotes}"`,
        );
      }
    }

    // Rule 1: every unsaved typed text must either be on disk for its meeting or still on screen.
    for (const [mId, expectedText] of unsavedTyped.entries()) {
      const f = files.get(mId);
      if (f && !f.deleted && f.rawNotes === expectedText) {
        unsavedTyped.delete(mId);
        continue;
      }
      const onScreen = !windowClosed && state.activeMeetingId === mId && state.rawNotes === expectedText;
      if (!onScreen) {
        fail(
          "Rule 1",
          `Typed text "${expectedText}" for ${mId} was lost! disk="${f?.rawNotes ?? "<missing>"}", screen=(active=${String(state.activeMeetingId)}, raw="${state.rawNotes}", closed=${String(windowClosed)})`,
        );
      }
    }

    // Rule 1 on window close: if window closed without Leave without saving, no unsaved text may exist.
    if (windowClosed && !windowCloseAllowedByLeaveAnyway && unsavedTyped.size > 0) {
      fail("Rule 1", `Window closed with unsaved typed notes: ${JSON.stringify([...unsavedTyped])}`);
    }
  };

  const liveMeetingIds = () => [...files.values()].filter((f) => !f.deleted).map((f) => f.meeting.id);

  // Exact close handler logic from src/hooks/useBackendEvents.ts lines 200-217.
  const triggerClose = () => {
    let prevented = false;
    const event = {
      preventDefault: () => {
        prevented = true;
      },
    };
    const settings = useAppStore.getState().settings;
    const keepRunningInTray = Boolean(settings?.tray_enabled && settings?.keep_running_in_tray);
    if (keepRunningInTray) {
      event.preventDefault();
      void useAppStore.getState().flushRawNotes();
      return;
    }
    void useAppStore
      .getState()
      .leaveNotes(() => {
        windowCloseAllowedByLeaveAnyway = true;
        windowClosed = true;
      })
      .then((left) => {
        if (!left) {
          event.preventDefault();
        } else if (!prevented) {
          windowClosed = true;
        }
      });
  };

  for (let step = 0; step < stepCount && !violation && !windowClosed; step++) {
    const state = useAppStore.getState();
    const ids = liveMeetingIds();

    // Build list of legal actions right now.
    const actions: Array<() => void> = [];

    if (pendingOps.length > 0) {
      // Weight IPC completion high so async chains actually progress.
      for (let w = 0; w < 4; w++) {
        actions.push(() => {
          const idx = Math.floor(rand() * pendingOps.length);
          const op = pendingOps.splice(idx, 1)[0]!;
          steps.push(`ipc:${op.label}`);
          op.execute(true);
        });
      }
    }

    if (state.confirmDialog) {
      actions.push(() => {
        const dialog = useAppStore.getState().confirmDialog;
        if (!dialog) return;
        const activeId = useAppStore.getState().activeMeetingId;
        steps.push(`confirm_dialog("${dialog.title}")`);
        if (dialog.title === "Leave without saving?" && activeId) {
          unsavedTyped.delete(activeId);
        }
        void dialog.onConfirm().then(() => {
          useAppStore.getState().setConfirmDialog(null);
        });
      });
      actions.push(() => {
        steps.push("cancel_dialog");
        useAppStore.getState().setConfirmDialog(null);
      });
    } else {
      // Type in active meeting, also while a Reload is still reading
      if (state.activeMeetingId) {
        for (let w = 0; w < 2; w++) {
          actions.push(() => {
            const cur = useAppStore.getState();
            if (!cur.activeMeetingId) return;
            typeSeq += 1;
            const text = `typed:${cur.activeMeetingId}:${typeSeq}`;
            steps.push(`type(${cur.activeMeetingId}, "${text}")`);
            unsavedTyped.set(cur.activeMeetingId, text);
            cur.updateRawNotes(text, []);
          });
        }
      }

      // Autosave fires
      if (state.activeMeetingId && state.isDirty && !state.externalConflict) {
        actions.push(() => {
          steps.push(`autosave(${useAppStore.getState().activeMeetingId})`);
          void useAppStore.getState().flushRawNotes();
        });
      }

      // Switch meeting (including clicking the currently open meeting)
      if (ids.length > 0) {
        for (let w = 0; w < 2; w++) {
          actions.push(() => {
            const target = pick(ids);
            steps.push(`selectMeeting(${target})`);
            void useAppStore.getState().selectMeeting(target);
          });
        }
      }

      // Start recording
      if (useRecordingStore.getState().meetingId === null) {
        actions.push(() => {
          steps.push("startRecording()");
          void useAppStore.getState().startRecording();
        });
      }

      // Stop recording
      if (useRecordingStore.getState().meetingId !== null) {
        actions.push(() => {
          steps.push("stopRecording()");
          void useAppStore.getState().stopRecording();
        });
      }

      // Outside recording start/stop
      actions.push(() => {
        if (recordingMeetingId === null) {
          meetingSeq += 1;
          const id = `rec-${meetingSeq}`;
          const m = makeMeeting(id, meetingSeq, "recording");
          files.set(id, { meeting: m, rawNotes: "", enhancedNotes: null, deleted: false });
          recordingMeetingId = id;
          steps.push(`outsideStart(${id})`);
          void useAppStore.getState().handleOutsideRecording({
            meeting: { ...m },
            recording: true,
            error: null,
          });
        } else {
          const f = files.get(recordingMeetingId)!;
          recordingMeetingId = null;
          f.meeting = { ...f.meeting, status: "ready" };
          steps.push(`outsideStop(${f.meeting.id})`);
          void useAppStore.getState().handleOutsideRecording({
            meeting: { ...f.meeting },
            recording: false,
            error: null,
          });
        }
      });

      // Reload / Keep mine when conflict banner is open, also one right after the other.
      if (state.activeMeetingId && state.externalConflict) {
        actions.push(() => {
          const activeId = useAppStore.getState().activeMeetingId;
          if (!activeId) return;
          steps.push(`reload(${activeId})`);
          unsavedTyped.delete(activeId);
          void useAppStore.getState().reloadActiveMeetingFromDisk();
        });
        actions.push(() => {
          const activeId = useAppStore.getState().activeMeetingId;
          if (!activeId) return;
          steps.push(`keepMine(${activeId})`);
          keepMineAuthorized.set(activeId, (keepMineAuthorized.get(activeId) ?? 0) + 1);
          // Takes back a Reload that has not been applied yet.
          const mine = useAppStore.getState().rawNotes;
          if (mine.startsWith("typed:")) unsavedTyped.set(activeId, mine);
          void useAppStore.getState().keepMyRawNotes();
        });
      }

      // Outside edit on disk + vault-meeting-updated event
      if (ids.length > 0) {
        actions.push(() => {
          const target = pick(ids);
          const f = files.get(target)!;
          outsideSeq += 1;
          const rawChanged = chance(0.8);
          const enhancedChanged = !rawChanged || chance(0.3);
          if (rawChanged) {
            f.rawNotes = `outside:${target}:${outsideSeq}`;
            protectedOutside.set(target, f.rawNotes);
          }
          if (enhancedChanged) {
            f.enhancedNotes = `outside-enh:${target}:${outsideSeq}`;
          }
          const deliverMode = rand();
          const deliverLabel = deliverMode < 0.45 ? "now" : deliverMode < 0.85 ? "delayed" : "never";
          steps.push(
            `outsideEdit(${target}, raw=${rawChanged ? f.rawNotes : "no"}, enh=${enhancedChanged}, event=${deliverLabel})`,
          );
          const payload = {
            meeting_id: target,
            change: "modified" as const,
            title_changed: false,
            raw_changed: rawChanged,
            enhanced_changed: enhancedChanged,
            meeting: { ...f.meeting },
          };
          if (deliverLabel === "now") {
            void useAppStore.getState().handleVaultMeetingUpdated(payload);
          } else if (deliverLabel === "delayed") {
            enqueue(`event:vault-meeting-updated(${target})`, "event", () => {
              void useAppStore.getState().handleVaultMeetingUpdated(payload);
            });
          }
        });
      }

      // Delete meeting
      if (ids.length > 1) {
        actions.push(() => {
          const target = pick(ids);
          steps.push(`deleteMeeting(${target})`);
          void useAppStore.getState().deleteMeeting(target);
        });
      }

      // Enhance notes
      if (state.activeMeetingId) {
        actions.push(() => {
          const activeId = useAppStore.getState().activeMeetingId;
          if (!activeId) return;
          steps.push(`enhanceNotes(${activeId})`);
          void useAppStore.getState().enhanceNotes(activeId);
        });
      }

      // Close window
      actions.push(() => {
        const keepInTray = chance(0.3);
        useAppStore.setState((s) => ({
          settings: s.settings ? { ...s.settings, keep_running_in_tray: keepInTray } : BASE_SETTINGS,
        }));
        steps.push(`closeWindow(keepInTray=${keepInTray})`);
        triggerClose();
      });
    }

    if (actions.length === 0) break;
    pick(actions)();
    await flushMicrotasks();
    checkInvariants();
  }

  // Settle all pending IPC ops (without random failures) and check Rule 4.
  let guard = 0;
  while (pendingOps.length > 0 && guard < 200 && !violation) {
    guard += 1;
    const op = pendingOps.shift()!;
    steps.push(`settle:${op.label}`);
    op.execute(false);
    await flushMicrotasks();
    checkInvariants();
  }

  if (!violation) {
    const settled = useAppStore.getState();
    if (settled.loadingMeetingDetail) {
      fail("Rule 4", "loadingMeetingDetail stayed true after settling");
    }
    if (settled.isRecordingActionPending) {
      fail("Rule 4", "isRecordingActionPending stayed true after settling");
    }
    if (settled.saveStatus === "saving" && !settled.isDirty) {
      fail("Rule 4", "saveStatus stayed 'saving' even though isDirty is false after settling");
    }
    if (guard >= 200) {
      fail("Rule 4", "Pending IPC ops did not settle within 200 steps (infinite loop?)");
    }
    // Check screen/disk desync when clean and no unseen outside edit is pending.
    if (
      !windowClosed &&
      !settled.isDirty &&
      !settled.externalConflict &&
      settled.activeMeetingId !== null
    ) {
      const f = files.get(settled.activeMeetingId);
      if (f && !f.deleted && !protectedOutside.has(settled.activeMeetingId)) {
        if (settled.rawNotes !== f.rawNotes || settled.savedRawNotes !== f.rawNotes) {
          fail(
            "Rule 1/Sync",
            `Clean screen desynced from disk for ${settled.activeMeetingId}: screen="${settled.rawNotes}", savedRawNotes="${settled.savedRawNotes}", disk="${f.rawNotes}"`,
          );
        }
      }
    }
  }

  return violation;
}

describe("QA-3: randomized event-order model for typed notes", () => {
  it("preserves Rules 1-4 across 2000 randomized event sequences", async () => {
    const SEQUENCES = 2000;
    const BASE_SEED = 0x51a3c0de;
    const shortestByKey = new Map<string, FailureReport>();
    const countsByKey = new Map<string, number>();

    for (let i = 0; i < SEQUENCES; i++) {
      const stepCount = 8 + (i % 40); // 8 to 47 steps
      const failure = await runSequence(BASE_SEED + i, stepCount);
      if (failure) {
        const key = `${failure.rule}: ${failure.detail.slice(0, 48)}`;
        countsByKey.set(key, (countsByKey.get(key) ?? 0) + 1);
        const prev = shortestByKey.get(key);
        if (!prev || failure.steps.length < prev.steps.length) {
          shortestByKey.set(key, failure);
        }
      }
    }

    if (shortestByKey.size > 0) {
      const blocks: string[] = [];
      for (const [key, f] of shortestByKey.entries()) {
        blocks.push(
          [
            `=== ${key} (${countsByKey.get(key)}x; shortest: seed=${f.seed}, ${f.steps.length} steps) ===`,
            `[${f.rule}] ${f.detail}`,
            "Steps:",
            ...f.steps.map((s, idx) => `  ${idx + 1}. ${s}`),
          ].join("\n"),
        );
      }
      expect.fail(blocks.join("\n\n"));
    }
  }, 30_000);
});
