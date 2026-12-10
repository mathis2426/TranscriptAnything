// Browser preview of « Une réunion » (`vite dev` outside Tauri): a simulated
// recording with moving level meters, then a simulated transcription. Nothing
// is recorded.

import type { MeetingApi, MeetingRequest, MeetingStatus, TrackLevel } from "./meeting";
import { SILENT_TRACK, idleMeetingStatus } from "./meeting";

const TICK_MS = 250;

function level(speaking: boolean): TrackLevel {
  if (!speaking) return { written_s: 0, rms_dbfs: -70 + Math.random() * 6, peak: 0.0005 };
  const rms = -32 + Math.random() * 14;
  return { written_s: 0, rms_dbfs: rms, peak: Math.min(1, 10 ** ((rms + 9) / 20)) };
}

export function createMockMeetingApi(): MeetingApi {
  let status: MeetingStatus = idleMeetingStatus();
  const listeners = new Set<(s: MeetingStatus) => void>();
  let timer: ReturnType<typeof setInterval> | null = null;

  const emit = (next: Partial<MeetingStatus>) => {
    status = { ...status, ...next };
    listeners.forEach((cb) => cb(status));
    return status;
  };
  const stopTimer = () => {
    if (timer !== null) clearInterval(timer);
    timer = null;
  };

  const record = () => {
    stopTimer();
    timer = setInterval(() => {
      if (status.phase !== "recording") return;
      // Turns of about four seconds: me, then the others.
      const me = Math.floor(status.elapsed_s / 4) % 2 === 0;
      emit({ elapsed_s: status.elapsed_s + TICK_MS / 1000, mic: level(me), system: level(!me) });
    }, TICK_MS);
  };

  const transcribe = () => {
    stopTimer();
    const steps = ["models", "transcribe_mic", "transcribe_system", "save"] as const;
    let tick = 0;
    emit({ phase: "transcribing", step: "models", fraction: null, mic: SILENT_TRACK, system: SILENT_TRACK });
    timer = setInterval(() => {
      tick += 1;
      if (tick >= 20) {
        stopTimer();
        emit({ phase: "finished", step: null, fraction: 1, eta_s: null, segments: 12 });
        return;
      }
      const fraction = Math.min(1, tick / 18);
      emit({
        step: steps[Math.min(3, Math.floor(tick / 5))] ?? "save",
        fraction,
        eta_s: (20 - tick) * 0.25,
        segments: Math.floor(fraction * 12),
      });
    }, TICK_MS);
  };

  return {
    demo: true,
    status: async () => status,
    start: async (request: MeetingRequest) => {
      if (status.phase === "recording" || status.phase === "paused" || status.phase === "transcribing") {
        throw new Error("Une réunion est déjà en cours.");
      }
      status = {
        ...idleMeetingStatus(request.profile),
        phase: "recording",
        title: request.title ?? "Réunion",
        mic_name: request.mic?.name ?? "Micro intégré",
        system_name: "Haut-parleurs",
      };
      record();
      return emit({});
    },
    pause: async () => emit({ phase: "paused", mic: SILENT_TRACK, system: SILENT_TRACK }),
    resume: async () => emit({ phase: "recording" }),
    stop: async () => {
      transcribe();
      return status;
    },
    cancel: async () => {
      stopTimer();
      return emit({ phase: "cancelled", can_retry: true, eta_s: null });
    },
    retry: async () => {
      transcribe();
      return emit({ can_retry: false });
    },
    microphones: async () => [
      { id: "demo:builtin", name: "Réseau de microphones (Realtek)", is_default: true, hands_free: false },
      { id: "demo:airpods", name: "Casque (AirPods Mains libres)", is_default: false, hands_free: true },
    ],
    subscribe: (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
  };
}
