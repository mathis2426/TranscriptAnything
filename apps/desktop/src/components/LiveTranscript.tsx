// Live transcript view (doc 06, §2.6).
//
// - provisional tail greyed, stable prefix in ink, cleaned segments marked;
// - hover on a cleaned segment shows the verbatim with deletions struck;
// - 150–200 ms fade on changed words only (stable React keys from the word diff);
// - no visual revision above the last two segments, autoscroll only when the
//   user is at the bottom, "reduce animations" honoured.

import { ArrowDown, Sparkle, Undo2 } from "lucide-react";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { HoverCard, HoverCardContent, HoverCardTrigger } from "@/components/ui/hover-card";
import { Badge, Card, Label, Separator } from "@/components/ui/misc";
import { Switch } from "@/components/ui/switch";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { type TFunction, usePreferences, useT } from "@/lib/preferences";
import {
  type Layer,
  type Token,
  type ViewOptions,
  hasCleaning,
  segmentTokens,
  tokenDiffKey,
  verbatimTokens,
} from "@/lib/segmentView";
import { cn } from "@/lib/utils";
import { carryKeys } from "@/lib/wordDiff";
import type { EditReason, Segment, SegmentState } from "@/types/core";

/** Only the last N segments may still change visually (doc 06 §2.6). */
const REVISABLE_TAIL = 2;
const AT_BOTTOM_PX = 32;

export interface LiveTranscriptProps {
  segments: readonly Segment[];
  /** From `LiveParams.show_unstable_tail`. */
  showUnstableTail: boolean;
  live: boolean;
  staleDropped?: number;
  /** Shown when there is no segment yet (defaults to the demo hint). */
  emptyMessage?: string;
  className?: string;
}

export function LiveTranscript({
  segments,
  showUnstableTail,
  live,
  staleDropped = 0,
  emptyMessage,
  className,
}: LiveTranscriptProps) {
  const t = useT();
  const { reduceMotion, setReduceMotion } = usePreferences();
  const [layer, setLayer] = useState<Layer>("clean");
  const [showCorrections, setShowCorrections] = useState(false);
  const [reverted, setReverted] = useState<ReadonlySet<number>>(new Set());

  const shown = useFrozenHead(segments);

  // Autoscroll only when the user is already at the bottom.
  const scrollRef = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  const [behind, setBehind] = useState(false);
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    if (atBottom.current) el.scrollTop = el.scrollHeight;
    else if (shown.length > 0) setBehind(true);
  }, [shown]);
  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    atBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < AT_BOTTOM_PX;
    if (atBottom.current) setBehind(false);
  };
  const jumpToBottom = () => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior: reduceMotion ? "auto" : "smooth" });
    atBottom.current = true;
    setBehind(false);
  };

  const toggleRevert = (id: number) =>
    setReverted((prev) => {
      const next = new Set(prev);
      if (!next.delete(id)) next.add(id);
      return next;
    });

  return (
    <Card className={cn("flex min-h-0 flex-col", className)} data-reduce-motion={reduceMotion ? "" : undefined}>
      <header className="flex flex-wrap items-center gap-x-5 gap-y-3 px-6 pt-5 pb-4">
        <div className="mr-auto flex items-center gap-2.5">
          <h2 className="text-lg font-bold">{t("live.title")}</h2>
          {live ? (
            <Badge variant="live">
              <span className="ta-live-dot size-1.5 rounded-full bg-live" aria-hidden />
              {t("live.live")}
            </Badge>
          ) : (
            <Badge variant="outline">{t("live.idle")}</Badge>
          )}
        </div>
        <ToggleGroup
          type="single"
          value={layer}
          onValueChange={(v) => v && setLayer(v as Layer)}
          aria-label={t("live.layer")}
        >
          <ToggleGroupItem value="verbatim">{t("live.layer.verbatim")}</ToggleGroupItem>
          <ToggleGroupItem value="clean">{t("live.layer.clean")}</ToggleGroupItem>
        </ToggleGroup>
        <Label className="font-normal text-muted-foreground">
          <Switch
            checked={showCorrections}
            onCheckedChange={setShowCorrections}
            disabled={layer === "verbatim"}
          />
          {t("live.showCorrections")}
        </Label>
        <Label className="font-normal text-muted-foreground">
          <Switch checked={reduceMotion} onCheckedChange={setReduceMotion} />
          {t("live.reduceMotion")}
        </Label>
      </header>
      <Separator className="bg-border/70" />

      <div className="relative min-h-0 flex-1">
        <div
          ref={scrollRef}
          onScroll={onScroll}
          className="h-full overflow-y-auto px-6 py-6 [overflow-anchor:auto]"
          aria-live="polite"
        >
          {shown.length === 0 ? (
            <p className="mx-auto max-w-sm py-20 text-center text-[15px] leading-relaxed text-muted-foreground">
              {emptyMessage ?? t("live.empty")}
            </p>
          ) : (
            <ol className="mx-auto max-w-[46rem] space-y-4">
              {shown.map((segment) => (
                <SegmentLine
                  key={segment.id}
                  segment={segment}
                  t={t}
                  reverted={reverted.has(segment.id)}
                  onToggleRevert={() => toggleRevert(segment.id)}
                  opts={{
                    layer: reverted.has(segment.id) ? "verbatim" : layer,
                    showCorrections,
                    showUnstableTail,
                  }}
                />
              ))}
            </ol>
          )}
        </div>
        {behind && (
          <Button
            size="sm"
            variant="outline"
            onClick={jumpToBottom}
            className="absolute bottom-4 left-1/2 -translate-x-1/2 shadow-float"
          >
            <ArrowDown />
            {t("live.jumpToBottom")}
          </Button>
        )}
      </div>

      <Separator className="bg-border/70" />
      <footer className="flex flex-wrap items-center gap-x-4 gap-y-1 px-6 py-3 text-xs text-muted-foreground">
        {(["provisional", "final", "cleaned", "sealed"] as const).map((s) => (
          <span key={s} className="inline-flex items-center gap-1.5">
            <StateDot state={s} />
            {t(`live.state.${s}`)}
          </span>
        ))}
        {staleDropped > 0 && <span className="ml-auto">{t("live.stale", { count: staleDropped })}</span>}
      </footer>
    </Card>
  );
}

/**
 * Segments above the last `REVISABLE_TAIL` keep the revision they were last
 * shown with: late revisions are stored but not drawn, so nothing above the
 * active lines reflows.
 */
function useFrozenHead(segments: readonly Segment[]): Segment[] {
  const shownRef = useRef(new Map<number, Segment>());
  return useMemo(() => {
    const shownById = shownRef.current;
    const ids = new Set(segments.map((s) => s.id));
    for (const id of shownById.keys()) if (!ids.has(id)) shownById.delete(id);
    return segments.map((s, i) => {
      const prev = shownById.get(s.id);
      const revisable = i >= segments.length - REVISABLE_TAIL;
      const shown = prev === undefined || revisable ? s : prev;
      shownById.set(s.id, shown);
      return shown;
    });
  }, [segments]);
}

/** Keys that survive across revisions for unchanged words (see `carryKeys`). */
function useStableKeys(ids: readonly string[]): string[] {
  const ref = useRef({ ids: [] as readonly string[], keys: [] as string[], next: 0 });
  const signature = ids.join("\u0001");
  return useMemo(() => {
    const r = ref.current;
    let next = r.next;
    const keys = carryKeys(r.ids, r.keys, ids, () => `w${next++}`);
    ref.current = { ids, keys, next };
    return keys;
  }, [signature]);
}

function formatTime(seconds: number | undefined): string {
  if (seconds === undefined) return "";
  const s = Math.floor(seconds);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

const STATE_DOT: Record<SegmentState, string> = {
  provisional: "bg-live",
  final: "bg-foreground/70",
  cleaned: "bg-cleaned",
  sealed: "bg-muted-foreground/40",
};

function StateDot({ state, className }: { state: SegmentState; className?: string }) {
  return (
    <span
      aria-hidden
      className={cn("inline-block size-1.5 shrink-0 rounded-full", STATE_DOT[state], className)}
    />
  );
}

function Words({ tokens, ephemeral }: { tokens: Token[]; ephemeral: boolean }) {
  const keys = useStableKeys(tokens.map(tokenDiffKey));
  return (
    <>
      {tokens.map((tok, i) => (
        <span
          key={keys[i]}
          className="ta-word"
          data-kind={tok.kind}
          data-ephemeral={ephemeral && tok.kind === "deleted" ? "" : undefined}
        >
          {tok.spaceBefore ? " " : ""}
          <span className="ta-word-text">{tok.text}</span>
        </span>
      ))}
    </>
  );
}

function SegmentLine({
  segment,
  opts,
  reverted,
  onToggleRevert,
  t,
}: {
  segment: Segment;
  opts: ViewOptions;
  reverted: boolean;
  onToggleRevert(): void;
  t: TFunction;
}) {
  const tokens = segmentTokens(segment, opts);
  const cleaned = hasCleaning(segment);
  const text = (
    <Words tokens={tokens} ephemeral={opts.layer === "clean" && opts.showCorrections} />
  );

  return (
    <li className="grid grid-cols-[3.25rem_1fr] items-baseline gap-x-3">
      <span className="flex items-center gap-1.5 text-xs text-muted-foreground tabular-nums">
        <StateDot state={segment.state} className="translate-y-[-1px]" />
        <span title={t(`live.state.${segment.state}`)}>{formatTime(segment.words[0]?.t0)}</span>
      </span>
      <p className="text-[1.1875rem] leading-[1.75]">
        {cleaned ? (
          <HoverCard openDelay={250} closeDelay={120}>
            <HoverCardTrigger asChild>
              <span
                tabIndex={0}
                className="cursor-default rounded-sm decoration-cleaned/50 decoration-dotted underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring/40"
              >
                {text}
                <Sparkle
                  aria-label={t("live.cleanedMarker")}
                  className={cn(
                    "ml-1 inline size-3 -translate-y-1.5 fill-current",
                    reverted ? "text-muted-foreground/50" : "text-cleaned",
                  )}
                />
              </span>
            </HoverCardTrigger>
            <VerbatimCard segment={segment} reverted={reverted} onToggleRevert={onToggleRevert} t={t} />
          </HoverCard>
        ) : (
          text
        )}
      </p>
    </li>
  );
}

function VerbatimCard({
  segment,
  reverted,
  onToggleRevert,
  t,
}: {
  segment: Segment;
  reverted: boolean;
  onToggleRevert(): void;
  t: TFunction;
}) {
  const reasons = [...new Set(segment.edits.map((e) => e.reason))] as EditReason[];
  return (
    <HoverCardContent className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <span className="text-sm font-semibold text-soft-foreground">
          {t("live.verbatim")}
        </span>
        <div className="flex gap-1">
          {reasons.map((r) => (
            <Badge key={r} variant="cleaned">
              {t(`reason.${r}`)}
            </Badge>
          ))}
        </div>
      </div>
      <p className="text-[0.95rem] leading-relaxed">
        <Words tokens={verbatimTokens(segment)} ephemeral={false} />
      </p>
      <Button size="sm" variant="outline" onClick={onToggleRevert} className="w-full">
        <Undo2 />
        {reverted ? t("live.redoCleaning") : t("live.undoCleaning")}
      </Button>
    </HoverCardContent>
  );
}
