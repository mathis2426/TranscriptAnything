import { describe, expect, it } from "vitest";
import type { DownloadOutcome, DownloadProgress } from "@/types/models";
import {
  type DownloadAction,
  type DownloadBackend,
  type DownloadsState,
  createDownloadStore,
  downloadsReducer,
  etaSeconds,
  toModelError,
} from "./modelDownloads";

const ID = "qwen3.5-4b-q4_k_m";

function progress(downloaded: number, total = 1000): DownloadProgress {
  return {
    model_id: ID,
    file: "model.gguf",
    file_index: 0,
    file_count: 1,
    downloaded,
    total,
    bytes_per_sec: 100,
    fraction: downloaded / total,
  };
}

const run = (actions: DownloadAction[], from: DownloadsState = {}) => actions.reduce(downloadsReducer, from);

describe("download state machine", () => {
  it("idle → downloading → cancelled → resumed → done", () => {
    let s = run([{ type: "start", modelId: ID }]);
    expect(s[ID]?.phase).toBe("starting");
    s = run([{ type: "progress", progress: progress(300) }], s);
    expect(s[ID]?.phase).toBe("downloading");
    expect(s[ID]?.progress?.downloaded).toBe(300);
    s = run([{ type: "cancel", modelId: ID }], s);
    expect(s[ID]?.phase).toBe("cancelling");
    // Progress may still arrive while the worker notices the cancel.
    s = run([{ type: "progress", progress: progress(320) }], s);
    expect(s[ID]?.phase).toBe("cancelling");
    s = run([{ type: "finished", modelId: ID, outcome: { outcome: "cancelled" } }], s);
    expect(s[ID]?.phase).toBe("cancelled");
    expect(s[ID]?.progress?.downloaded).toBe(320);

    // Resume keeps the last progress until fresh events arrive.
    s = run([{ type: "start", modelId: ID }], s);
    expect(s[ID]?.phase).toBe("starting");
    expect(s[ID]?.progress?.downloaded).toBe(320);
    s = run(
      [
        { type: "progress", progress: progress(1000) },
        { type: "finished", modelId: ID, outcome: { outcome: "done", resumed: true, unpinned: false } },
      ],
      s,
    );
    expect(s[ID]).toMatchObject({ phase: "done", resumed: true, unpinned: false, error: null });
  });

  it("downloading → error, then retry clears the error", () => {
    const error = { kind: "network", message: "connection reset" };
    let s = run([
      { type: "start", modelId: ID },
      { type: "progress", progress: progress(10) },
      { type: "finished", modelId: ID, outcome: { outcome: "error", error } },
    ]);
    expect(s[ID]).toMatchObject({ phase: "error", error });
    s = run([{ type: "start", modelId: ID }], s);
    expect(s[ID]).toMatchObject({ phase: "starting", error: null });
  });

  it("a refused command ends in error", () => {
    const s = run([
      { type: "start", modelId: ID },
      { type: "failed", modelId: ID, error: { kind: "busy", message: "" } },
    ]);
    expect(s[ID]?.phase).toBe("error");
    expect(s[ID]?.error?.kind).toBe("busy");
  });

  it("ignores duplicates and late events", () => {
    const done: DownloadOutcome = { outcome: "done", resumed: false, unpinned: true };
    const s = run([
      { type: "start", modelId: ID },
      { type: "finished", modelId: ID, outcome: done },
    ]);
    // Command result and event both report the end: the second is a no-op.
    expect(run([{ type: "finished", modelId: ID, outcome: { outcome: "cancelled" } }], s)).toBe(s);
    expect(run([{ type: "progress", progress: progress(5) }], s)).toBe(s);
    expect(run([{ type: "cancel", modelId: ID }], s)).toBe(s);
    // Starting twice does nothing either.
    const started = run([{ type: "start", modelId: ID }]);
    expect(run([{ type: "start", modelId: ID }], started)).toBe(started);
  });

  it("sync marks a download that survived a page reload, clear forgets it", () => {
    let s = run([{ type: "sync", modelId: ID }]);
    expect(s[ID]?.phase).toBe("downloading");
    s = run([{ type: "clear", modelId: ID }], s);
    expect(s).toEqual({});
  });

  it("estimates the remaining time", () => {
    expect(etaSeconds(progress(400))).toBe(6);
    expect(etaSeconds(null)).toBeNull();
    expect(etaSeconds({ ...progress(1), total: null })).toBeNull();
    expect(etaSeconds({ ...progress(1), bytes_per_sec: 0 })).toBeNull();
  });

  it("normalises rejected values", () => {
    expect(toModelError({ kind: "disk", message: "denied" })).toEqual({ kind: "disk", message: "denied" });
    expect(toModelError("boom")).toEqual({ kind: "other", message: "boom" });
    expect(toModelError(new Error("bad"))).toEqual({ kind: "other", message: "bad" });
  });
});

describe("download store", () => {
  function fakeBackend() {
    let progressCb: ((p: DownloadProgress) => void) | null = null;
    const pending: Record<string, (o: DownloadOutcome) => void> = {};
    const cancelled: string[] = [];
    const backend: DownloadBackend = {
      download: (id) => new Promise((resolve) => (pending[id] = resolve)),
      cancel: async (id) => {
        cancelled.push(id);
        pending[id]?.({ outcome: "cancelled" });
        return true;
      },
      onProgress: async (cb) => {
        progressCb = cb;
        return () => {};
      },
      onFinished: async () => () => {},
    };
    return { backend, pending, cancelled, emit: (p: DownloadProgress) => progressCb?.(p) };
  }

  it("runs a download, a cancel and a resume through the backend", async () => {
    const fake = fakeBackend();
    const store = createDownloadStore(fake.backend);
    let notified = 0;
    store.subscribe(() => notified++);

    const ends: string[] = [];
    store.start(ID, (e) => ends.push(e.phase));
    fake.emit(progress(200));
    expect(store.getState()[ID]?.phase).toBe("downloading");

    store.cancel(ID);
    expect(store.getState()[ID]?.phase).toBe("cancelling");
    await new Promise((r) => setTimeout(r, 0));
    expect(fake.cancelled).toEqual([ID]);
    expect(store.getState()[ID]?.phase).toBe("cancelled");

    store.start(ID, (e) => ends.push(e.phase));
    fake.emit(progress(1000));
    fake.pending[ID]?.({ outcome: "done", resumed: true, unpinned: false });
    await new Promise((r) => setTimeout(r, 0));
    expect(store.getState()[ID]?.phase).toBe("done");
    expect(ends).toEqual(["cancelled", "done"]);
    expect(notified).toBeGreaterThan(4);
  });

  it("a rejected command becomes an error entry", async () => {
    const fake = fakeBackend();
    fake.backend.download = () => Promise.reject({ kind: "insufficient_space", message: "", needed_bytes: 2, available_bytes: 1 });
    const store = createDownloadStore(fake.backend);
    store.start(ID);
    await new Promise((r) => setTimeout(r, 0));
    expect(store.getState()[ID]).toMatchObject({ phase: "error", error: { kind: "insufficient_space" } });
  });
});
