// React binding of « Une réunion »: keeps the last `meeting://status` and
// wraps the `meeting_*` commands; errors (French, from Rust) go to `onError`.

import { useCallback, useEffect, useRef, useState } from "react";
import { type MeetingApi, type MeetingRequest, type MeetingStatus, meetingApi } from "./meeting";

export interface MeetingHook {
  status: MeetingStatus | null;
  demo: boolean;
  /** `true` once the command succeeded. */
  start(request: MeetingRequest): Promise<boolean>;
  pause(): Promise<boolean>;
  resume(): Promise<boolean>;
  stop(): Promise<boolean>;
  cancel(): Promise<boolean>;
  retry(): Promise<boolean>;
}

export function useMeeting(onError: (message: string) => void, api: MeetingApi = meetingApi): MeetingHook {
  const [status, setStatus] = useState<MeetingStatus | null>(null);
  // Events seen so far: a command's answer older than an event is dropped
  // (the job thread may report before the command returns).
  const events = useRef(0);

  useEffect(() => {
    let disposed = false;
    const unsubscribe = api.subscribe((s) => {
      events.current += 1;
      setStatus(s);
    });
    const seen = events.current;
    api
      .status()
      .then((s) => {
        if (!disposed && events.current === seen) setStatus(s);
      })
      .catch((e: unknown) => onError(String(e)));
    return () => {
      disposed = true;
      unsubscribe();
    };
    // `onError` is only used for reporting; re-subscribing on its change is useless.
  }, [api]);

  const run = useCallback(
    async (command: () => Promise<MeetingStatus>) => {
      try {
        const seen = events.current;
        const s = await command();
        if (events.current === seen) setStatus(s);
        return true;
      } catch (e) {
        onError(String(e));
        return false;
      }
    },
    [onError],
  );

  return {
    status,
    demo: api.demo,
    start: useCallback((r: MeetingRequest) => run(() => api.start(r)), [api, run]),
    pause: useCallback(() => run(() => api.pause()), [api, run]),
    resume: useCallback(() => run(() => api.resume()), [api, run]),
    stop: useCallback(() => run(() => api.stop()), [api, run]),
    cancel: useCallback(() => run(() => api.cancel()), [api, run]),
    retry: useCallback(() => run(() => api.retry()), [api, run]),
  };
}
