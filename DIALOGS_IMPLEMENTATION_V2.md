# Message dialogs (version 2)

This implementation is based on OpenGMK commit
`9e4282e6d19f4dd00961811840ddc3e11da6dd5a`.

## Design

The GML entry points are shared by every platform. Platform-specific UI is
isolated in `gm8emulator/src/dialog.rs`:

- **Windows:** Win32 `MessageBoxW` for `show_message()` / `show_question()`;
  `show_message_ext()` uses a standard USER32 dialog template with custom
  button captions, so it does not depend on the Common Controls v6
  `TaskDialogIndirect` activation manifest.
- **Linux GUI:** GTK 3, loaded dynamically from `libgtk-3.so.0` in a short-lived
  helper process (the same `gm8emulator` executable in a private mode). GTK
  chooses the display backend available in that process (X11 or Wayland). The
  helper isolates GTK/GDK's event loop and Xlib state from the emulator's
  `ramen`/GLX event handling. This path does not require XDG Desktop Portal and
  does not call X11 APIs directly from the emulator process.
- **Linux without a usable GTK display:** an interactive TTY prompt is used
  when both stdin and stderr are terminals.
- **No GUI and no interactive TTY:** the GML call returns a descriptive
  `FunctionError`. It never invents an answer to `show_question()` and never
  panics just because a display server is unavailable.

GTK is an optional runtime dependency, not a build-time dependency. The GTK
symbols are resolved with `dlopen`/`dlsym` inside the helper process, so the
emulator can still be built on a Linux build host without GTK development
headers. A target system needs
the GTK 3 runtime for graphical dialogs. Wayland support depends on the GTK 3
package being built with its Wayland backend enabled; otherwise GTK can use
X11/XWayland when available, or the TTY fallback is used.

The XDG Desktop Portal is intentionally not treated as the message-dialog
backend: the standard portal API does not define a general synchronous
message/confirmation dialog with Yes/No buttons.

## GML and Replay behavior

- `show_message(text)` displays an OK dialog and returns the default GML value.
- `show_question(text)` displays Yes/No and returns a GML boolean.
- `show_message_ext(text, button1, button2, button3)` displays up to three
  custom buttons. Empty captions hide their corresponding button without
  renumbering the remaining choices. `&` marks a keyboard mnemonic. Selecting
  button 1, 2, or 3 returns that original slot number; Escape or closing the
  window returns 0. The TTY fallback accepts the same slot numbers and uses
  Enter to select the first visible button.
- `show_message_ext()` is currently unavailable in TAS Record/Replay mode and
  returns a descriptive GML function error there; no Replay event has been
  added for this function yet.
- In Record mode, `ShowMessage` and `ShowQuestion(Value)` events are stored in
  the existing Replay event stream.
- In Replay mode, those events are consumed and no OS dialog is shown.
- Existing Replay event variants and serialization format are unchanged.

## Runtime notes

On Debian/Ubuntu, GTK 3 runtime is normally provided by `libgtk-3-0`. Installing
`libgtk-3-dev` is not required to build this implementation. If GTK is missing
or cannot connect to a display, a real interactive terminal is required for
the fallback.

The current `ramen` dependency remains unchanged. Its Linux window backend is
X11-based in this source revision. GTK is intentionally run in a helper process
rather than initialized in the emulator process: this avoids sharing GDK's
main loop and Xlib state with `ramen`/GLX. The helper is not currently attached
as a transient child of the game's window; adding parent-window ownership
requires a separate API change in `ramen` and a platform-specific parent-handle
handoff.

## Validation status

This patch was prepared against the exact source commit above. The editing
environment does not contain Rust/Cargo or GTK development/runtime packages,
so compilation and interactive GUI tests have not been run here. It must be
validated with `cargo check -p gm8emulator` and `cargo build -p gm8emulator
--release` on the target systems.
