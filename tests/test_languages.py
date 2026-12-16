"""The instant phrases of every language mean one command and nothing risky."""

from __future__ import annotations

import pytest

from freefall import instant
from freefall.audio.utterance import is_stop
from freefall.decide.local import risky
from freefall.phrases import COMMANDS, LANGUAGES, PHRASES, canonical, fold

# The most spoken languages, and the ones the app is translated to.
EXPECTED = set("en es fr de pt ru it tr id vi pl nl ar hi bn ur fa zh ja ko".split())

ROWS = [
    (lang, command, variant)
    for lang, rows in PHRASES.items()
    for command, variants in zip(COMMANDS, rows, strict=True)
    for variant in variants.split("|")
]


def test_the_languages():
    assert set(LANGUAGES) >= EXPECTED
    assert all(len(rows) == len(COMMANDS) for rows in PHRASES.values())


@pytest.mark.parametrize("lang", sorted(PHRASES))
def test_every_phrase_is_its_command(lang):
    for _, command, variant in (r for r in ROWS if r[0] == lang):
        assert canonical(variant) == command, variant
        assert canonical(variant.upper() + " !") in (command, None), variant
        assert not risky(variant), variant
        assert not is_stop(variant), variant


def test_no_phrase_means_two_commands():
    meaning: dict[str, set[str]] = {}
    for _, command, variant in ROWS:
        meaning.setdefault(fold(variant), set()).add(command)
    assert {v: c for v, c in meaning.items() if len(c) > 1} == {}


def test_a_phrase_runs_what_the_english_one_runs():
    for said, english in (("desplázate hacia abajo", "scroll down"), ("नया टैब", "new tab"), ("後退", "go back")):
        if canonical(said):
            args = {"last_scroll": None, "now": 0.0, "platform": "windows", "app": "Google Chrome"}
            assert instant.match(said, **args) == instant.match(english, **args)


def test_longer_requests_go_to_the_model():
    for said in ("abre el correo y escribe a Ana", "haz clic en Enviar", "下にスクロールして送信"):
        assert canonical(said) is None
