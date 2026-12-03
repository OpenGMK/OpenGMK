//! Native message dialogs used by GameMaker's `show_message()` and
//! `show_question()` functions.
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
        fn DialogBoxIndirectParamW(
            instance: *mut c_void,
            template: *const c_void,
            parent: *mut c_void,
            dialog_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
            init_param: isize,
        ) -> isize;
        fn EndDialog(dialog: *mut c_void, result: isize) -> i32;
        fn GetActiveWindow() -> *mut c_void;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut c_void;
    }

    const WM_COMMAND: u32 = 0x0111;
    const WM_INITDIALOG: u32 = 0x0110;
    const WM_CLOSE: u32 = 0x0010;
    const WM_KEYDOWN: u32 = 0x0100;
    const VK_ESCAPE: usize = 0x1B;
    const IDCANCEL: u16 = 2;
    const FIRST_BUTTON_ID: u16 = 1001;

    // A dialog template is a packed Win32 structure. Keep the backing storage
    // DWORD-aligned and write fields explicitly to avoid relying on Rust struct
    // layout for the variable-length template data.
    struct TemplateBuffer {
        words: Vec<u32>,
        len: usize,
    }

    impl TemplateBuffer {
        fn new() -> Self {
            Self { words: Vec::new(), len: 0 }
        }

        fn write_u8(&mut self, value: u8) {
            let index = self.len / 4;
            let shift = (self.len % 4) * 8;
            if index == self.words.len() {
                self.words.push(0);
            }
            self.words[index] = (self.words[index] & !(0xff << shift)) | ((value as u32) << shift);
            self.len += 1;
        }

        fn write_u16(&mut self, value: u16) {
            self.write_u8(value as u8);
            self.write_u8((value >> 8) as u8);
        }

        fn write_u32(&mut self, value: u32) {
            self.write_u16(value as u16);
            self.write_u16((value >> 16) as u16);
        }

        fn write_wide(&mut self, value: &str) {
            for unit in wide(value) {
                self.write_u16(unit);
            }
        }

        fn align_dword(&mut self) {
            while self.len % 4 != 0 {
                self.write_u8(0);
            }
        }

        fn as_ptr(&self) -> *const c_void {
            self.words.as_ptr().cast()
        }

        fn add_item(
            &mut self,
            style: u32,
            x: i16,
            y: i16,
            width: i16,
            height: i16,
            id: u16,
            class_atom: u16,
            text: &str,
        ) {
            self.align_dword();
            self.write_u32(style);
            self.write_u32(0); // extended style
            self.write_u16(x as u16);
            self.write_u16(y as u16);
            self.write_u16(width as u16);
            self.write_u16(height as u16);
            self.write_u16(id);
            self.write_u16(0xffff); // predefined window class follows
            self.write_u16(class_atom);
            self.write_wide(text);
            self.write_u16(0); // no creation data
            self.align_dword();
        }
    }

    unsafe extern "system" fn ext_dialog_proc(
        dialog: *mut c_void,
        message: u32,
        wparam: usize,
        _lparam: isize,
    ) -> isize {
        match message {
            WM_INITDIALOG => 1,
            WM_COMMAND => {
                let id = (wparam & 0xffff) as u16;
                if (FIRST_BUTTON_ID..FIRST_BUTTON_ID + 3).contains(&id) {
                    let result = (id - FIRST_BUTTON_ID + 1) as isize;
                    EndDialog(dialog, result);
                    1
                } else if id == IDCANCEL {
                    EndDialog(dialog, 0);
                    1
                } else {
                    0
                }
            }
            WM_CLOSE => {
                EndDialog(dialog, 0);
                1
            }
            WM_KEYDOWN if wparam == VK_ESCAPE => {
                EndDialog(dialog, 0);
                1
            }
            _ => 0,
        }
    }

    fn show_message_ext_native(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        const WS_POPUP: u32 = 0x8000_0000;
        const WS_CAPTION: u32 = 0x00c0_0000;
        const WS_SYSMENU: u32 = 0x0008_0000;
        const WS_CHILD: u32 = 0x4000_0000;
        const WS_VISIBLE: u32 = 0x1000_0000;
        const WS_TABSTOP: u32 = 0x0001_0000;
        const SS_NOPREFIX: u32 = 0x0080;
        const BS_PUSHBUTTON: u32 = 0x0000_0000;
        const BS_DEFPUSHBUTTON: u32 = 0x0001;
        const DS_SETFONT: u32 = 0x0040;
        const DS_MODALFRAME: u32 = 0x0080;
        const DS_SETFOREGROUND: u32 = 0x0200;
        const DS_CENTER: u32 = 0x0800;
        const STATIC_CLASS: u16 = 0x0082;
        const BUTTON_CLASS: u16 = 0x0080;

        let visible: Vec<(usize, &str)> = buttons.iter().enumerate()
            .filter(|(_, text)| !text.is_empty())
            .map(|(index, text)| (index + 1, *text))
            .collect();
        let title = if title.is_empty() { "OpenGMK" } else { title };

        // Dialog units are based on the selected system font. Size the
        // buttons for their captions, then estimate a wrapped message height.
        let button_widths: Vec<i16> = visible.iter().map(|(_, label)| {
            label.encode_utf16().count().saturating_mul(5).saturating_add(24).clamp(72, 132) as i16
        }).collect();
        let spacing: i16 = 8;
        let buttons_width = button_widths.iter().copied().sum::<i16>()
            + button_widths.len().saturating_sub(1) as i16 * spacing;
        let dialog_width = (buttons_width + 40).max(280).min(480);
        let chars_per_line = ((dialog_width - 20) / 5).max(1) as usize;
        let estimated_lines: usize = message.lines()
            .map(|line| {
                let chars = line.encode_utf16().count().max(1);
                (chars + chars_per_line - 1) / chars_per_line
            })
            .sum::<usize>()
            .max(1);
        let message_height = (estimated_lines * 14).clamp(28, 140) as i16;
        let message_y: i16 = 10;
        let button_y = message_y + message_height + 12;
        let dialog_height = button_y + 32;

        let mut template = TemplateBuffer::new();
        template.write_u32(WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFOREGROUND | DS_CENTER | DS_SETFONT);
        template.write_u32(0); // extended style
        template.write_u16((1 + visible.len()) as u16); // message label plus visible buttons
        template.write_u16(0); // x
        template.write_u16(0); // y
        template.write_u16(dialog_width as u16);
        template.write_u16(dialog_height as u16);
        template.write_u16(0); // no menu
        template.write_u16(0); // default dialog class
        template.write_wide(title);
        template.write_u16(9); // font point size
        template.write_wide("Segoe UI");
        template.align_dword();

        let message_style = WS_CHILD | WS_VISIBLE | SS_NOPREFIX;
        template.add_item(message_style, 10, message_y, dialog_width - 20, message_height, 1000, STATIC_CLASS, message);

        let start_x = (dialog_width - buttons_width) / 2;
        let mut x = start_x;
        for (visible_index, ((slot, label), button_width)) in visible.iter().zip(button_widths.iter()).enumerate() {
            let is_default = visible_index == 0;
            let button_style = WS_CHILD | WS_VISIBLE | WS_TABSTOP
                | if is_default { BS_DEFPUSHBUTTON } else { BS_PUSHBUTTON };
            template.add_item(
                button_style,
                x,
                button_y,
                *button_width,
                22,
                FIRST_BUTTON_ID + (*slot as u16) - 1,
                BUTTON_CLASS,
                label,
            );
            x += *button_width + spacing;
        }

        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err("GetModuleHandleW failed while creating show_message_ext".into());
        }
        let result = unsafe {
            DialogBoxIndirectParamW(
                instance,
                template.as_ptr(),
                GetActiveWindow(),
                Some(ext_dialog_proc),
                0,
            )
        };

        if result == -1 {
            Err("DialogBoxIndirectParamW failed while creating show_message_ext".into())
        } else {
            Ok(result as i32)
        }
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

    pub fn show_message_ext(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        show_message_ext_native(title, message, buttons)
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

    // GameMaker uses '&' to mark a mnemonic. GTK uses '_', and a literal
    // underscore must be doubled to avoid accidentally creating a mnemonic.
    fn gtk_mnemonic_text(value: &str) -> CString {
        let mut output = String::with_capacity(value.len());
        let mut chars = value.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '&' => match chars.next() {
                    Some(next) => {
                        output.push('_');
                        if next == '_' { output.push('_'); }
                        output.push(next);
                    }
                    None => output.push('&'),
                },
                '_' => output.push_str("__"),
                '\0' => output.push('�'),
                other => output.push(other),
            }
        }
        CString::new(output).expect("embedded NULs were replaced")
    }

    fn gtk_dialog_ext(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        const GTK_WIN_POS_CENTER: c_int = 1;

        let gtk = gtk()?;
        ensure_gtk_initialized(gtk)?;

        let title = c_string(if title.is_empty() { "OpenGMK" } else { title });
        let message = c_string(message);
        let dialog = unsafe { (gtk.dialog_new)() };
        if dialog.is_null() {
            return Err("GTK failed to create a show_message_ext dialog".into());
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

            let mut first_response = 0;
            for (index, button) in buttons.iter().enumerate() {
                if button.is_empty() { continue; }
                let label = gtk_mnemonic_text(button);
                let response = (index + 1) as c_int;
                (gtk.dialog_add_button)(dialog, label.as_ptr(), response);
                if first_response == 0 { first_response = response; }
            }
            if first_response != 0 {
                (gtk.dialog_set_default_response)(dialog, first_response);
            }

            (gtk.widget_show_all)(dialog);
            let response = (gtk.dialog_run)(dialog);
            (gtk.widget_destroy)(dialog);

            if (1..=3).contains(&response) { Ok(response) } else { Ok(0) }
        }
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

    fn terminal_button_label(value: &str) -> String {
        let mut output = String::with_capacity(value.len());
        let mut chars = value.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '&' {
                if let Some(next) = chars.next() {
                    output.push(next);
                } else {
                    output.push('&');
                }
            } else {
                output.push(ch);
            }
        }
        output
    }

    fn terminal_dialog_ext(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err("no interactive terminal is available for the show_message_ext fallback".into());
        }

        let mut output = io::stderr().lock();
        let mut input = io::stdin().lock();
        writeln!(output, "\n{title}\n{message}")
            .map_err(|e| format!("failed to write terminal dialog: {e}"))?;

        let mut first_visible = None;
        for (index, button) in buttons.iter().enumerate() {
            if button.is_empty() { continue; }
            if first_visible.is_none() { first_visible = Some(index + 1); }
            let display = terminal_button_label(button);
            writeln!(output, "  {}) {}", index + 1, display)
                .map_err(|e| format!("failed to write terminal button: {e}"))?;
        }

        loop {
            write!(output, "Choose 1-3 (Enter = first available, 0 = cancel): ")
                .and_then(|_| output.flush())
                .map_err(|e| format!("failed to write terminal prompt: {e}"))?;
            let mut answer = String::new();
            if input.read_line(&mut answer).map_err(|e| format!("failed to read terminal input: {e}"))? == 0 {
                return Err("terminal input was closed before a button was selected".into());
            }
            let answer = answer.trim();
            if answer.is_empty() {
                return Ok(first_visible.unwrap_or(0) as i32);
            }
            if answer.eq_ignore_ascii_case("esc") || answer == "0" || answer.eq_ignore_ascii_case("q") {
                return Ok(0);
            }
            match answer.parse::<usize>() {
                Ok(index @ 1..=3) if !buttons[index - 1].is_empty() => return Ok(index as i32),
                _ => writeln!(output, "Please select a visible button (1-3), or 0 to cancel.")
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

    fn gtk_dialog_ext_in_helper(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        let executable = std::env::current_exe()
            .map_err(|error| format!("cannot locate the OpenGMK executable: {error}"))?;
        let mut child = Command::new(executable)
            .arg(HELPER_ARG)
            .arg("ext")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("failed to start GTK dialog helper: {error}"))?;

        let write_result = if let Some(mut stdin) = child.stdin.take() {
            write_field(&mut stdin, title)
                .and_then(|_| write_field(&mut stdin, message))
                .and_then(|_| write_field(&mut stdin, buttons[0]))
                .and_then(|_| write_field(&mut stdin, buttons[1]))
                .and_then(|_| write_field(&mut stdin, buttons[2]))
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

        let response = String::from_utf8_lossy(&output.stdout).trim().parse::<i32>()
            .map_err(|_| format!("GTK dialog helper returned an invalid response: {:?}", String::from_utf8_lossy(&output.stdout).trim()))?;
        if (0..=3).contains(&response) {
            Ok(response)
        } else {
            Err(format!("GTK dialog helper returned an out-of-range response: {response}"))
        }
    }

    /// Entry point used only by the private child-process mode in main().
    /// It deliberately bypasses fallback logic to avoid spawning helpers recursively.
    pub fn helper_main() -> i32 {
        let mut args = std::env::args();
        let _executable = args.next();
        let _helper_flag = args.next();
        let mode = match args.next().as_deref() {
            Some("question") => "question",
            Some("message") => "message",
            Some("ext") => "ext",
            _ => {
                eprintln!("invalid internal dialog helper mode");
                return 2;
            }
        };

        let result = (|| -> Result<i32, String> {
            let stdin = io::stdin();
            let mut input = stdin.lock();
            let title = read_field(&mut input)?;
            let message = read_field(&mut input)?;
            match mode {
                "ext" => {
                    let button1 = read_field(&mut input)?;
                    let button2 = read_field(&mut input)?;
                    let button3 = read_field(&mut input)?;
                    gtk_dialog_ext(&title, &message, [&button1, &button2, &button3])
                }
                "question" => gtk_dialog(&title, &message, true).map(|answer| if answer { 1 } else { 0 }),
                _ => gtk_dialog(&title, &message, false).map(|_| 0),
            }
        })();

        match result {
            Ok(answer) => {
                println!("{answer}");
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

    fn with_fallback_ext(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        match gtk_dialog_ext_in_helper(title, message, buttons) {
            Ok(result) => Ok(result),
            Err(gtk_error) => terminal_dialog_ext(title, message, buttons).map_err(|terminal_error| {
                format!("GTK dialog unavailable ({gtk_error}); terminal fallback unavailable ({terminal_error})")
            }),
        }
    }

    pub fn show_message_ext(title: &str, message: &str, buttons: [&str; 3]) -> Result<i32, String> {
        with_fallback_ext(title, message, buttons)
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

    pub fn show_message_ext(_title: &str, _message: &str, _buttons: [&str; 3]) -> Result<i32, String> {
        Err("show_message_ext is not implemented for this platform".into())
    }
}

pub use platform::{show_message, show_message_ext, show_question};

#[cfg(target_os = "linux")]
pub use platform::helper_main;
