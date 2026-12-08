// Live transcript state: the latest revision of every segment, in order of
// appearance. Stale events (older `rev`) are ignored (doc 06, §2.3).

import type { JobEvent, Segment } from "@/types/core";

export interface LiveState {
  /** Segment ids in order of first appearance. */
  order: number[];
  byId: Record<number, Segment>;
  /** Number of events dropped because they were older than the shown revision. */
  staleDropped: number;
}

export const emptyLiveState: LiveState = { order: [], byId: {}, staleDropped: 0 };

export function applySegment(state: LiveState, segment: Segment): LiveState {
  const current = state.byId[segment.id];
  if (current !== undefined && segment.rev <= current.rev) {
    // Same revision again is a no-op; an older one is stale.
    return segment.rev < current.rev
      ? { ...state, staleDropped: state.staleDropped + 1 }
      : state;
  }
  return {
    ...state,
    order: current === undefined ? [...state.order, segment.id] : state.order,
    byId: { ...state.byId, [segment.id]: segment },
  };
}

export type LiveAction = { type: "event"; event: JobEvent } | { type: "reset" };

export function liveReducer(state: LiveState, action: LiveAction): LiveState {
  if (action.type === "reset") return emptyLiveState;
  const { event } = action;
  return event.type === "segment_updated" ? applySegment(state, event.segment) : state;
}

export function orderedSegments(state: LiveState): Segment[] {
  return state.order.map((id) => state.byId[id]).filter((s): s is Segment => s !== undefined);
}
