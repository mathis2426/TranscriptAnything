// Word-level diff between two revisions of a segment, so that the UI only
// animates the words that changed (doc 06, §2.3 and §2.6).

export type DiffOp =
  | { type: "equal"; text: string; prevIndex: number; nextIndex: number }
  | { type: "insert"; text: string; nextIndex: number }
  | { type: "delete"; text: string; prevIndex: number };

/**
 * Longest-common-subsequence diff of two token lists. Ops are in reading
 * order; at a change point deletions come before insertions. Segments are
 * short (a sentence), so the O(n·m) table is fine.
 */
export function diffWords(prev: readonly string[], next: readonly string[]): DiffOp[] {
  // Common prefix and suffix first: live revisions usually only touch the tail.
  let head = 0;
  while (head < prev.length && head < next.length && prev[head] === next[head]) head++;
  let tail = 0;
  while (
    tail < prev.length - head &&
    tail < next.length - head &&
    prev[prev.length - 1 - tail] === next[next.length - 1 - tail]
  ) {
    tail++;
  }

  const ops: DiffOp[] = [];
  for (let i = 0; i < head; i++) {
    ops.push({ type: "equal", text: next[i]!, prevIndex: i, nextIndex: i });
  }

  const a = prev.slice(head, prev.length - tail);
  const b = next.slice(head, next.length - tail);
  // lcs[i][j] = LCS length of a[i..] and b[j..].
  const lcs: number[][] = Array.from({ length: a.length + 1 }, () =>
    new Array<number>(b.length + 1).fill(0),
  );
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      lcs[i]![j] =
        a[i] === b[j]
          ? lcs[i + 1]![j + 1]! + 1
          : Math.max(lcs[i + 1]![j]!, lcs[i]![j + 1]!);
    }
  }
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      ops.push({ type: "equal", text: b[j]!, prevIndex: head + i, nextIndex: head + j });
      i++;
      j++;
    } else if (j >= b.length || (i < a.length && lcs[i + 1]![j]! >= lcs[i]![j + 1]!)) {
      ops.push({ type: "delete", text: a[i]!, prevIndex: head + i });
      i++;
    } else {
      ops.push({ type: "insert", text: b[j]!, nextIndex: head + j });
      j++;
    }
  }

  for (let k = 0; k < tail; k++) {
    const p = prev.length - tail + k;
    const n = next.length - tail + k;
    ops.push({ type: "equal", text: next[n]!, prevIndex: p, nextIndex: n });
  }
  return ops;
}

/** Indices in `next` of the words that are new or changed since `prev`. */
export function changedIndices(prev: readonly string[], next: readonly string[]): Set<number> {
  const out = new Set<number>();
  for (const op of diffWords(prev, next)) {
    if (op.type === "insert") out.add(op.nextIndex);
  }
  return out;
}

/**
 * Carries React keys from one revision to the next: unchanged words keep
 * their key (no re-mount, no animation), new or changed words get a fresh key
 * from `freshKey` (mounted, so their fade-in runs).
 */
export function carryKeys(
  prev: readonly string[],
  prevKeys: readonly string[],
  next: readonly string[],
  freshKey: () => string,
): string[] {
  const keys = new Array<string>(next.length);
  for (const op of diffWords(prev, next)) {
    if (op.type === "equal") keys[op.nextIndex] = prevKeys[op.prevIndex] ?? freshKey();
    else if (op.type === "insert") keys[op.nextIndex] = freshKey();
  }
  return keys;
}
