import { isTauri } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import type { LiveParams } from "@/types/core";
import { fetchLiveParams, liveParamsFallback } from "./latency";

export type ParamsSource = "rust" | "fallback";

/** Live parameters for a slider position, from Rust when running in Tauri. */
export function useLiveParams(slider: number): { params: LiveParams; source: ParamsSource } {
  const [params, setParams] = useState<LiveParams>(() => liveParamsFallback(slider));
  useEffect(() => {
    let cancelled = false;
    fetchLiveParams(slider).then((p) => {
      // Drop answers to an older slider position.
      if (!cancelled) setParams(p);
    });
    return () => {
      cancelled = true;
    };
  }, [slider]);
  return { params, source: isTauri() ? "rust" : "fallback" };
}
