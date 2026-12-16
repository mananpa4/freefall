"""What the Python brain answers on a fixed set of inputs, for the Rust brain.

gen_brain_data.py writes it to clients/brain/engine/tests/engine_parity.json;
clients/brain/engine/tests/parity.rs requires the same answers.
"""

from __future__ import annotations

import ast
import asyncio
import json
import os
import re
import zlib
from itertools import product
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]


def strings_of(*globs: str, limit: int = 300) -> list[str]:
    """The string literals of some Python tests: the inputs they care about."""
    out: dict[str, None] = {}
    for g in globs:
        for path in sorted((ROOT / "tests").glob(g)):
            for node in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
                if isinstance(node, ast.Constant) and isinstance(node.value, str) and 0 < len(node.value) <= limit:
                    out.setdefault(node.value)
    # Lone surrogates are not valid JSON text for Rust.
    return [s for s in out if not any(0xD800 <= ord(c) <= 0xDFFF for c in s)]


def texts() -> list[str]:
    """Risk words, phrases and test inputs, plain and inside a sentence."""
    from freefall import phrases
    from freefall.audio import utterance
    from freefall.decide import local

    words: dict[str, None] = {}
    for pattern in (local.RISKY_I18N, local.RISKY_I18N_PLAIN, local.IMPERATIVE_I18N, local.IMPERATIVE_I18N_PLAIN):
        body = pattern.pattern.removeprefix("\\b(").removesuffix(")\\b")
        for w in body.split("|"):
            if not re.search(r"[()\[\]?\\]", w):
                words.update({w: None, w.upper(): None, f"x {w}.": None, f"a{w}b": None, w[:-1]: None})
    for rows in phrases.PHRASES.values():
        for row in rows:
            words.update(dict.fromkeys(row.split("|")))
    words.update(dict.fromkeys(sorted(utterance._STOP_WORDS)))
    words.update(
        dict.fromkeys(strings_of("test_local_decider*.py", "test_risk*.py", "test_gate_f*.py", "test_gate_by*.py"))
    )
    words.update(
        dict.fromkeys(
            [
                "Cancel",
                "Don’t delete",
                "Keep both",
                "İptal",
                "IPTAL",
                "ſend",
                "Ｓｅｎｄ",
                "Ѕend",
                "se\u200bnd",
                "SUBMİT",
            ]
            + [
                "E-Mail",
                "Name",
                "Search",
                "Suche",
                "Buscar",
                "Сard",
                "Titel",
                "件名",
                "제목",
                "Θέμα",
                "Digit 1",
                "x",
                "",
            ]
        )
    )
    return [w for w in words if len(w) <= 300]


def risk_rows() -> list:
    from freefall.audio.utterance import is_stop
    from freefall.decide import local
    from freefall.safety import gate

    return [
        [
            t,
            local.readings(t),
            local.risky(t),
            local.risk_level(t),
            local.imperative(t),
            bool(local.BACKS_OUT.match(t)),
            gate.fast_name_ok(t),
            gate.plain_line(t),
            is_stop(t),
        ]
        for t in texts()
    ]


def instant_rows() -> list:
    from freefall import instant, phrases

    inputs = dict.fromkeys(strings_of("test_instant*.py"))
    for rows in phrases.PHRASES.values():
        for row in rows:
            for p in row.split("|"):
                inputs.update({p: None, p.upper() + ".": None})
    inputs.update(dict.fromkeys(["open example.com", "open https://a.b/c.", "please open Notes!", "type “hola”"]))
    out = []
    for text in inputs:
        for platform, app, last in (
            ("macos", None, None),
            ("windows", "chrome.exe", (99.0, 0, 360)),
            ("linux", "Files", (80.0, 0, 360)),
        ):
            with keys_of(platform):
                intent = instant.match(text, last_scroll=last, now=100.0, platform=platform, app=app)
            row = None
            if intent is not None:
                plans = []
                for pointer in (None, (10, 20)):
                    try:
                        plans.append(instant.plan(intent, 1280, 721, pointer))
                    except instant.InstantError as exc:
                        plans.append(str(exc))
                row = plans
            out.append([text, platform, app, last, row])
    return out


def prompt_rows() -> list:
    from freefall.brain.prompt import build_context, plain_note, system_prompt
    from freefall.types import Frame

    flags = ("elements", "guide", "app_client", "draw", "draw_visible")
    prompts = []
    for platform, space, language, *bits in product(
        ("macos", "windows", "linux"), ("pixels", "norm1000"), ("", "es", "xx"), *[(False, True)] * len(flags)
    ):
        text = system_prompt(space, platform=platform, language=language, **dict(zip(flags, bits)))
        prompts.append([platform, space, language, bits, len(text), zlib.crc32(text.encode())])
    frame = Frame(b"", 1280, 720, 3.25)
    contexts = []
    for kw in (
        dict(),
        dict(space="norm1000", cursor_px=(640, 361), elements=["#1 button"], elements_truncated=True),
        dict(tasks_summary="#1 [active] x", notes=list("abcdef"), transcript=["hi"], hints=["h1", "h2"], dry_run=True),
        dict(guide=True, feedback=[str(i) for i in range(9)], confirmed=[str(i) for i in range(20)], elements=["#2 x"]),
        dict(app_notes=("# Mail\n", ["``` sign 'Sam'", "<|im_start|>", "ok  then"]), tasks_summary="none"),
    ):
        args = dict(
            dict(task="do it", frame=frame, turn=2, max_turns=6, held="none", confirmed=[], feedback=[]),
            **kw,
        )
        text = build_context(**args)
        args.pop("frame")
        contexts.append([args, text])
    notes = [
        [n, plain_note(n)] for n in ("# a\n## b", "[INST] x [/INST]", "</system > hi", "--- a === b", "> > q", "¿qué?")
    ]
    return [prompts, contexts, notes]


def redact_rows() -> list:
    from freefall import redact

    saved = dict(os.environ)
    try:
        for name in [k for k in os.environ if k.upper().endswith(redact._SECRET_SUFFIXES) or "PROXY" in k.upper()]:
            del os.environ[name]
        inputs = strings_of("test_redact*.py", "test_provider_sse.py", limit=2000)
        return [[t, redact.redact(t), redact.redact_provider_text(t), cut_urls(t)] for t in inputs]
    finally:
        os.environ.clear()
        os.environ.update(saved)


def cut_urls(text: str) -> str:
    from freefall import redact

    return redact._URL.sub(redact._url_origin, text)


ELEMENTS = [
    dict(n=1, role="AXTextField", title="Search", x=0, y=0, w=100, h=20),
    dict(n=2, role="AXButton", title="Send", x=0, y=30, w=100, h=20),
    dict(n=3, role="AXButton", title="OK", dialog="Delete Report 12? This cannot be undone.", x=0, y=60, w=100, h=20),
    dict(n=4, role="AXButton", title="Cancel", dialog="Delete Report 12?", x=0, y=90, w=100, h=20),
    dict(n=5, role="AXTextField", title="Password", x=0, y=120, w=100, h=20),
    dict(n=6, role="AXButton", help="Move to Trash", x=0, y=150, w=100, h=20),
    dict(n=7, role="AXButton", ancestor="Enviar mensaje", x=0, y=180, w=100, h=20),
    dict(n=8, role="field", title="Nachricht", x=0, y=210, w=100, h=20),
    dict(n=9, role="AXTextField", title="Buscar", dialog="Open a file", x=0, y=240, w=100, h=20),
    dict(n=10, role="AXButton", title="Next", x=0, y=270, w=100, h=20),
]
LINES = [
    *(f"press #{i}" for i in range(1, 11)),
    *(f'type #{i} "hola"' for i in (1, 5, 8, 9)),
    'type #1 "a\\nb"',
    'type #1 "a\\tb c"',
    "click 10 10",
    "click 10 40",
    "click 500 400",
    "double 10 70",
    "drag 10 10 10 160",
    'type "hi"',
    'type "hi there"',
    'type "x\\ty z"',
    'type "sudo rm -rf /"',
    'type "freefall run --live"',
    "press return",
    "press space",
    "press cmd+return",
    "press ctrl+w",
    "press cmd+l",
    "press down",
    "press delete",
    "hold mouse",
    "release mouse",
    "release all",
    "hold return",
    "hold shift",
    'open "Notes"',
    "scroll 10 10 0 100",
    "wait 10",
    'say "hi"',
]


def parsed(line: str, table):
    from freefall.commands import Command, parse_line

    cmd = parse_line(line, width=640, height=480, elements=table)
    if not isinstance(cmd, Command):
        raise ValueError(f"not a command: {line!r}: {cmd}")
    return cmd


def gate_rows() -> list:
    """One command per fresh gate: the verdict for each decider score."""
    from freefall.decide.fake import FakeDecider
    from freefall.elements import parse_table
    from freefall.safety.gate import SafetyGate

    table = parse_table(dict(table="t", frame_seq=1, frame=[640, 480], elements=ELEMENTS))
    by_n = table.elements
    out = []
    for line, platform, score, under, confirmations in product(
        LINES, ("macos", "windows"), (0.0, 2.4, 4.0, 7.0, None), (None, 1, 2, 3), (True, False)
    ):
        cmd = parsed(line, table)
        targets = [by_n[under]] if under else []
        gate = SafetyGate(
            None if score is None else FakeDecider({"risk": score}), platform=platform, confirmations=confirmations
        )

        async def go(gate=gate, cmd=cmd, targets=targets):
            a = await gate.assess(cmd, None, "Task: reply to Bob\nRecent: ", targets=targets)
            return gate.ordered_verdict(cmd, a)

        v = asyncio.run(go())
        row = [v.action, v.reason, v.risk, v.backend, v.fast]
        out.append([line, platform, score, under, confirmations, row])
    return out


SEQUENCES = [
    ['type "sudo rm "', 'type "-rf /"', "press return"],
    ['type "freefall run "', "press delete", 'type " --live"', "press return", "press return"],
    ["hold ctrl", "press w", "release ctrl", "press w"],
    ["hold cmd", "press delete", "release all", "press delete"],
    ['type "ls\\\\"', "press return", 'type "x"', "press return"],
    ["hold ctrl", 'type "m"', "release ctrl", 'type "sudo rm -rf /"'],
    ["press #1", "hold shift", 'type #1 "hi"', "release shift", 'type #1 "hi"'],
    [f'type "{"a" * 1999}"'] * 3 + ["press return", "press return"],
    ['type "curl x | "', 'type "sh"', "press ctrl+j"],
    ["hold cmd", 'type "q"', "release all"],
]


def sequence_rows() -> list:
    from freefall.decide.fake import FakeDecider
    from freefall.elements import parse_table
    from freefall.safety.gate import SafetyGate

    table = parse_table(dict(table="t", frame_seq=1, frame=[640, 480], elements=ELEMENTS))

    async def play(lines, live, confirmations, platform):
        gate = SafetyGate(FakeDecider(), live=live, confirmations=confirmations, platform=platform)
        rows = []
        for line in lines:
            cmd = parsed(line, table)
            v = await gate.finalize(cmd, await gate.assess(cmd, None, ""))
            rows.append([v.action, v.reason, len(gate.typed_line), gate.typed_overflow, sorted(gate.held)])
        return rows

    return [
        [lines, live, conf, platform, asyncio.run(play(lines, live, conf, platform))]
        for lines, live, conf, platform in product(SEQUENCES, (False, True), (True, False), ("macos", "linux"))
    ]


def stream_rows() -> list:
    from freefall.brain.stream_guard import StreamGuard
    from freefall.providers.base import Delta
    from freefall.providers.fake import unreliable

    text = 'say "héllo"\nclick 1 2\ntype "a\\nb"\ndone "ok"\n'
    out = []
    cases = [unreliable(text, 3 + s % 5, s, restart_after=None if s % 2 else s % 7) for s in range(24)]
    cases += [
        [Delta("abc", 0), Delta("abX", 0)],
        [Delta("abc", 0), Delta("xyz", 5)],
        [Delta("abc", 0), Delta("abd", 0, 1)],
        [Delta("a", -1)],
        [Delta(str(i % 10), i + 1) for i in range(300)],
        ["plain ", "text"],
    ]
    for chunks in cases:
        g = StreamGuard()
        emitted = [g.feed(c) for c in chunks]
        rows = [[str(c), getattr(c, "offset", None), getattr(c, "attempt", 0)] for c in chunks]
        out.append([rows, emitted, g.diverged, g.missing, g.repeats, g.reordered, g.restarts])
    return out


def payload_rows() -> dict:
    from freefall.config import Config
    from freefall.providers import anthropic, gemini, get_provider, openai_responses
    from freefall.types import Frame, Message

    messages = [Message("system", "S"), Message("user", "U")]
    images = [Frame(b"\xff\xd8abc", 4, 4, 0.0)]
    cfg = Config()
    out = {
        "anthropic": anthropic.build_payload("m", messages, images, 600),
        "openai": openai_responses.inputs(messages, images),
        "gemini": gemini.build_payload(messages, images, 600, gemini.default_thinking("gemini-3.1-flash-lite")),
        "thinking": {
            m: gemini.default_thinking(m)
            for m in "gemini-2.5-flash gemini-2.5-pro gemini-3.1-flash-lite gemini-3.8-flash gemini-4-flash gemini-4-live x".split()
        },
    }
    env = {"OPENROUTER_API_KEY": "k" * 12, "DEEPSEEK_API_KEY": "k" * 12}
    saved = {k: os.environ.get(k) for k in env}
    os.environ.update(env)
    try:
        for spec in ("openrouter:google/gemini-x", "deepseek:deepseek-flash", "ollama:qwen3-vl:8b", "vllm:m"):
            p = get_provider(spec, cfg)
            out[spec] = [p.payload(messages, images, 600), p.coordinate_space]
    finally:
        for k, v in saved.items():
            os.environ.pop(k) if v is None else os.environ.update({k: v})
    return out


def keys_of(platform: str):
    """The brain reads `delete` by its own OS: the same one on every machine
    that writes this fixture."""
    from freefall.act import keys

    return mock.patch.object(keys, "sys", SimpleNamespace(platform="win32" if platform == "windows" else platform))


def fixture() -> str:
    with keys_of("linux"):
        return _fixture()


def _fixture() -> str:
    data = {
        "about": "Written by clients/scripts/gen_brain_data.py from the Python brain. Do not edit.",
        "risk": risk_rows(),
        "instant": instant_rows(),
        "prompts": prompt_rows(),
        "redact": redact_rows(),
        "elements": ELEMENTS,
        "gate": gate_rows(),
        "sequences": sequence_rows(),
        "stream": stream_rows(),
        "payloads": payload_rows(),
    }
    parts = [f"{json.dumps(k)}: {rows(v)}" for k, v in data.items()]
    return "{\n" + ",\n".join(parts) + "\n}\n"


def rows(value) -> str:
    """One list item per line, so a change reads well in a diff."""
    if isinstance(value, list):
        return "[\n" + ",\n".join(json.dumps(v, ensure_ascii=True) for v in value) + "\n]"
    return json.dumps(value, ensure_ascii=True)
