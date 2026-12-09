// React binding of the real live dictation: listens to the `live://*` events
// and wraps the `live_*` commands. Outside Tauri (`vite dev` in a browser)
// `available` is false and nothing is called.

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useReducer, useState } from "react";
import type { LanguageProfile } from "@/types/core";
import {
  type AudioLevel,
  type CorrectionMode,
  INJECTION_EVENT,
  JOB_EVENT,
  LEVEL_EVENT,
  type LiveSessionState,
  type LiveStatus,
  type MicChoice,
  type MicrophoneInfo,
  type ModelPresence,
  STATUS_EVENT,
  emptyLiveSession,
  isAudioLevel,
  isInjectionReport,
  isLiveStatus,
  isMicrophoneInfo,
  isModelPresence,
  liveSessionReducer,
  parseJobEvent,
} from "./liveSession";

export interface LiveSessionApi {
  state: LiveSessionState;
  /** Running inside Tauri (real engines reachable). */
  available: boolean;
  configure(armed: boolean, profile: LanguageProfile, slider: number): Promise<void>;
  /** Starts a session from the UI (shown only, not injected). */
  start(): Promise<void>;
  stop(): Promise<void>;
  clear(): void;
  models(profile: LanguageProfile): Promise<ModelPresence[]>;
  /** Input devices, the system default first. */
  microphones(): Promise<MicrophoneInfo[]>;
  /** `null`: the system default microphone. Saved. */
  setMic(mic: MicChoice | null): Promise<void>;
  /** Saved; applies from the next sentence. */
  setCorrection(mode: CorrectionMode): Promise<void>;
  /** Microphone level while listening, `null` otherwise. */
  level: AudioLevel | null;
}

export function useLiveSession(onError: (message: string) => void): LiveSessionApi {
  const [state, dispatch] = useReducer(liveSessionReducer, emptyLiveSession);
  const [level, setLevel] = useState<AudioLevel | null>(null);
  const available = isTauri();

  useEffect(() => {
    if (!available) return;
    let disposed = false;
    const unlisteners: (() => void)[] = [];
    const keep = (p: Promise<() => void>) =>
      p.then((un) => (disposed ? un() : unlisteners.push(un)));
    keep(
      listen(STATUS_EVENT, (e) => {
        if (isLiveStatus(e.payload)) dispatch({ type: "status", status: e.payload });
      }),
    );
    keep(
      listen(JOB_EVENT, (e) => {
        const event = parseJobEvent(e.payload);
        if (event) dispatch({ type: "job_event", event });
      }),
    );
    keep(
      listen(LEVEL_EVENT, (e) => {
        if (isAudioLevel(e.payload)) setLevel(e.payload);
      }),
    );
    keep(
      listen(INJECTION_EVENT, (e) => {
        if (isInjectionReport(e.payload)) dispatch({ type: "injection", report: e.payload });
      }),
    );
    invoke<unknown>("live_status")
      .then((s) => {
        if (!disposed && isLiveStatus(s)) dispatch({ type: "status", status: s });
      })
      .catch((e: unknown) => onError(String(e)));
    return () => {
      disposed = true;
      unlisteners.forEach((un) => un());
    };
    // `onError` is only used for reporting; re-subscribing on its change is useless.
  }, [available]);

  // The meter only shows while listening.
  const listening = state.status?.session.state === "listening";
  useEffect(() => {
    if (!listening) setLevel(null);
  }, [listening]);

  const command = useCallback(
    async (name: string, args?: Record<string, unknown>) => {
      if (!available) return;
      try {
        const s = await invoke<unknown>(name, args);
        if (isLiveStatus(s)) dispatch({ type: "status", status: s as LiveStatus });
      } catch (e) {
        onError(String(e));
      }
    },
    [available, onError],
  );

  return {
    state,
    available,
    configure: (armed, profile, slider) => command("live_configure", { armed, profile, slider }),
    start: () => command("live_start", { inject: false }),
    stop: () => command("live_stop"),
    clear: () => dispatch({ type: "clear" }),
    models: async (profile) => {
      if (!available) return [];
      const list = await invoke<unknown>("live_models", { profile });
      return Array.isArray(list) ? list.filter(isModelPresence) : [];
    },
    microphones: async () => {
      if (!available) return [];
      const list = await invoke<unknown>("live_microphones");
      return Array.isArray(list) ? list.filter(isMicrophoneInfo) : [];
    },
    setMic: (mic) => command("live_set_mic", { device: mic }),
    setCorrection: (mode) => command("live_set_correction", { mode }),
    level: listening ? level : null,
  };
}
