import { invoke, isTauri } from "@tauri-apps/api/core";
import { Eraser, Play, Square } from "lucide-react";
import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from "react";
import { toast } from "sonner";
import { LiveControls } from "@/components/LiveControls";
import { LiveSessionPanel, type ShortcutInfo } from "@/components/LiveSessionPanel";
import { LiveTranscript } from "@/components/LiveTranscript";
import { Button } from "@/components/ui/button";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import type { MicrophoneInfo, ModelPresence } from "@/lib/liveSession";
import { emptyLiveState, liveReducer, orderedSegments } from "@/lib/liveStore";
import { useT } from "@/lib/preferences";
import { type Playback, parseScenario, playScenario } from "@/lib/simulator";
import { useLiveParams } from "@/lib/useLiveParams";
import { useLiveSession } from "@/lib/useLiveSession";
import scenarioJson from "@/scenarios/dictation-demo.json";
import { type LanguageProfile, PRESET_SLIDER_VALUE } from "@/types/core";
import { ScreenFrame, ScreenHeader } from "./EmptyState";

const scenario = parseScenario(scenarioJson);

type Mode = "demo" | "mic";

function isShortcutInfo(v: unknown): v is ShortcutInfo {
  return (
    typeof v === "object" &&
    v !== null &&
    typeof (v as ShortcutInfo).accelerator === "string" &&
    typeof (v as ShortcutInfo).registered === "boolean"
  );
}

export function DictationScreen() {
  const t = useT();
  const [mode, setMode] = useState<Mode>(isTauri() ? "mic" : "demo");
  const [profile, setProfile] = useState<LanguageProfile>({ kind: "fr_en_mixed" });
  const [slider, setSlider] = useState(PRESET_SLIDER_VALUE.balanced);
  const { params, source } = useLiveParams(slider);

  // ----------------------------------------------------- simulated demo
  const [state, dispatch] = useReducer(liveReducer, emptyLiveState);
  const [playing, setPlaying] = useState(false);
  const playback = useRef<Playback | null>(null);

  // Leaving the screen stops the playback silently.
  useEffect(
    () => () => {
      const p = playback.current;
      playback.current = null;
      p?.cancel();
    },
    [],
  );

  const stop = () => {
    playback.current?.cancel();
    playback.current = null;
    setPlaying(false);
  };

  const simulate = () => {
    stop();
    dispatch({ type: "reset" });
    setPlaying(true);
    // Mirror of the reducer state, to report on it when the playback ends.
    let local = emptyLiveState;
    const p = playScenario(scenario, params, (event) => {
      local = liveReducer(local, { type: "event", event });
      dispatch({ type: "event", event });
    });
    playback.current = p;
    p.done.then(() => {
      if (playback.current !== p) return; // stopped or restarted
      playback.current = null;
      setPlaying(false);
      toast.success(t("dictation.done"), {
        description: t("dictation.doneDetail", { count: local.staleDropped }),
      });
    });
  };

  // ------------------------------------------------------ real dictation
  const onError = useCallback((message: string) => toast.error(message), []);
  const live = useLiveSession(onError);
  const status = live.state.status;
  const [models, setModels] = useState<ModelPresence[] | null>(null);
  const [shortcut, setShortcut] = useState<ShortcutInfo | null>(null);

  // The first status from Rust restores the settings of the live dictation
  // (the last ones used, or the profile of the configuration chosen on the
  // « Modèles » screen).
  const synced = useRef(false);
  useEffect(() => {
    if (status === null || synced.current) return;
    synced.current = true;
    setProfile(status.profile);
    setSlider(status.slider);
  }, [status]);

  // Profile / latency changes reach Rust (applied to the next session).
  const armed = status?.armed ?? false;
  const { configure } = live;
  useEffect(() => {
    if (!synced.current) return;
    void configure(armed, profile, slider);
    // `configure` is a new closure on every render; the inputs are listed.
  }, [armed, profile, slider]);

  // Required models of the profile, refreshed when the engines change state
  // (a failed load usually means a missing model).
  const enginesState = status?.engines.state;
  const { models: fetchModels } = live;
  useEffect(() => {
    if (mode !== "mic" || !live.available) return;
    let cancelled = false;
    fetchModels(profile)
      .then((m) => !cancelled && setModels(m))
      .catch(() => !cancelled && setModels(null));
    return () => {
      cancelled = true;
    };
  }, [mode, profile, enginesState, live.available]);

  // Input devices: listed when the screen opens and on demand (a headset
  // plugged in meanwhile).
  const [microphones, setMicrophones] = useState<MicrophoneInfo[] | null>(null);
  const { microphones: listMicrophones } = live;
  const refreshMicrophones = useCallback(() => {
    listMicrophones()
      .then(setMicrophones)
      .catch((e: unknown) => {
        setMicrophones([]);
        onError(String(e));
      });
  }, [live.available]);
  useEffect(() => {
    if (mode === "mic" && live.available) refreshMicrophones();
  }, [mode, live.available]);

  useEffect(() => {
    if (!live.available) return;
    invoke<unknown>("dictation_shortcut")
      .then((s) => isShortcutInfo(s) && setShortcut(s))
      .catch(() => setShortcut(null));
  }, [live.available]);

  // ------------------------------------------------------------- layout
  const demoSegments = useMemo(() => orderedSegments(state), [state]);
  const liveSegments = useMemo(
    () => orderedSegments(live.state.transcript),
    [live.state.transcript],
  );
  const mic = mode === "mic";
  const segments = mic ? liveSegments : demoSegments;
  const listening = status?.session.state === "listening" || status?.session.state === "finishing";

  const clear = () => {
    if (mic) {
      live.clear();
    } else {
      stop();
      dispatch({ type: "reset" });
    }
  };

  const switchMode = (value: string) => {
    if (value !== "demo" && value !== "mic") return;
    stop();
    setMode(value);
  };

  return (
    <ScreenFrame width="wide" className="gap-8 lg:h-full lg:min-h-0 lg:pb-8">
      <ScreenHeader
        back="home"
        title={t("dictation.title")}
        subtitle={mic ? t("dictation.subtitleMic") : t("dictation.subtitle")}
        actions={
          <>
            <ToggleGroup
              type="single"
              value={mode}
              onValueChange={switchMode}
              aria-label={t("dictation.mode")}
            >
              <ToggleGroupItem value="mic">{t("dictation.mode.mic")}</ToggleGroupItem>
              <ToggleGroupItem value="demo">{t("dictation.mode.demo")}</ToggleGroupItem>
            </ToggleGroup>
            <Button variant="ghost" onClick={clear} disabled={segments.length === 0}>
              <Eraser />
              {t("dictation.clear")}
            </Button>
            {!mic &&
              (playing ? (
                <Button variant="outline" onClick={stop}>
                  <Square className="fill-current" />
                  {t("dictation.stop")}
                </Button>
              ) : (
                <Button onClick={simulate}>
                  <Play className="fill-current" />
                  {t("dictation.simulate")}
                </Button>
              ))}
          </>
        }
      />
      <div className="grid gap-6 lg:min-h-0 lg:flex-1 lg:grid-cols-[minmax(0,1fr)_23rem]">
        <LiveTranscript
          className="h-[32rem] lg:h-auto"
          segments={segments}
          showUnstableTail={params.show_unstable_tail}
          live={mic ? listening : playing}
          staleDropped={mic ? live.state.transcript.staleDropped : state.staleDropped}
          emptyMessage={mic ? t("liveSession.empty") : undefined}
        />
        {/* Padding + negative margin keep the focus rings visible in the scroller. */}
        <div className="-m-1.5 flex flex-col gap-5 p-1.5 lg:min-h-0 lg:overflow-y-auto">
          {mic && (
            <LiveSessionPanel
              state={live.state}
              available={live.available}
              shortcut={shortcut}
              models={models}
              microphones={microphones}
              level={live.level}
              onArm={(v) => void live.configure(v, profile, slider)}
              onStart={() => void live.start()}
              onStop={() => void live.stop()}
              onMicChange={(mic) => void live.setMic(mic)}
              onRefreshMicrophones={refreshMicrophones}
              onCorrectionChange={(m) => void live.setCorrection(m)}
              onOpenModels={() => {
                window.location.hash = "models";
              }}
            />
          )}
          <LiveControls
            profile={profile}
            onProfileChange={setProfile}
            slider={slider}
            onSliderChange={setSlider}
            params={params}
            paramsSource={source}
            disabled={mic ? listening : playing}
          />
        </div>
      </div>
    </ScreenFrame>
  );
}
