# Cross-platform message dialogs

This implementation is based on OpenGMK commit
`9e4282e6d19f4dd00961811840ddc3e11da6dd5a`.

## Design

The GML entry points are shared by every platform. Platform-specific UI is
isolated in `gm8emulator/src/dialog.rs`.

- **Windows:** native Win32 `MessageBoxW` with OK and Yes/No variants.
- **Linux GUI:** GTK 3, loaded dynamically from `libgtk-3.so.0` in a short-lived
  helper process (the same `gm8emulator` executable in a private mode). GTK
  selects the available display backend (X11 or Wayland). The helper isolates
  GTK/GDK event handling from the emulator's `ramen`/GLX event handling.
- **Linux without a usable GTK display:** an interactive TTY prompt is used
  when stdin and stderr are terminals.
- **No GUI and no interactive TTY:** the GML call returns a descriptive
  `FunctionError`; it does not invent a Yes/No answer or wait on non-interactive
  input.

GTK is an optional runtime dependency, not a build-time dependency. Its symbols
are resolved with `dlopen`/`dlsym` inside the helper process. A Linux target
needs the GTK 3 runtime for graphical dialogs. Wayland support depends on the
installed GTK 3 build including its Wayland backend. The standard XDG Desktop
Portal API is not used as a general-purpose message/confirmation dialog backend.

The existing `ramen` window dependency and renderer are unchanged. The helper
is not currently attached as a transient child of the game window; parent-window
ownership would require a separate platform-handle handoff.

## GML behavior

- `show_message(text)` displays an OK dialog and returns the default GML value.
- `show_question(text)` displays Yes/No and returns a GML boolean.
- After a modal dialog, keyboard and mouse held-state is cleared so keys
  released while the dialog had focus do not remain stuck in the game.

The existing TAS event variants are used by the implementation, but Record and
Replay behavior has not been separately regression-tested for this change.

## Validation performed

The contributor reports the following checks on Ubuntu 24.04 under WSL:

- `cargo check -p gm8emulator` and release build completed.
- The GTK dialog opened and accepted input when called from SonicEXE.
- Closing the dialog no longer left held keyboard input stuck in the game.
- The GTK helper opened through Wayland with `DISPLAY` and
  `DBUS_SESSION_BUS_ADDRESS` unset.
- The TTY fallback displayed a prompt and returned successfully with graphical
  environment variables unset and external dialog utilities unavailable.

Windows compilation/runtime and TAS Record/Replay regression tests have not
been verified yet.
