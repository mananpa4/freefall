# CLAUDE_CONTEXT.md

Memoria viva del proyecto. Lo permanente está en [CLAUDE.md](CLAUDE.md) y las recetas en
[SKILLS.md](SKILLS.md). **Actualiza este archivo** al cerrar una tarea importante o tomar una
decisión: cambia el estado, mueve lo hecho y borra lo que ya no sea cierto.

Última actualización: 2026-12-16 · Versión 0.2.0 · Base: `3072660` (fork al día con `upstream`)

## Estado actual

Todo lo de esta sección está en la rama `feat/rust-brain-and-phone-apps`, pull request mananpa4/freefall#1.

| Plataforma | Código | Compilado aquí | Probado aquí |
|---|---|---|---|
| Cerebro Python | completo | — | sí |
| Cerebro Rust | completo salvo lo de "Pendiente" | sí (release) | sí, contra el cliente real |
| Windows (Rust) | completo | sí (release) | sí, con fakes; no el e2e de escritorio |
| Linux (Rust) | completo | solo comprobación de tipos | sí, con fakes |
| Android | app nueva | biblioteca: tipos y clippy; Java: solo sintaxis | núcleo con teléfono simulado; la app, nunca |
| iOS | app nueva | biblioteca estática (debug) | núcleo; Swift, nunca compilado |
| macOS (Swift) | sin cambios | no (requiere Mac) | no |

Resultados del 2026-12-16 en Windows 11: Rust: clippy sin avisos y 254 pruebas superadas; los 6 e2e del cliente pasan contra ambos cerebros. Python: ruff limpio; toda la suite pasa salvo el fallo previo de "Problemas conocidos".

## Funcionalidades implementadas

- Cerebro en Rust (`clients/brain/engine`): planner con streaming, proveedores (OpenAI, Anthropic, Gemini,
  OpenRouter, DeepSeek, Vercel y compatibles con OpenAI locales), decisores, gate, comandos instantáneos, tareas,
  notas por app, tiempos, servidor y `doctor --json`.
- Gate portado completo: `pending_rust.json` está vacío.
- 20 idiomas sin modelo: en es fr de pt ru it tr id vi pl nl ar hi bn ur fa zh ja ko. El ucraniano solo llega al
  modelo y a la voz. Apps móviles en 10: en es zh hi ar fr pt ru ja de.
- Mejoras sacadas de los repos de `REPOS/`: pulsar un control por su nombre sin modelo, una petición nueva
  sustituye a la que corre, `doctor`, y preguntar antes de escribir un número de tarjeta.
- Móvil: cerebro embebido (`clients/mobile`), app Android (servicio de accesibilidad) e iOS (guía sobre una captura).

## En curso

Pull request mananpa4/freefall#1: revisar lo que saquen los jobs `android` e `ios` en su primera compilación.

## Pendiente

1. Primera compilación de Android (SDK y NDK, o el job `android` de CI) e iOS (Mac o el job `ios`); después, dispositivo real.
2. Cerebro Rust: voz a texto y Live, rutinas, servidor MCP, carril de puntero, plan de ChatGPT.
3. Decidir cuándo los instaladores pasan al cerebro Rust (necesita el punto 2).
4. Ideas de `REPOS/similares` sin hacer:

| Idea | Vista en |
|---|---|
| Números sobre los controles ("muestra números", "clic 2") | opensky-main_other |
| Flujos guardados con parámetros | opensky-main_other |
| Tolerancia de puntero en Windows y Linux (mando, puntero de cabeza) | opensky-main_other |
| Varios asistentes en paralelo | airglide-main |
| Repetición visual de una sesión | icode-dive-master |
| Portales de GNOME Wayland con permiso recordado | opendive-main |
| Publicación firmada con SBOM | opendive-main |
| README traducido | OpenSkydive-main |

5. Android: `scrcpy` sugiere un modo por ADB para controlar el teléfono desde el PC; `mobile-use` y `Sico`, pruebas en emulador.

## Decisiones técnicas

| Decisión | Motivo |
|---|---|
| Python sigue siendo la referencia; Rust se genera y compara con fixtures | Upstream desarrolla en Python; evita que los dos se separen |
| Los instaladores siguen con el cerebro Python | Al de Rust le faltan voz, rutinas y MCP |
| En el móvil el cerebro va dentro de la app, sin servidor | Nada más que instalar y ningún puerto abierto |
| La app móvil hace el HTTPS | Usa los certificados del sistema y evita compilar C para cada plataforma |
| Android con accesibilidad, no root ni ADB | Es la vía pública para ver y actuar; el usuario la activa |
| iOS solo guía sobre una captura | iOS no deja que una app controle otra |
| El teléfono se anuncia como `platform: linux` | El protocolo v1 solo conoce macos, windows y linux |
| `freefall-brain` fuera de las comprobaciones cruzadas a Windows | `aws-lc-sys` tiene C y exige compilador del destino |
| Mejoras solo en Rust documentadas en `clients/MONOREPO.md` | No romper la paridad en silencio |

## Problemas conocidos

- `tests/test_acting_lock.py::test_another_process_holds_it_until_it_dies` falla en este Windows desde antes de estos cambios.
- Puerto 8765 ocupado: el cerebro Rust lo dice claro; no hay puerto alternativo automático (upstream #1048, #1055).
- Android 11 limita a una captura por segundo; las pantallas protegidas no se ven.
- En Windows el enlazador avisa "Creando biblioteca…" en `freefall-brain`: inofensivo.
- Con CRLF en la copia de trabajo, `ruff format --check .` marca casi todo en Windows. Comprueba solo tus archivos.

## Próximos pasos recomendados

1. Revisar la CI del pull request: compila Android e iOS por primera vez.
2. Arreglar lo que saquen esos dos jobs y probar en un teléfono.
3. Voz a texto en el cerebro Rust: lo que más lo separa del de Python.
4. "Muestra números / clic 2": ya hay tabla de controles y la necesitan todas las plataformas.

## Historial

- **2026-12-16**: cerebro Rust terminado; biblioteca móvil y apps Android e iOS; idiomas ampliados; CI, Makefile y
  documentación; revisión de los repos de `REPOS/` y de upstream.
