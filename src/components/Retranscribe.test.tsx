import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ModelInfo, TranscriptSegment } from "../types/ipc";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
  convertFileSrc: (path: string) => path,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { useAppStore } from "../stores/appStore";
import { useModelStore } from "../stores/modelStore";
import { useRecordingStore } from "../stores/recordingStore";
import { useTranscriptStore } from "../stores/transcriptStore";
import { InlineStatusBar } from "./InlineStatusBar";
import { RetranscribeDialog } from "./RetranscribeDialog";
import { TranscriptRail } from "./TranscriptRail";
import { BASE_SETTINGS, makeDetail, makeMeeting } from "./testSupport";

function makeModel(id: ModelInfo["id"], name: string, installed: boolean): ModelInfo {
  return {
    id,
    name,
    description: `${name} model`,
    size_bytes: 100,
    attribution: "MIT",
    status: installed ? { state: "installed" } : { state: "not_installed" },
  };
}

function makeSegment(id: string, meeting_id: string, text: string): TranscriptSegment {
  return {
    id,
    meeting_id,
    track: "others",
    speaker_label: "Speaker 1",
    start_ms: 1_000,
    end_ms: 2_000,
    text,
    is_final: true,
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  useAppStore.getState().resetForTests();
  useAppStore.setState({
    settings: { ...BASE_SETTINGS, stt_model: "nova-3", stt_language: "fr" },
    secretsStatus: {
      deepgram: true,
      anthropic: true,
      openai_compatible: false,
      embeddings: false,
    },
  });
  useModelStore.setState({
    models: [
      makeModel("whisper_base", "Whisper Base", true),
      makeModel("whisper_small", "Whisper Small", false),
    ],
  });
});

afterEach(() => {
  cleanup();
});

describe("Transcribe again", () => {
  it("shows the button only when the meeting is not recording/processing and audio has not expired", () => {
    const ready = makeMeeting("m1");
    useAppStore.setState({ activeMeetingId: "m1", activeMeeting: ready, meetings: [ready] });
    const { rerender } = render(<TranscriptRail />);
    expect(screen.getByRole("button", { name: "Transcribe again" })).toBeTruthy();

    // No audio_path
    useAppStore.setState({ activeMeeting: makeMeeting("m1", { audio_path: null }) });
    rerender(<TranscriptRail />);
    expect(screen.queryByRole("button", { name: "Transcribe again" })).toBeNull();

    // Expired audio
    useAppStore.setState({
      activeMeeting: makeMeeting("m1", { audio_expires_at: "2020-01-01T00:00:00Z" }),
    });
    rerender(<TranscriptRail />);
    expect(screen.queryByRole("button", { name: "Transcribe again" })).toBeNull();

    // Processing
    useAppStore.setState({ activeMeeting: makeMeeting("m1", { status: "processing" }) });
    rerender(<TranscriptRail />);
    expect(screen.queryByRole("button", { name: "Transcribe again" })).toBeNull();

    // Recording
    useAppStore.setState({ activeMeeting: ready });
    useRecordingStore.getState().applyRecordingState({ meeting_id: "m1", elapsed_ms: 1000 });
    rerender(<TranscriptRail />);
    expect(screen.queryByRole("button", { name: "Transcribe again" })).toBeNull();

    // Retranscribing this meeting -> disabled "Transcribing…"
    useRecordingStore.getState().reset();
    useAppStore.setState({
      activeMeeting: makeMeeting("m1", { status: "processing" }),
      retranscribingMeetingId: "m1",
    });
    rerender(<TranscriptRail />);
    const btn = screen.getByRole("button", { name: "Transcribing…" }) as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
  });

  it("disables Deepgram for each of the three reasons with the right message and no override", () => {
    // 1. Local-Only meeting
    const localMeeting = makeMeeting("m1", { local_only: true });
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: localMeeting,
      meetings: [localMeeting],
      retranscribeMeetingId: "m1",
    });
    const { rerender } = render(<RetranscribeDialog />);
    expect((screen.getByRole("radio", { name: "Deepgram" }) as HTMLInputElement).disabled).toBe(true);
    expect(
      screen.getByText("This meeting is Local-Only, so its audio never leaves this Mac."),
    ).toBeTruthy();

    // 2. Local-Only privacy mode
    const cloudMeeting = makeMeeting("m1", { local_only: false });
    useAppStore.setState({
      activeMeeting: cloudMeeting,
      meetings: [cloudMeeting],
      settings: { ...BASE_SETTINGS, privacy_mode: "local_only" },
    });
    rerender(<RetranscribeDialog />);
    expect((screen.getByRole("radio", { name: "Deepgram" }) as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByText("Turn off Local-Only mode to use Deepgram.")).toBeTruthy();

    // 3. Missing Deepgram key
    useAppStore.setState({
      settings: { ...BASE_SETTINGS, privacy_mode: "cloud_fast" },
      secretsStatus: {
        deepgram: false,
        anthropic: true,
        openai_compatible: false,
        embeddings: false,
      },
    });
    rerender(<RetranscribeDialog />);
    expect((screen.getByRole("radio", { name: "Deepgram" }) as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByText("Add a Deepgram key in Settings first.")).toBeTruthy();
  });

  it("disables On this Mac when no Whisper model is installed and links to Settings", () => {
    const meeting = makeMeeting("m1");
    useModelStore.setState({ models: [makeModel("whisper_base", "Whisper Base", false)] });
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting,
      meetings: [meeting],
      retranscribeMeetingId: "m1",
    });
    render(<RetranscribeDialog />);
    expect((screen.getByRole("radio", { name: "On this Mac" }) as HTMLInputElement).disabled).toBe(
      true,
    );
    expect(screen.getByText("Download a local model in Settings first.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open Settings" }));
    expect(useAppStore.getState().retranscribeMeetingId).toBeNull();
    expect(useAppStore.getState().settingsOpen).toBe(true);
    expect(useAppStore.getState().settingsTab).toBe("transcription");
  });

  it("sends the exact RetranscribeOptions and closes the dialog on submit", async () => {
    const meeting = makeMeeting("m1");
    invokeMock.mockResolvedValue(makeDetail(meeting));
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting,
      meetings: [meeting],
      retranscribeMeetingId: "m1",
    });
    const { unmount } = render(<RetranscribeDialog />);

    fireEvent.change(screen.getByLabelText("Deepgram model"), { target: { value: "nova-2" } });
    fireEvent.change(screen.getByLabelText("Language"), { target: { value: "de" } });
    fireEvent.click(screen.getByRole("button", { name: "Transcribe again" }));

    expect(useAppStore.getState().retranscribeMeetingId).toBeNull();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("retranscribe_meeting", {
        id: "m1",
        options: {
          engine: { kind: "cloud", model: "nova-2" },
          language: "de",
        },
      }),
    );

    unmount();
    // Local option
    useAppStore.setState({ retranscribeMeetingId: "m1" });
    render(<RetranscribeDialog />);
    fireEvent.click(screen.getByRole("radio", { name: "On this Mac" }));
    fireEvent.change(screen.getByLabelText("Language"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Transcribe again" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("retranscribe_meeting", {
        id: "m1",
        options: {
          engine: { kind: "local", model: "whisper_base" },
          language: null,
        },
      }),
    );
  });

  it("updates transcript/speakers while keeping raw notes, anchors, and dirty state untouched", async () => {
    const meeting = makeMeeting("m1");
    const newSeg = makeSegment("s-new", "m1", "Fresh words");
    invokeMock.mockResolvedValue(
      makeDetail(meeting, {
        raw_notes: "SERVER TRY OVERWRITE",
        anchors: [],
        enhanced_notes: "ENHANCED OVERWRITE",
        enhanced_origins: ["ai"],
        segments: [newSeg],
        speakers: [
          { label: "Speaker 1", speaker_id: "p1", speaker_name: "Ana", state: "unknown", score: null },
        ],
      }),
    );

    const anchors = [{ line_index: 0, timestamp_ms: 5_000 }];
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting,
      meetings: [meeting],
      rawNotes: "my unsaved draft",
      savedRawNotes: "saved",
      anchors,
      notesVersion: 7,
      notesReloads: 2,
      isDirty: true,
      saveStatus: "idle",
      enhancedNotes: "original enhanced",
      enhancedOrigins: ["user"],
    });

    await useAppStore.getState().retranscribe("m1", {
      engine: { kind: "cloud", model: "nova-3" },
      language: null,
    });

    const state = useAppStore.getState();
    expect(state.rawNotes).toBe("my unsaved draft");
    expect(state.savedRawNotes).toBe("saved");
    expect(state.anchors).toEqual(anchors);
    expect(state.notesVersion).toBe(7);
    expect(state.notesReloads).toBe(2);
    expect(state.isDirty).toBe(true);
    expect(state.saveStatus).toBe("idle");
    expect(state.enhancedNotes).toBe("original enhanced");
    expect(state.enhancedOrigins).toEqual(["user"]);
    expect(useTranscriptStore.getState().segments).toEqual([newSeg]);
    expect(state.speakers[0]?.speaker_name).toBe("Ana");
  });

  it("ignores a stale result for a meeting that is no longer open", async () => {
    const m1 = makeMeeting("m1");
    const m2 = makeMeeting("m2");
    const m2Seg = makeSegment("s-m2", "m2", "Current meeting");
    let resolveRetranscribe!: (value: unknown) => void;
    invokeMock.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveRetranscribe = resolve;
        }),
    );

    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: m1,
      meetings: [m1, m2],
    });

    const pending = useAppStore.getState().retranscribe("m1", {
      engine: { kind: "local", model: "whisper_base" },
      language: null,
    });

    // Switch to m2 while m1 is still transcribing.
    useAppStore.setState({
      activeMeetingId: "m2",
      activeMeeting: m2,
      speakers: [{ label: "Speaker 1", speaker_id: "sp2", speaker_name: "Ben", state: "confirmed", score: 1 }],
    });
    useTranscriptStore.getState().setMeetingTranscript("m2", [m2Seg]);

    resolveRetranscribe(
      makeDetail(makeMeeting("m1", { duration_sec: 999 }), {
        segments: [makeSegment("s-m1", "m1", "Stale")],
        speakers: [],
      }),
    );
    await pending;

    expect(useAppStore.getState().activeMeetingId).toBe("m2");
    expect(useAppStore.getState().activeMeeting?.id).toBe("m2");
    expect(useTranscriptStore.getState().segments).toEqual([m2Seg]);
    expect(useAppStore.getState().speakers[0]?.speaker_name).toBe("Ben");
    // Meeting list itself stays up to date.
    expect(useAppStore.getState().meetings.find((m) => m.id === "m1")?.duration_sec).toBe(999);
  });

  it("reports failure once and ignores import-progress wording/errors during retranscribe", async () => {
    const meeting = makeMeeting("m1");
    let rejectRetranscribe!: (err: unknown) => void;
    invokeMock.mockImplementation(
      () =>
        new Promise((_, reject) => {
          rejectRetranscribe = reject;
        }),
    );
    useAppStore.setState({
      activeMeetingId: "m1",
      activeMeeting: meeting,
      meetings: [meeting],
    });

    const pending = useAppStore.getState().retranscribe("m1", {
      engine: { kind: "cloud", model: "nova-3" },
      language: null,
    });

    await act(async () => {
      await useAppStore.getState().handleImportProgress({
        meeting_id: "m1",
        stage: "converting",
        message: "Audio import converting",
      });
      await useAppStore.getState().handleImportProgress({
        meeting_id: "m1",
        stage: "failed",
        message: "Duplicate failure message",
      });
    });

    expect(useAppStore.getState().importProgress.m1).toBeUndefined();
    expect(useAppStore.getState().noticeError).toBeNull();

    rejectRetranscribe({ kind: "transcription", message: "Deepgram returned 500." });
    await pending;

    expect(useAppStore.getState().retranscribingMeetingId).toBeNull();
    expect(useAppStore.getState().noticeError).toBe("Deepgram returned 500.");
  });
});

describe("Vault missing status banner", () => {
  it("shows the muted status line while missing and clears it on watching", () => {
    useAppStore.getState().setVaultStatus({ state: "missing" });
    render(<InlineStatusBar />);
    const line = screen.getByRole("status");
    expect(line.textContent).toBe(
      "Your vault folder is not available. The app keeps looking for it; nothing is lost.",
    );
    expect(screen.queryByRole("button")).toBeNull();

    act(() => {
      useAppStore.getState().setVaultStatus({ state: "watching" });
    });
    expect(
      screen.queryByText(
        "Your vault folder is not available. The app keeps looking for it; nothing is lost.",
      ),
    ).toBeNull();
  });
});
