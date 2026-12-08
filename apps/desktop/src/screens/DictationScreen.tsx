import { Eraser, Play, Square } from "lucide-react";
import { useEffect, useMemo, useReducer, useRef, useState } from "react";
import { toast } from "sonner";
import { LiveControls } from "@/components/LiveControls";
import { LiveTranscript } from "@/components/LiveTranscript";
import { Button } from "@/components/ui/button";
import { emptyLiveState, liveReducer, orderedSegments } from "@/lib/liveStore";
import { useT } from "@/lib/preferences";
import { type Playback, parseScenario, playScenario } from "@/lib/simulator";
import { useLiveParams } from "@/lib/useLiveParams";
import scenarioJson from "@/scenarios/dictation-demo.json";
import { type LanguageProfile, PRESET_SLIDER_VALUE } from "@/types/core";
import { ScreenHeader } from "./EmptyState";

const scenario = parseScenario(scenarioJson);

export function DictationScreen() {
  const t = useT();
  const [profile, setProfile] = useState<LanguageProfile>({ kind: "fr_en_mixed" });
  const [slider, setSlider] = useState(PRESET_SLIDER_VALUE.balanced);
  const { params, source } = useLiveParams(slider);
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

  const clear = () => {
    stop();
    dispatch({ type: "reset" });
  };

  const segments = useMemo(() => orderedSegments(state), [state]);

  return (
    <div className="flex h-full min-h-0 flex-col gap-6 p-8">
      <ScreenHeader
        title={t("dictation.title")}
        subtitle={t("dictation.subtitle")}
        actions={
          <>
            <Button variant="ghost" onClick={clear} disabled={segments.length === 0}>
              <Eraser />
              {t("dictation.clear")}
            </Button>
            {playing ? (
              <Button variant="outline" onClick={stop}>
                <Square className="fill-current" />
                {t("dictation.stop")}
              </Button>
            ) : (
              <Button onClick={simulate}>
                <Play className="fill-current" />
                {t("dictation.simulate")}
              </Button>
            )}
          </>
        }
      />
      <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_22rem] gap-6">
        <LiveTranscript
          segments={segments}
          showUnstableTail={params.show_unstable_tail}
          live={playing}
          staleDropped={state.staleDropped}
        />
        <LiveControls
          className="self-start"
          profile={profile}
          onProfileChange={setProfile}
          slider={slider}
          onSliderChange={setSlider}
          params={params}
          paramsSource={source}
          disabled={playing}
        />
      </div>
    </div>
  );
}
