//! Native message dialogs used by GameMaker's \`show_message()\` and
//! \`show_question()\` functions.
//!
//! Linux deliberately does not use X11 or the XDG Desktop Portal directly.
//! GTK 3 chooses an available display backend (normally X11 or Wayland).  The
//! GTK library is loaded at runtime so it is optional at build time.  If GTK
//! cannot be loaded or initialized, an interactive terminal is used instead.

#[cfg(target_os = "windows")]
mod platform {
    use std::{
        ffi::OsStr,
        os::windows::ffi::OsStrExt,
        os::raw::c_void,
        iter,
        ptr,
    };

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }

    fn wide(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(iter::once(0)).collect()
    }

    pub fn show_message(title: &str, message: &str) -> Result<(), String> {
        const MB_OK: u32 = 0x0000_0000;
        const MB_ICONINFORMATION: u32 = 0x0000_0040;

        let title = wide(title);
        let message = wide(message);
        let result = unsafe {
            MessageBoxW(ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION)
        };

        if result == 0 { Err("MessageBoxW failed".into()) } else { Ok(()) }
    }

    pub fn show_question(title: &str, message: &str) -> Result<bool, String> {
        const MB_YESNO: u32 = 0x0000_0004;
        const MB_ICONQUESTION: u32 = 0x0000_0020;
        const MB_DEFBUTTON2: u32 = 0x0000_0100;
        const IDYES: i32 = 6;
        const IDNO: i32 = 7;

        let title = wide(title);
        let message = wide(message);
        let result = unsafe {
            MessageBoxW(
                ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        };

        match result {
            IDYES => Ok(true),
            IDNO => Ok(false),
            0 => Err("MessageBoxW failed".into()),
            _ => Ok(false),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use libc::{c_char, c_int, c_uint, c_void};
    use std::{
        ffi::CString,
        io::{self, BufRead, IsTerminal, Read, Write},
        process::{Command, Stdio},
        ptr,
        sync::OnceLock,
    };

    type GtkInitCheck = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int;
    type GtkDialogNew = unsafe extern "C" fn() -> *mut c_void;
    type GtkWindowSetTitle = unsafe extern "C" fn(*mut c_void, *const c_char);
    type GtkWindowSetModal = unsafe extern "C" fn(*mut c_void, c_int);
    type GtkWindowSetPosition = unsafe extern "C" fn(*mut c_void, c_int);
    type GtkDialogAddButton = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> *mut c_void;
    type GtkDialogSetDefaultResponse = unsafe extern "C" fn(*mut c_void, c_int);
    type GtkDialogGetContentArea = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type GtkContainerSetBorderWidth = unsafe extern "C" fn(*mut c_void, c_uint);
    type GtkLabelNew = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type GtkLabelSetLineWrap = unsafe extern "C" fn(*mut c_void, c_int);
    type GtkLabelSetSelectable = unsafe extern "C" fn(*mut c_void, c_int);
    type GtkContainerAdd = unsafe extern "C" fn(*mut c_void, *mut c_void);
    type GtkWidgetShowAll = unsafe extern "C" fn(*mut c_void);
    type GtkDialogRun = unsafe extern "C" fn(*mut c_void) -> c_int;
    type GtkWidgetDestroy = unsafe extern "C" fn(*mut c_void);

    struct GtkApi {
        // Keep the dlopen reference alive for as long as any function pointer is used.
        _library: usize,
        init_check: GtkInitCheck,
        dialog_new: GtkDialogNew,
        window_set_title: GtkWindowSetTitle,
        window_set_modal: GtkWindowSetModal,
        window_set_position: GtkWindowSetPosition,
        dialog_add_button: GtkDialogAddButton,
        dialog_set_default_response: GtkDialogSetDefaultResponse,
        dialog_get_content_area: GtkDialogGetContentArea,
        container_set_border_width: GtkContainerSetBorderWidth,
        label_new: GtkLabelNew,
        label_set_line_wrap: GtkLabelSetLineWrap,
        label_set_selectable: GtkLabelSetSelectable,
        container_add: GtkContainerAdd,
        widget_show_all: GtkWidgetShowAll,
        dialog_run: GtkDialogRun,
        widget_destroy: GtkWidgetDestroy,
    }

    static GTK: OnceLock<Result<GtkApi, String>> = OnceLock::new();
    // GTK documents that no GTK API may be called after gtk_init_check fails.
    // Cache both success and failure so a later dialog never retries GTK init.
    static GTK_INIT: OnceLock<Result<(), String>> = OnceLock::new();

    unsafe fn load_symbol<T: Copy>(library: *mut c_void, name: &'static [u8]) -> Result<T, String> {
        let symbol = libc::dlsym(library, name.as_ptr().cast());
        if symbol.is_null() {
            let name = String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]);
            return Err(format!("GTK3 is missing required symbol {name}"));
        }
        Ok(std::mem::transmute_copy(&symbol))
    }

    unsafe fn load_gtk() -> Result<GtkApi, String> {
        let library = libc::dlopen(b"libgtk-3.so.0\0".as_ptr().cast(), libc::RTLD_NOW);
        if library.is_null() {
            return Err("GTK 3 runtime library (libgtk-3.so.0) is not installed".into());
        }

        Ok(GtkApi {
            _library: library as usize,
            init_check: load_symbol(library, b"gtk_init_check\0")?,
            dialog_new: load_symbol(library, b"gtk_dialog_new\0")?,
            window_set_title: load_symbol(library, b"gtk_window_set_title\0")?,
            window_set_modal: load_symbol(library, b"gtk_window_set_modal\0")?,
            window_set_position: load_symbol(library, b"gtk_window_set_position\0")?,
            dialog_add_button: load_symbol(library, b"gtk_dialog_add_button\0")?,
            dialog_set_default_response: load_symbol(library, b"gtk_dialog_set_default_response\0")?,
            dialog_get_content_area: load_symbol(library, b"gtk_dialog_get_content_area\0")?,
            container_set_border_width: load_symbol(library, b"gtk_container_set_border_width\0")?,
            label_new: load_symbol(library, b"gtk_label_new\0")?,
            label_set_line_wrap: load_symbol(library, b"gtk_label_set_line_wrap\0")?,
            label_set_selectable: load_symbol(library, b"gtk_label_set_selectable\0")?,
            container_add: load_symbol(library, b"gtk_container_add\0")?,
            widget_show_all: load_symbol(library, b"gtk_widget_show_all\0")?,
            dialog_run: load_symbol(library, b"gtk_dialog_run\0")?,
            widget_destroy: load_symbol(library, b"gtk_widget_destroy\0")?,
        })
    }

    fn gtk() -> Result<&'static GtkApi, String> {
        GTK.get_or_init(|| unsafe { load_gtk() }).as_ref().map_err(Clone::clone)
    }

    fn ensure_gtk_initialized(gtk: &GtkApi) -> Result<(), String> {
        GTK_INIT
            .get_or_init(|| {
                if unsafe { (gtk.init_check)(ptr::null_mut(), ptr::null_mut()) } == 0 {
                    Err("GTK could not connect to a graphical display (X11/Wayland)".into())
                } else {
                    Ok(())
                }
            })
            .as_ref()
            .map(|_| ())
            .map_err(Clone::clone)
    }

    fn c_string(value: &str) -> CString {
        // GTK accepts UTF-8. Replace embedded NULs rather than truncating the
        // message or passing an invalid C string.
        CString::new(value.replace('\0', "�")).expect("NULs were replaced")
    }

    fn gtk_dialog(title: &str, message: &str, question: bool) -> Result<bool, String> {
        const GTK_WIN_POS_CENTER: c_int = 1;
        const RESPONSE_YES: c_int = 1;
        const RESPONSE_NO: c_int = 2;
        const RESPONSE_OK: c_int = 1;

        let gtk = gtk()?;
        ensure_gtk_initialized(gtk)?;

        let title = c_string(if title.is_empty() { "OpenGMK" } else { title });
        let message = c_string(message);
        let dialog = unsafe { (gtk.dialog_new)() };
        if dialog.is_null() {
            return Err("GTK failed to create a message dialog".into());
        }

        unsafe {
            (gtk.window_set_title)(dialog, title.as_ptr());
            (gtk.window_set_modal)(dialog, 1);
            (gtk.window_set_position)(dialog, GTK_WIN_POS_CENTER);

            let content = (gtk.dialog_get_content_area)(dialog);
            if content.is_null() {
                (gtk.widget_destroy)(dialog);
                return Err("GTK failed to create the dialog content area".into());
            }
            (gtk.container_set_border_width)(content, 12);

            let label = (gtk.label_new)(message.as_ptr());
            if label.is_null() {
                (gtk.widget_destroy)(dialog);
                return Err("GTK failed to create the dialog message label".into());
            }
            (gtk.label_set_line_wrap)(label, 1);
            (gtk.label_set_selectable)(label, 1);
            (gtk.container_add)(content, label);

            if question {
                (gtk.dialog_add_button)(dialog, b"Yes\0".as_ptr().cast(), RESPONSE_YES);
                (gtk.dialog_add_button)(dialog, b"No\0".as_ptr().cast(), RESPONSE_NO);
                // Default to No, including when the user presses Enter.
                (gtk.dialog_set_default_response)(dialog, RESPONSE_NO);
            } else {
                (gtk.dialog_add_button)(dialog, b"OK\0".as_ptr().cast(), RESPONSE_OK);
                (gtk.dialog_set_default_response)(dialog, RESPONSE_OK);
            }

            (gtk.widget_show_all)(dialog);
            let response = (gtk.dialog_run)(dialog);
            (gtk.widget_destroy)(dialog);

            // Closing a question dialog is treated as No, never as Yes.
            Ok(response == RESPONSE_YES)
        }
    }

    fn terminal_dialog(title: &str, message: &str, question: bool) -> Result<bool, String> {
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err("no interactive terminal is available for the text fallback".into());
        }

        let mut output = io::stderr().lock();
        let mut input = io::stdin().lock();
        writeln!(output, "\n{title}\n{message}").map_err(|e| format!("failed to write terminal dialog: {e}"))?;

        if !question {
            write!(output, "Press Enter to continue...")
                .and_then(|_| output.flush())
                .map_err(|e| format!("failed to write terminal prompt: {e}"))?;
            let mut answer = String::new();
            if input.read_line(&mut answer).map_err(|e| format!("failed to read terminal input: {e}"))? == 0 {
                return Err("terminal input was closed before the message was acknowledged".into());
            }
            return Ok(false);
        }

        loop {
            write!(output, "Continue? [y/N] ")
                .and_then(|_| output.flush())
                .map_err(|e| format!("failed to write terminal prompt: {e}"))?;
            let mut answer = String::new();
            if input.read_line(&mut answer).map_err(|e| format!("failed to read terminal input: {e}"))? == 0 {
                return Err("terminal input was closed before a question was answered".into());
            }
            match answer.trim().to_ascii_lowercase().as_str() {
                "y" | "yes" => return Ok(true),
                "" | "n" | "no" => return Ok(false),
                _ => writeln!(output, "Please answer y or n.")
                    .map_err(|e| format!("failed to write terminal prompt: {e}"))?,
            }
        }
    }

    // GTK and OpenGMK's X11/GLX window backend must not share a process-wide
    // event loop. In particular, GTK's gtk_dialog_run() can display a window
    // while its input events remain blocked when GTK is initialized inside the
    // emulator process. Run the GTK dialog in a short-lived copy of this
    // executable instead. This keeps GTK native (no Zenity/KDialog dependency)
    // while isolating GDK/Xlib state from ramen/GLX.
    const HELPER_ARG: &str = "--__opengmk-dialog-helper";
    const MAX_FIELD_SIZE: u64 = 16 * 1024 * 1024;

    fn write_field(writer: &mut impl Write, value: &str) -> Result<(), String> {
        let bytes = value.as_bytes();
        let length = u64::try_from(bytes.len()).map_err(|_| "dialog text is too large".to_string())?;
        writer.write_all(&length.to_le_bytes()).and_then(|_| writer.write_all(bytes))
            .map_err(|error| format!("failed to send dialog text to GTK helper: {error}"))
    }

    fn read_field(reader: &mut impl Read) -> Result<String, String> {
        let mut length = [0u8; 8];
        reader.read_exact(&mut length).map_err(|error| format!("failed to read dialog request: {error}"))?;
        let length = u64::from_le_bytes(length);
        if length > MAX_FIELD_SIZE {
            return Err("dialog text exceeds the 16 MiB helper limit".into());
        }
        let mut bytes = vec![0; length as usize];
        reader.read_exact(&mut bytes).map_err(|error| format!("failed to read dialog text: {error}"))?;
        String::from_utf8(bytes).map_err(|error| format!("dialog text is not valid UTF-8: {error}"))
    }

    fn gtk_dialog_in_helper(title: &str, message: &str, question: bool) -> Result<bool, String> {
        let executable = std::env::current_exe()
            .map_err(|error| format!("cannot locate the OpenGMK executable: {error}"))?;
        let mut child = Command::new(executable)
            .arg(HELPER_ARG)
            .arg(if question { "question" } else { "message" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("failed to start GTK dialog helper: {error}"))?;

        let write_result = if let Some(mut stdin) = child.stdin.take() {
            write_field(&mut stdin, title).and_then(|_| write_field(&mut stdin, message))
        } else {
            Err("GTK dialog helper has no input pipe".into())
        };
        if let Err(error) = write_result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }

        let output = child.wait_with_output()
            .map_err(|error| format!("failed waiting for GTK dialog helper: {error}"))?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(if detail.is_empty() {
                format!("GTK dialog helper exited with {}", output.status)
            } else {
                format!("GTK dialog helper failed: {detail}")
            });
        }

        match String::from_utf8_lossy(&output.stdout).trim() {
            "1" => Ok(true),
            "0" => Ok(false),
            other => Err(format!("GTK dialog helper returned an invalid response: {other:?}")),
        }
    }

    /// Entry point used only by the private child-process mode in main().
    /// It deliberately bypasses fallback logic to avoid spawning helpers recursively.
    pub fn helper_main() -> i32 {
        let mut args = std::env::args();
        let _executable = args.next();
        let _helper_flag = args.next();
        let question = match args.next().as_deref() {
            Some("question") => true,
            Some("message") => false,
            _ => {
                eprintln!("invalid internal dialog helper mode");
                return 2;
            }
        };

        let result = (|| {
            let stdin = io::stdin();
            let mut input = stdin.lock();
            let title = read_field(&mut input)?;
            let message = read_field(&mut input)?;
            gtk_dialog(&title, &message, question)
        })();

        match result {
            Ok(answer) => {
                println!("{}", if answer { "1" } else { "0" });
                0
            }
            Err(error) => {
                eprintln!("{error}");
                1
            }
        }
    }

    fn with_fallback(title: &str, message: &str, question: bool) -> Result<bool, String> {
        match gtk_dialog_in_helper(title, message, question) {
            Ok(result) => Ok(result),
            Err(gtk_error) => terminal_dialog(title, message, question).map_err(|terminal_error| {
                format!("GTK dialog unavailable ({gtk_error}); terminal fallback unavailable ({terminal_error})")
            }),
        }
    }

    pub fn show_message(title: &str, message: &str) -> Result<(), String> {
        with_fallback(title, message, false).map(|_| ())
    }

    pub fn show_question(title: &str, message: &str) -> Result<bool, String> {
        with_fallback(title, message, true)
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    pub fn show_message(_title: &str, _message: &str) -> Result<(), String> {
        Err("native message dialogs are not implemented for this platform".into())
    }

    pub fn show_question(_title: &str, _message: &str) -> Result<bool, String> {
        Err("native message dialogs are not implemented for this platform".into())
    }
}

pub use platform::{show_message, show_question};

#[cfg(target_os = "linux")]
pub use platform::helper_main;
