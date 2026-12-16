# SKILLS.md

Recetas para tareas que se repiten. `PY` es el Python del entorno (`.venv/bin/python` o
`.venv\Scripts\python.exe`), siempre con `-X utf8`.

## Cambiar un prompt, una lista de palabras o un comando instantáneo

1. Cámbialo en Python (`brain/prompt.py`, `phrases.py`, `instant.py`, `decide/local.py`...).
2. `PY -X utf8 clients/scripts/gen_brain_data.py`
3. `PY -X utf8 clients/scripts/engine_fixture.py`
4. `make test-engine` y `make test-brain`.

El prompt de los móviles es la excepción: solo existe en Rust (`PROMPT_PHONE`, `engine/src/prompt.rs`).

## Cambiar una regla del gate

Primero Python (`safety/gate.py`), luego Rust (`clients/brain/gate/src/`), y `make test-gate-parity`.
Si Rust va por detrás, anota el caso en `clients/brain/gate/tests/pending_rust.json`.

## Añadir un idioma

1. Frases de parada, seguir y sí/no: `src/freefall/phrases.py`, `audio/utterance.py`, `decide/local.py`.
2. Verbos de los comandos instantáneos: `instant.py`; palabras de riesgo: `safety/gate.py`; nombre: `audio/stt.py`.
3. Verbos de "pulsa Guardar" en `clients/brain/engine/src/named.rs`.
4. Casos en `tests/test_languages.py`, y regenera como arriba.
5. Textos de las apps móviles: `clients/scripts/gen_mobile_strings.py` (añade la columna y ejecútalo).

## Añadir un proveedor

Python: los cuatro pasos de `CONTRIBUTING.md`. Rust: `engine/src/providers.rs`, con su URL y su
variable de clave en `engine/src/config.rs`. Compatible con OpenAI: basta la URL.

## Añadir un mensaje del protocolo

`protocol/freefall-protocol.v1.json` → `clients/protocol/src/` → cerebros → clientes → `make test-protocol`.

## Añadir un mensaje móvil

`clients/mobile/src/lib.rs` (la lista) → `phone.rs` → `FreefallService.java` y `Guide.swift` →
un caso en `clients/mobile/tests/phone.rs`.

## Traer novedades de upstream

`git fetch upstream`, revisa `git log main..upstream/main`, fusiona en una rama y regenera los datos
de Rust: los prompts de Python pueden haber cambiado.
