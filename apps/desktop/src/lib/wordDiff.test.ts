import { describe, expect, it } from "vitest";
import { carryKeys, changedIndices, diffWords } from "./wordDiff";

const s = (text: string) => (text === "" ? [] : text.split(" "));

/** Rebuilds `prev` and `next` from the ops: the diff must be lossless. */
function replay(prev: string[], next: string[]) {
  const ops = diffWords(prev, next);
  const fromPrev = ops.filter((o) => o.type !== "insert").map((o) => o.text);
  const fromNext = ops.filter((o) => o.type !== "delete").map((o) => o.text);
  expect(fromPrev).toEqual(prev);
  expect(fromNext).toEqual(next);
  return ops;
}

describe("diffWords", () => {
  it("appending words only inserts at the tail", () => {
    const ops = replay(s("on doit"), s("on doit push la"));
    expect(ops.map((o) => o.type)).toEqual(["equal", "equal", "insert", "insert"]);
  });

  it("a corrected word is a delete + insert, neighbours are equal", () => {
    const ops = replay(s("on doit pouche la"), s("on doit push la"));
    expect(ops.map((o) => o.type)).toEqual(["equal", "equal", "delete", "insert", "equal"]);
    expect(changedIndices(s("on doit pouche la"), s("on doit push la"))).toEqual(new Set([2]));
  });

  it("insertion in the middle does not mark the following words", () => {
    expect(changedIndices(s("rendez-vous mardi"), s("rendez-vous lundi non mardi"))).toEqual(
      new Set([1, 2]),
    );
  });

  it("handles empty sides and identical lists", () => {
    replay([], s("a b"));
    replay(s("a b"), []);
    expect(changedIndices(s("a b c"), s("a b c")).size).toBe(0);
  });

  it("handles repeated words", () => {
    replay(s("je je pense"), s("je pense"));
    replay(s("la la la"), s("la x la"));
    expect(changedIndices(s("je je pense"), s("je pense")).size).toBe(0);
  });
});

describe("carryKeys", () => {
  it("keeps keys of unchanged words and creates keys for new ones", () => {
    let n = 0;
    const fresh = () => `k${n++}`;
    const k1 = carryKeys([], [], s("on doit pouche"), fresh);
    expect(k1).toEqual(["k0", "k1", "k2"]);
    const k2 = carryKeys(s("on doit pouche"), k1, s("on doit push la"), fresh);
    expect(k2).toEqual(["k0", "k1", "k3", "k4"]);
  });
});
