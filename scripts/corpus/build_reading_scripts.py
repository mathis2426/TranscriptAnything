"""Builds the corpus reading sheets and their annotated references.

Input: an annotated script (``fixtures/corpus/scripts/lot*.txt``), one line
per utterance: ``<recording>|<category>|<text>``. Markup inside ``<text>``:

* ``{english words}``: words spoken in English (``lang: en``);
* ``~word``: English word gallicised ("pusher"): ``lang: fr, francized``;
* ``@Name``: proper noun / acronym (``lang: other``);
* ``[words|reason]``: expected deletion edit (``self_repair``, ``filler``,
  ``repetition``, ``voice_command``);
* a leading ``!`` marks a counter-example (no edit expected).

Outputs, for each recording ``<rec>``:

* ``fixtures/corpus/<domain>/<rec>.ref.jsonl`` (``reference.schema.json``,
  utterance ids ``<rec>_001``…; ``t0``/``t1`` are added after recording);
* ``docs/corpus-<lot>-a-lire.md``: the sheet the speaker reads (no markup).

Usage: ``python scripts/corpus/build_reading_scripts.py fixtures/corpus/scripts/lot1.txt``
"""

from __future__ import annotations

import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path

DOMAINS = {"cs": "codeswitch", "sr": "selfrepair", "dic": "dictation"}
REASONS = {"self_repair", "filler", "repetition", "voice_command"}
# Schema categories; filler/repetition/voice_command lines are "self_repair"
# utterances whose edit reason tells the type.
CATEGORY_OF = {
    "filler": "self_repair",
    "repetition": "self_repair",
    "voice_command": "self_repair",
}
TOKEN = re.compile(r"\[|\]|\{|\}|\|[a-z_]+|[^\s\[\]{}|]+")


@dataclass
class Utterance:
    recording: str
    kind: str
    words: list[dict] = field(default_factory=list)
    edits: list[dict] = field(default_factory=list)
    counter_example: bool = False

    @property
    def plain(self) -> str:
        return " ".join(w["text"] for w in self.words)


def parse_text(text: str) -> tuple[list[dict], list[dict]]:
    words: list[dict] = []
    edits: list[dict] = []
    in_en = False
    edit_start: int | None = None
    reason: str | None = None
    for tok in TOKEN.findall(text):
        if tok == "{":
            if in_en:
                raise ValueError(f"nested '{{' in: {text}")
            in_en = True
        elif tok == "}":
            if not in_en:
                raise ValueError(f"unbalanced '}}' in: {text}")
            in_en = False
        elif tok == "[":
            if edit_start is not None:
                raise ValueError(f"nested '[' in: {text}")
            edit_start, reason = len(words), None
        elif tok.startswith("|"):
            reason = tok[1:]
            if edit_start is None or reason not in REASONS:
                raise ValueError(f"bad edit reason {tok!r} in: {text}")
        elif tok == "]":
            if edit_start is None or reason is None or len(words) == edit_start:
                raise ValueError(f"empty or unclosed edit in: {text}")
            edits.append(
                {"op": "delete", "span": {"start": edit_start, "end": len(words)}, "reason": reason}
            )
            edit_start = None
        elif tok.startswith("~"):
            words.append({"text": tok[1:], "lang": "fr", "francized": True})
        elif tok.startswith("@"):
            words.append({"text": tok[1:], "lang": "other"})
        else:
            words.append({"text": tok, "lang": "en" if in_en else "fr"})
    if in_en or edit_start is not None:
        raise ValueError(f"unclosed markup in: {text}")
    return words, edits


def parse_script(path: Path) -> tuple[list[tuple[str, str]], list[Utterance]]:
    """Returns the section titles (recording, title) and the utterances."""
    sections: list[tuple[str, str]] = []
    utterances: list[Utterance] = []
    for n, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("# "):
            continue
        if line.startswith("## "):
            rec, _, title = line[3:].partition("—")
            sections.append((rec.strip(), title.strip()))
            continue
        counter = line.startswith("!")
        rec, kind, text = (line[1:] if counter else line).split("|", 2)
        try:
            words, edits = parse_text(text)
        except ValueError as e:
            raise ValueError(f"{path}:{n}: {e}") from None
        if counter and edits:
            raise ValueError(f"{path}:{n}: a counter-example cannot have edits")
        utterances.append(Utterance(rec, kind, words, edits, counter))
    return sections, utterances


def reference_lines(utterances: list[Utterance]) -> dict[str, list[dict]]:
    by_rec: dict[str, list[dict]] = {}
    for u in utterances:
        lines = by_rec.setdefault(u.recording, [])
        domain = u.recording.split("_")[0]
        line = {
            "id": f"{u.recording}_{len(lines) + 1:03d}",
            "audio": f"audio/{DOMAINS[domain]}/{u.recording}.wav",
            "category": "counter_example" if u.counter_example else CATEGORY_OF.get(u.kind, u.kind),
            "speaker": "spk_a",
            "style": "read",
            "words": u.words,
        }
        if domain == "sr":
            line["edits"] = u.edits
            line["counter_example"] = u.counter_example
            if u.kind in CATEGORY_OF:
                line["notes"] = u.kind
        lines.append(line)
    return by_rec


def reading_sheet(lot: str, sections: list[tuple[str, str]], utterances: list[Utterance]) -> str:
    out = [
        f"# Textes à lire à voix haute — {lot}",
        "",
        "Ces phrases servent à mesurer la qualité de la transcription (mélange français/anglais,",
        "phrases où l'on se corrige). Elles restent sur votre PC : rien n'est envoyé sur Internet.",
        "",
        "## Comment enregistrer",
        "",
        "1. Branchez un micro (écouteurs avec micro, casque ou webcam) et installez-vous au calme.",
        "2. Ouvrez l'application Windows **Enregistreur audio** (ou « Enregistreur vocal »).",
        "3. Faites **un enregistrement par partie** ci-dessous, nommé comme indiqué",
        "   (ex. `cs_0001`).",
        "4. Lisez chaque phrase **naturellement**, comme si vous parliez à un collègue, puis",
        "   **attendez 2 secondes** avant la suivante. Ne lisez **pas** les numéros.",
        "5. Prononcez les mots anglais comme vous le faites d'habitude.",
        "6. Si vous vous trompez, relisez simplement la phrase entière.",
        "7. Envoyez-moi les fichiers audio dans la conversation.",
        "",
        "Dans la 2e partie, les hésitations (« euh ») et les corrections (« non pardon ») sont",
        "**écrites exprès** : lisez-les telles quelles, c'est ce qu'on veut tester.",
        "",
    ]
    for rec, title in sections:
        out += [f"## Enregistrement `{rec}` — {title}", ""]
        for i, u in enumerate((u for u in utterances if u.recording == rec), 1):
            out.append(f"{i}. {u.plain}")
        out.append("")
    return "\n".join(out)


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print(__doc__)
        return 2
    script = Path(argv[1])
    root = Path(__file__).resolve().parents[2]
    lot = script.stem
    sections, utterances = parse_script(script)
    for rec, lines in reference_lines(utterances).items():
        dest = root / "fixtures" / "corpus" / DOMAINS[rec.split("_")[0]] / f"{rec}.ref.jsonl"
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(
            "".join(json.dumps(line, ensure_ascii=False) + "\n" for line in lines), encoding="utf-8"
        )
        print(f"{dest.relative_to(root)}: {len(lines)} énoncés")
    sheet = root / "docs" / f"corpus-{lot}-a-lire.md"
    text = reading_sheet(lot.replace("lot", "lot "), sections, utterances)
    sheet.write_text(text, encoding="utf-8")
    print(f"{sheet.relative_to(root)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
