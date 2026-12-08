"""Loading of references, hypotheses, edits and results.

Formats are described by the JSON Schemas of ``fixtures/schema/``:

- references: JSONL, one utterance per line (``reference.schema.json``),
  with ``id`` and either ``words`` (strings or ``{"text", "lang"}`` objects)
  or ``text``;
- hypotheses: JSONL (``hypothesis.schema.json``), ``id`` and ``text`` or
  ``words`` (an engine may give a ``lang`` per word);
- plain ``.txt`` files are also accepted for references and hypotheses: one
  utterance per line, ids are the line numbers (``"1"``, ``"2"``…).

Loaders raise :class:`FormatError` on malformed input rather than guessing.
"""

from __future__ import annotations

import json
from collections.abc import Iterator
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from tabench.normalize import tokenize

VALID_LANGS = frozenset({"fr", "en", "other"})


class FormatError(ValueError):
    """Raised when an input file does not follow the expected format."""


@dataclass(frozen=True)
class Token:
    """A normalised token with an optional language label."""

    text: str
    lang: str | None = None


@dataclass
class Utterance:
    """A reference or hypothesis utterance.

    ``raw_words`` keeps the words as written in the file (indices of cleaning
    edits refer to them); ``tokens`` are produced by :meth:`normalised`.
    """

    id: str
    raw_words: list[str]
    raw_langs: list[str | None]
    category: str | None = None
    edits: list[dict[str, Any]] = field(default_factory=list)
    counter_example: bool = False
    extra: dict[str, Any] = field(default_factory=dict)

    def normalised(
        self,
        *,
        keep_case: bool = False,
        keep_punct: bool = False,
        split_elisions: bool = False,
    ) -> list[Token]:
        """Normalises each word; a word may yield 0, 1 or several tokens.

        Tokens inherit the language of the word they come from.
        """
        out: list[Token] = []
        for word, lang in zip(self.raw_words, self.raw_langs, strict=True):
            for tok in tokenize(
                word, keep_case=keep_case, keep_punct=keep_punct, split_elisions=split_elisions
            ):
                out.append(Token(tok, lang))
        return out

    @property
    def has_langs(self) -> bool:
        """Whether every word carries a language label."""
        return bool(self.raw_words) and all(lang is not None for lang in self.raw_langs)


def iter_jsonl(path: Path) -> Iterator[tuple[int, dict[str, Any]]]:
    """Yields ``(line_number, object)`` for each non-blank line."""
    with path.open(encoding="utf-8") as fh:
        for lineno, line in enumerate(fh, start=1):
            if not line.strip():
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError as exc:
                raise FormatError(f"{path}:{lineno}: invalid JSON ({exc.msg})") from exc
            if not isinstance(obj, dict):
                raise FormatError(f"{path}:{lineno}: expected a JSON object")
            yield lineno, obj


def _parse_words(obj: dict[str, Any], where: str) -> tuple[list[str], list[str | None]]:
    if "words" in obj:
        words = obj["words"]
        if not isinstance(words, list):
            raise FormatError(f"{where}: 'words' must be a list")
        texts: list[str] = []
        langs: list[str | None] = []
        for k, w in enumerate(words):
            if isinstance(w, str):
                texts.append(w)
                langs.append(None)
            elif isinstance(w, dict) and isinstance(w.get("text"), str):
                lang = w.get("lang")
                if lang is not None and lang not in VALID_LANGS:
                    raise FormatError(f"{where}: word {k} has invalid lang {lang!r}")
                texts.append(w["text"])
                langs.append(lang)
            else:
                raise FormatError(f"{where}: word {k} must be a string or {{'text': ...}}")
        return texts, langs
    if "text" in obj:
        if not isinstance(obj["text"], str):
            raise FormatError(f"{where}: 'text' must be a string")
        texts = obj["text"].split()
        return texts, [None] * len(texts)
    raise FormatError(f"{where}: needs 'words' or 'text'")


def utterance_from_obj(obj: dict[str, Any], where: str) -> Utterance:
    """Builds an :class:`Utterance` from a decoded JSON object."""
    uid = obj.get("id")
    if not isinstance(uid, str) or not uid:
        raise FormatError(f"{where}: missing string 'id'")
    texts, langs = _parse_words(obj, where)
    edits = obj.get("edits", [])
    if not isinstance(edits, list):
        raise FormatError(f"{where}: 'edits' must be a list")
    known = {"id", "words", "text", "category", "edits", "counter_example"}
    return Utterance(
        id=uid,
        raw_words=texts,
        raw_langs=langs,
        category=obj.get("category"),
        edits=edits,
        counter_example=bool(obj.get("counter_example", False)),
        extra={k: v for k, v in obj.items() if k not in known},
    )


def load_utterances(path: str | Path) -> dict[str, Utterance]:
    """Loads a reference or hypothesis file (``.jsonl`` or ``.txt``).

    Returns:
        Utterances by id, in file order.

    Raises:
        FormatError: malformed file or duplicate id.
    """
    p = Path(path)
    out: dict[str, Utterance] = {}
    if p.suffix == ".txt":
        with p.open(encoding="utf-8") as fh:
            for lineno, line in enumerate(fh, start=1):
                texts = line.split()
                out[str(lineno)] = Utterance(str(lineno), texts, [None] * len(texts))
        return out
    for lineno, obj in iter_jsonl(p):
        utt = utterance_from_obj(obj, f"{p}:{lineno}")
        if utt.id in out:
            raise FormatError(f"{p}:{lineno}: duplicate id {utt.id!r}")
        out[utt.id] = utt
    return out


def pair_utterances(
    refs: dict[str, Utterance], hyps: dict[str, Utterance]
) -> tuple[list[tuple[Utterance, Utterance]], list[str], list[str]]:
    """Pairs references with hypotheses by id.

    A reference without hypothesis is paired with an empty hypothesis (all
    its words count as deletions).

    Returns:
        ``(pairs, missing_ids, extra_ids)``: pairs in reference order, ids
        without hypothesis, hypothesis ids absent from the reference (ignored).
    """
    pairs: list[tuple[Utterance, Utterance]] = []
    missing: list[str] = []
    for uid, ref in refs.items():
        hyp = hyps.get(uid)
        if hyp is None:
            missing.append(uid)
            hyp = Utterance(uid, [], [])
        pairs.append((ref, hyp))
    extra = [uid for uid in hyps if uid not in refs]
    return pairs, missing, extra


def write_json(obj: Any, path: str | Path) -> None:
    """Writes ``obj`` as pretty UTF-8 JSON, creating parent directories."""
    p = Path(path)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
