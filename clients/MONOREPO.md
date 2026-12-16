# Freefall repository layout and the Rust parts

Freefall has one client per OS and a brain, which plans. The brain exists
twice: in Python (the reference, with voice, routines and MCP; every installer
ships it) and in Rust (`brain/engine`: no Python needed, and the only one that
fits inside a phone app). Each
client captures the screen, reads accessibility, and acts. They speak one
protocol, written down in `protocol/` and checked against every
implementation by tests.

## Layout

```
src/freefall/          Python brain
tests/                     brain tests
app/                       macOS client (Swift app, headless client, FixtureApp)
clients/
  protocol/                Rust: the wire contract (events, envelope, payloads) for clients and the Rust brain
  core/                    Rust: session, safety, privacy, fakes (Windows and Linux); re-exports protocol
  brain/pycompat/          Rust brain: how Python's str and re read text (generated tables, pattern translator)
  brain/gate/              Rust brain, phase 1: the safety gate's deny and key-combination rules
  brain/lines/             Rust brain, phase 2a: the command line grammar, key names and draw lines
  brain/engine/            Rust brain: planner, models, sessions, the freefall-brain binary
  mobile/                  Rust: the brain inside a phone app (JSON over JNI and C)
  android/                 Android app (Java, AccessibilityService) around mobile/
  ios/                     iOS app (SwiftUI, Guide on a screenshot) around mobile/
  windows/                 Rust: Windows backends and the freefall-windows binary
  linux/                   Rust: Linux backends and the freefall-linux binary
  scripts/fake_brain.py    the real brain with the scripted fake model, for client tests
  scripts/gen_brain_data.py      writes the Rust brain's words and prompts from the Python ones
  scripts/engine_fixture.py      writes the Rust brain's parity fixture from the Python brain
  scripts/gen_mobile_strings.py  the phone apps' texts in ten languages
  Cargo.toml, Cargo.lock   Rust workspace, every dependency pinned
protocol/
  freefall-protocol.v1.json   the protocol as JSON Schema (2020-12)
  README.md
pyproject.toml             builds the brain
Makefile                   one target per part
```

The brain and the macOS client will later move to `brain/` and
`clients/macos/`.

## Build and test

| Part | Build | Test |
|---|---|---|
| Brain | `make venv` | `make test-brain` |
| macOS client | `make app` | `make test-macos` |
| Windows client | `make build-clients` | `make test-windows`; `make check-windows` type-checks the real backends from any OS |
| Linux client | `make build-clients`, `make appimage-linux` (Linux) | `make test-linux`, `make check-linux` (type-check for Linux from any OS), `make e2e-linux` (Linux: Xvfb, at-spi2-core, GTK) |
| Rust brain | `make brain-rust` (runs it) | `make test-engine` |
| Android app | `make android` (Android SDK and NDK, Gradle) | `make test-mobile` |
| iOS app | `make ios` (macOS, Xcode 16 or newer) | `make test-mobile` |
| All Rust clients | | `make test-clients` (adds end-to-end runs against the real brain with the fake model) |
| Protocol | | `make test-protocol` (the spec against the brain, the Swift client and the Rust clients) |
| Everything | | `make test-all` |

Every client test runs on any OS. The OS seams (capture, accessibility,
input, process identity) have fakes that never
capture the real screen or touch the real pointer or keyboard. The Linux
backends themselves are described in `clients/README.md`.

Try a client against a local brain with the fakes:

```
make brain        # terminal 1: ws://127.0.0.1:8765/v1/session
cargo run --manifest-path clients/Cargo.toml -p freefall-windows -- --fake --text "show me a dry run"
```

## Why Rust for Windows and Linux

- It is strong on both OSes for capture (Windows.Graphics.Capture for a
  monitor or one window; X11 Composite or the ScreenCast portal on Linux),
  for reading the target app's accessibility tree only (UI Automation,
  AT-SPI), and for acting without taking the user's pointer.
- Every dependency stays pinned exactly: `=x.y.z` in Cargo.toml, checksums in
  Cargo.lock, `--locked` everywhere.
- All client logic is tested with fakes on any OS. Each OS ships one binary.
- A client that posts input benefits from memory safety.

## The Rust brain

`freefall-brain serve` speaks the same protocol on the same port, so every
client works with it. Safety and parsing are checked against Python with
fixtures (`test-gate-parity`, `test-lines-parity`, `brain/engine/tests/parity.rs`),
and the same end-to-end client tests run against both brains.

Only in Python: voice (speech to text, Live), routines, the MCP server, the
parallel pointer lane, and the ChatGPT sign-in. The Rust brain answers
those requests with an error, never with silence.

Only in Rust: pressing a uniquely named control without a model
("click Save"), a new request replaces the running one, `freefall-brain
doctor`, a confirmation before typing a payment card number, and the phone
prompt.

Change a prompt, word list or gate rule in Python first, then run
`clients/scripts/gen_brain_data.py` and `clients/scripts/engine_fixture.py`.

## Phones

The app shows things and does what an `act` says; `mobile/` decides. The
messages are listed at the top of `mobile/src/lib.rs`.

- Android: an AccessibilityService takes screenshots (Android 11 or newer),
  lists controls and acts, only while a task runs. Volume down twice stops.
  It never reads password fields, and never acts on Freefall's own screens.
- iOS: no app may see or control another one. The app takes a screenshot the
  user picks, answers and draws on it (Guide mode).

## Rules every client keeps

- Dry-run is the default mode: plan every event, post nothing. Guide mode
  explains, points and draws; the client refuses every acting command itself.
- Full-screen capture is the default. Private mode binds the session to one
  app instance (pid plus process start time) and fails closed: no window
  means no frame, and a frame from anything else, or after the process exits
  or its pid is reused, stops capture for good.
- Accessibility reads only the bound target. Secure text fields and
  everything under them are never read or listed. Another app's name never
  goes to the brain.
- Esc twice stops everything. A client without UI denies every confirmation.
- Guide mode never acts: the client refuses every input-posting line itself.
- `session.create` names the client's `platform` (macos, windows, linux), so
  the brain plans ctrl shortcuts on Windows and Linux.
- The brain listens on loopback only.

## Help wanted: first tasks

Windows: all six steps below are built (`clients/windows/README.md`). The
Windows API code type-checks from any OS and runs for the first time on the
`windows-latest` CI runner; reports from real Windows machines are welcome.

Windows, in order:

1. Process identity (OpenProcess plus GetProcessTimes) and the top-level
   window list (visible, not cloaked).
2. Capture with Windows.Graphics.Capture: a monitor for full screen, one item
   per target window for Private mode, D3D11 readback, JPEG.
3. Accessibility with UI Automation on the target's windows, one cache
   request, then `uia::to_ax`.
4. Act without the pointer: InvokePattern, ValuePattern, SetFocus.
5. Drive mode only: `keys::records` to SendInput, refused while the user holds
   a modifier; low-level hooks for Esc twice and user takeover.
6. A Win32 fixture app with an end-to-end test, then an MSI with the brain.

Linux, in order (all six are built; the end-to-end job is their first run on
real Linux, see `clients/README.md`):

1. X11: the window list (`_NET_WM_PID` plus the /proc start time), full-screen
   capture from the root window, Private mode from the target's windows only.
2. Accessibility over AT-SPI, only the application whose pid is the target,
   then `atspi::to_ax`.
3. Act without the pointer: Action, EditableText, Component.GrabFocus.
4. Wayland: the ScreenCast portal (monitor or window source) with PipeWire,
   and the RemoteDesktop portal for drive mode.
5. Esc twice: XInput2 on X11, the GlobalShortcuts portal on Wayland.
6. An end-to-end test with Xvfb, at-spi2-core and a GTK fixture app, then an
   AppImage with the brain.

## Credit

The Windows key and pointer mapping (`clients/windows/src/keys.rs`) is ported
from the Windows port in the aievolutionpl/Voice-control-agent fork
(`src/freefall/act/windows.py`, MIT,
https://github.com/aievolutionpl/Voice-control-agent/blob/main/LICENSE).
