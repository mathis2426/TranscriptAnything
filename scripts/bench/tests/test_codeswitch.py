"""Tests of the code-switching metrics (hand-computed examples)."""

from __future__ import annotations

from pathlib import Path

import pytest

from tabench.codeswitch import (
    DriftParams,
    analyse_utterance,
    check_drift,
    evaluate_codeswitch,
    switch_boundaries,
    switch_zone,
)
from tabench.io import Token, Utterance, load_utterances, pair_utterances

FEATURE_LANGS = ["fr", "fr", "en", "fr", "en", "fr", "fr", "en"]
FEATURE = "on doit push la feature avant la deadline".split()


def toks(words: list[str], langs: list[str | None] | None = None) -> list[Token]:
    langs = langs or [None] * len(words)
    return [Token(w, lang) for w, lang in zip(words, langs, strict=True)]


def test_switch_boundaries_and_zone() -> None:
    # on/fr doit/fr push/en la/fr feature/en avant/fr la/fr deadline/en
    assert switch_boundaries(FEATURE_LANGS) == [(1, 2), (2, 3), (3, 4), (4, 5), (6, 7)]
    # Every word but "on" differs from its previous or next word.
    assert switch_zone(FEATURE_LANGS, 1) == {1, 2, 3, 4, 5, 6, 7}
    assert switch_zone(FEATURE_LANGS, 2) == set(range(8))


def test_switch_zone_skips_other_words() -> None:
    langs = ["fr", "fr", "other", "en", "en", "en"]
    assert switch_boundaries(langs) == [(1, 3)]
    assert switch_zone(langs, 1) == {1, 2, 3}
    with pytest.raises(ValueError):
        switch_zone(langs, 0)


def test_feature_sentence_perfect() -> None:
    res = analyse_utterance(toks(FEATURE, FEATURE_LANGS), toks(FEATURE))
    assert res["overall"].wer == 0.0
    assert res["per_lang"]["fr"].n_ref == 5
    assert res["per_lang"]["en"].n_ref == 3
    assert res["switch"].n_ref == 7
    assert res["drift_events"] == []
    assert res["n_segments_evaluated"] == 1


def test_feature_sentence_jargon_francised() -> None:
    # "push" -> "pousse" (S on an EN word at a switch point) and an insertion
    # "euh" after "la" (FR word, in the zone).
    hyp = "on doit pousse la euh feature avant la deadline".split()
    res = analyse_utterance(toks(FEATURE, FEATURE_LANGS), toks(hyp))
    assert res["overall"].to_dict()["errors"] == 2
    assert res["per_lang"]["en"].subs == 1
    assert res["per_lang"]["en"].wer == pytest.approx(1 / 3)
    # Insertion attributed to the previous reference word "la" (fr).
    assert res["per_lang"]["fr"].ins == 1
    assert res["per_lang"]["fr"].wer == pytest.approx(1 / 5)
    assert res["switch"].wer == pytest.approx(2 / 7)


def test_drift_fr_translated_to_en() -> None:
    hyp = "we must push the feature before the deadline".split()
    res = analyse_utterance(toks(FEATURE, FEATURE_LANGS), toks(hyp))
    assert res["overall"].wer == pytest.approx(5 / 8)
    assert res["per_lang"]["fr"].wer == pytest.approx(5 / 5)
    assert res["per_lang"]["en"].wer == 0.0
    [event] = res["drift_events"]
    assert event["direction"] == "fr->en"
    # Heuristic on the reference: 3 EN out of 7 classified words ("on" is ambiguous).
    assert event["ref_foreign_share"] == pytest.approx(3 / 7)
    assert event["hyp_foreign_share"] == pytest.approx(1.0)
    assert event["excess"] == pytest.approx(4 / 7)
    assert event["ref_foreign_share_gold"] == pytest.approx(3 / 8)


def test_drift_en_translated_to_fr() -> None:
    ref = "we should ship the release next week".split()
    hyp = "nous devrions livrer la version la semaine prochaine".split()
    res = analyse_utterance(toks(ref, ["en"] * 7), toks(hyp))
    [event] = res["drift_events"]
    assert event["direction"] == "en->fr"


def test_no_drift_on_balanced_or_short_segments() -> None:
    params = DriftParams()
    # Balanced reference (50/50): not evaluated.
    assert (
        check_drift(["fr", "fr", "en", "en"], ["je", "pense", "the", "deadline"], ["en"] * 4)
        is None
    )
    # Too few words.
    assert check_drift(["fr", "fr"], ["je", "pense"], ["en", "en"], params) is None
    # Too few classified hypothesis words.
    assert (
        check_drift(["fr"] * 4, "il est là demain".split(), [None, None, "en", "en"], params)
        is None
    )


def test_engine_lang_tags_override_heuristic() -> None:
    ref = toks("la réunion est décalée à jeudi".split(), ["fr"] * 6)
    # Words unknown to the heuristic, but tagged "en" by the engine.
    hyp = [Token(w, "en") for w in "zorg blip florp quux wib".split()]
    res = analyse_utterance(ref, hyp)
    assert len(res["drift_events"]) == 1


def test_sliding_window_merges_events() -> None:
    fr = "je pense que nous devons finir le rapport avant demain soir".split()
    en = "i think that we must finish the report before tomorrow evening".split()
    ref = toks(fr + fr, ["fr"] * 22)
    hyp = toks(fr + en)  # second sentence drifted to English
    res = analyse_utterance(ref, hyp, drift=DriftParams(window=6))
    assert len(res["drift_events"]) == 1
    event = res["drift_events"][0]
    assert event["start"] >= 6 and event["end"] == 22
    whole = analyse_utterance(ref, hyp, drift=DriftParams(window=0))
    # On the whole utterance, half English: excess ~0.5 -> drift as well.
    assert len(whole["drift_events"]) == 1


def test_rendez_vous_monolingual_no_switch() -> None:
    ref = toks("rendez-vous lundi non pardon mardi".split(), ["fr"] * 5)
    res = analyse_utterance(ref, toks("rendez-vous lundi non pardon mardi".split()))
    assert res["n_boundaries"] == 0
    assert res["switch"].n_ref == 0
    assert res["drift_events"] == []


def _pairs(examples_dir: Path, hyp: str) -> list[tuple[Utterance, Utterance]]:
    refs = load_utterances(examples_dir / "codeswitch_demo.ref.jsonl")
    hyps = load_utterances(examples_dir / hyp)
    pairs, missing, extra = pair_utterances(refs, hyps)
    assert missing == [] and extra == []
    return pairs


def test_corpus_good_engine(examples_dir: Path) -> None:
    res = evaluate_codeswitch(_pairs(examples_dir, "codeswitch_demo.hyp_good.jsonl"))
    s = res["summary"]
    # 45 reference words; errors: "then"->"den" and "build"->"bild" (both EN,
    # both at switch points). Typographic apostrophe of "I’ll" is normalised.
    assert s["n_ref"] == 45
    assert s["wer"] == pytest.approx(2 / 45)
    assert s["wer_fr"] == 0.0
    assert s["wer_en"] == pytest.approx(2 / 18)
    assert s["n_switch_points"] == 7
    assert s["n_switch_zone_words"] == 11
    assert s["switch_wer"] == pytest.approx(2 / 11)
    assert s["drift_events"] == 0
    # cs_0002 (6 FR / 7 EN) is balanced and not evaluated.
    assert s["drift_segments_evaluated"] == 4
    assert res["per_category"]["mono_fr"]["wer"] == 0.0


def test_corpus_drifting_engine(examples_dir: Path) -> None:
    res = evaluate_codeswitch(_pairs(examples_dir, "codeswitch_demo.hyp_drift.jsonl"))
    s = res["summary"]
    assert s["wer"] == pytest.approx(12 / 45)
    assert s["wer_fr"] == pytest.approx(12 / 27)
    assert s["switch_wer"] == pytest.approx(4 / 11)
    assert s["drift_events"] == 2
    assert [e["id"] for e in res["drift"]["events"]] == ["cs_0001", "cs_0003"]
