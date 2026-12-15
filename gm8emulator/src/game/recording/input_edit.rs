use crate::{
    game::{
        recording::{
            keybinds::Binding,
            window::{EmulatorContext, Openable, Window},
            KeyState,
        },
        replay::{FrameRng, Input, Replay},
    },
    imgui_utils::*,
    input::Button,
};

use super::popup_dialog::{string_input::RNGSelect, Dialog, DialogState};
use imgui::*;
use std::collections::BTreeMap;

#[derive(PartialEq, Eq)]
enum MouseSelection {
    None,
    Left,
    //Middle,
    Right,
    Fixed,
}
#[derive(PartialEq, Eq, Copy, Clone)]
enum TableColor {
    DISABLED,
    CURRENT,
    SELECTED,
    DEFAULT,
    NONE,
}
pub struct InputEditWindow {
    is_open: bool,
    updated: bool,
    keys: Vec<u8>,
    states: Vec<Vec<KeyState>>,
    last_frame: usize,
    last_rerecords: u64,
    scroll_y: f32,
    hovered_text: Option<&'static str>,
    scroll_to_current_frame: bool,

    setting_mouse_pos_for_frame: Option<usize>,
    setting_mouse_pos_end_frame: Option<usize>,
    single_frame_mouse: bool,

    is_selecting: MouseSelection,
    selection_column: Option<usize>,
    selection_start_index: usize,
    selection_end_index: usize,

    context_menu: bool,
    /// The indices for the context menu. First value contains the frame, second value is the column that was clicked on, if it existed
    context_menu_indices: (usize, Option<usize>),
    context_menu_keystate: KeyState,

    rng_select: RNGSelect,
}

struct RowColorStack<'a> {
    ui: &'a Ui,
    row_color: Option<ColorStackToken<'a>>,
    row_color_alt: Option<ColorStackToken<'a>>,

    last_table_color: TableColor,
}

impl RowColorStack<'_> {
    fn new(ui: &Ui) -> RowColorStack {
        RowColorStack {
            ui,
            row_color: None,
            row_color_alt: None,
            last_table_color: TableColor::NONE
        }
    }

    fn drop_current_colors(&mut self) {
        if let Some(alt_color) = std::mem::take(&mut self.row_color_alt) {
            alt_color.end();
        }
        if let Some(color) = std::mem::take(&mut self.row_color) {
            color.end();
        }
    }

    /// Sets the row color and alternative row color.
    pub fn set_table_colors(&mut self, color: [f32; 4], color_alt: [f32; 4]) {
        self.drop_current_colors();
        self.row_color = Some(self.ui.push_style_color(StyleColor::TableRowBg, color));
        self.row_color_alt = Some(self.ui.push_style_color(StyleColor::TableRowBgAlt, color_alt));
    }

    pub fn set_table_color(&mut self, color: TableColor) {
        if self.last_table_color != color {
            self.last_table_color = color;
            match color {
                TableColor::NONE => {},
                TableColor::DISABLED => self.set_table_colors(BGCOLOR_DISABLED, BGCOLOR_DISABLED_ALT),
                TableColor::SELECTED => self.set_table_colors(BGCOLOR_SELECTED, BGCOLOR_SELECTED_ALT),
                TableColor::CURRENT => self.set_table_colors(BGCOLOR_CURRENT, BGCOLOR_CURRENT_ALT),
                TableColor::DEFAULT => {
                    self.drop_current_colors();
                },
            }
        }
    }

    fn end(self) {
        // Left empty for drop
    }
}

impl Drop for RowColorStack<'_> {
    fn drop(&mut self) {
        self.drop_current_colors();
    }
}

const INPUT_TABLE_WIDTH: f32 = 50.0;
const INPUT_TABLE_RNG_WIDTH: f32 = INPUT_TABLE_WIDTH * 1.5;
const INPUT_TABLE_MOUSE_WIDTH: f32 = INPUT_TABLE_WIDTH * 1.5;
const INPUT_TABLE_HEIGHT: f32 = 20.0;
const INPUT_TABLE_YPOS: f32 = 44.0;
const TABLE_PADDING: f32 = 2.0;
const TOTAL_INPUT_TABLE_HEIGHT: f32 = INPUT_TABLE_HEIGHT + TABLE_PADDING * 2.0; // total height = table height + top padding + bottom padding
const TABLE_CLIPPING: f32 = TOTAL_INPUT_TABLE_HEIGHT * 2.0; // draw 2 elements above and below the visible region

macro_rules! rgb {
    ($r:expr, $g:expr, $b:expr) => {
        // create rgb value with 0.5 alpha
        //0x80000000|($b&0xFF)<<16|($g&0xFF)<<8|($r&0xFF)
        [($r as f32) / 255.0, ($g as f32) / 255.0, ($b as f32) / 255.0, 0.5]
    };
}
const BGCOLOR_CURRENT: [f32; 4] = rgb!(145, 210, 145);
const BGCOLOR_CURRENT_ALT: [f32; 4] = rgb!(120, 165, 121);
const BGCOLOR_DISABLED: [f32; 4] = rgb!(210, 145, 145);
const BGCOLOR_DISABLED_ALT: [f32; 4] = rgb!(165, 120, 120);
const BGCOLOR_SELECTED: [f32; 4] = rgb!(244, 231, 90);
const BGCOLOR_SELECTED_ALT: [f32; 4] = rgb!(232, 223, 127);

impl Window for InputEditWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        Some(super::WindowKind::InputEditor)
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        // todo: figure out a better system for when to update this.
        let frame_changed = self.last_frame != info.config.current_frame || !self.updated;
        if frame_changed || self.last_rerecords != info.config.rerecords {
            self.updated = true;
            self.last_frame = info.config.current_frame;
            self.last_rerecords = info.config.rerecords;
            self.scroll_to_current_frame |= frame_changed;
            self.update_keys(info.replay);
        }

        if self.setting_mouse_pos_for_frame.is_some() && !*info.setting_mouse_pos {
            let frame = self.setting_mouse_pos_for_frame.unwrap();
            if info.config.current_frame <= frame && frame < info.replay.frame_count() {
                // If we have a new mouse position, set it to that
                let new_mouse_pos = info.new_mouse_pos.take().unwrap_or_else(|| {
                    // Otherwise if we pressed Escape to unset the mouse, use the previous frames mouse position
                    if frame == 0 {
                        (0, 0)
                    } else {
                        let replay_frame = info.replay.get_frame(frame - 1).unwrap();
                        (replay_frame.mouse_x, replay_frame.mouse_y)
                    }
                });
                self.update_mouse_position_for_frame(
                    frame,
                    self.setting_mouse_pos_end_frame,
                    new_mouse_pos.0,
                    new_mouse_pos.1,
                    info.replay,
                );
                info.time_tree.rewind_branch(frame);
            }
            self.setting_mouse_pos_for_frame = None;
            self.setting_mouse_pos_end_frame = None;
        }

        let mut is_open = self.is_open;
        let window_padding_style_var = info.frame.push_style_var(StyleVar::WindowPadding([0.0, 0.0]));
        info.frame.window(Self::window_name()).opened(&mut is_open).build(|| {
            info.frame.set_cursor_pos([0.0, INPUT_TABLE_YPOS]);
            let cell_padding_style_var = info.frame.push_style_var(StyleVar::CellPadding([TABLE_PADDING, 0.0]));

            let mut table_size = info.frame.window_size();
            table_size[1] -= INPUT_TABLE_YPOS;

            if let Some(table_token) = info.frame.begin_table_with_sizing(
                "Input",
                self.keys.len() + Self::ADDITIONAL_COLUMNS, // + Frame counter column, mouse input column etc
                TableFlags::ROW_BG
                    | TableFlags::REORDERABLE
                    | TableFlags::BORDERS
                    | TableFlags::NO_PAD_OUTER_X
                    | TableFlags::NO_PAD_INNER_X
                    | TableFlags::SCROLL_Y,
                table_size,
                0.0,
            ) {
                let mut row_color_stack = RowColorStack::new(info.frame);

                // Leave the header blank so the frame seek area doesn't suggest loading a specific slot.
                info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                    "",
                    TableColumnFlags::WIDTH_FIXED | TableColumnFlags::NO_RESIZE | TableColumnFlags::NO_REORDER,
                    TOTAL_INPUT_TABLE_HEIGHT,
                ));
                info.frame.table_setup_column_with(TableColumnSetup::with_flags("Frame", TableColumnFlags::NO_REORDER));
                for key in self.keys.iter() {
                    if let Ok(button) = Button::try_from(*key) {
                        info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                            button.to_string(),
                            TableColumnFlags::WIDTH_FIXED,
                            INPUT_TABLE_WIDTH,
                        ));
                    }
                }
                info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                    "RNG",
                    TableColumnFlags::NO_REORDER | TableColumnFlags::WIDTH_FIXED,
                    INPUT_TABLE_RNG_WIDTH,
                ));
                info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                    "Mouse",
                    TableColumnFlags::NO_REORDER | TableColumnFlags::WIDTH_FIXED,
                    INPUT_TABLE_MOUSE_WIDTH,
                ));
                info.frame.table_setup_scroll_freeze(0, 1); // freeze header row
                info.frame.table_headers_row();

                if self.scroll_to_current_frame {
                    self.scroll_to_current_frame = false;
                    info.frame.set_scroll_y(
                        info.config.current_frame as f32 * TOTAL_INPUT_TABLE_HEIGHT - TOTAL_INPUT_TABLE_HEIGHT * 2.0,
                    );
                }

                self.scroll_y = info.frame.scroll_y();

                self.draw_input_rows(info, &mut row_color_stack);
                self.check_selection(info);

                row_color_stack.end();
                table_token.end();
            }
            cell_padding_style_var.end();

            let hovered_text = if self.is_selecting != MouseSelection::None {
                let count = self.selection_start_index.abs_diff(self.selection_end_index) + 1;
                Some(match self.hovered_text {
                    Some(text) => format!("{} selected; {}", count, text),
                    _ => format!("{} selected", count),
                })
            } else {
                self.hovered_text.map(String::from)
            };

            if let Some(text) = hovered_text {
                info.frame.set_cursor_pos([8.0, 22.0]);
                info.frame.text(text.as_str());
                self.hovered_text = None;
            }

            let text = "Single Frame Mouse Editing:";
            let size = info.frame.calc_text_size(text);
            // Technically igGetFrameHeightWithSpacing returns it with ItemSpacing.y instead of ItemInnerSpacing.x but
            //   those are the same at the moment and I can't be bothered to figure out how to get ItemInnerSpacing.x right now. :)
            let height = info.frame.frame_height_with_spacing();
            let x = info.frame.window_size()[0] - height - size[0];
            info.frame.set_cursor_pos([x - 8.0, 22.0]);

            info.frame.text(text);
            info.frame.same_line();
            info.frame.checkbox("##mouse", &mut self.single_frame_mouse);
        });
        self.is_open = is_open;

        window_padding_style_var.end();
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn name(&self) -> String {
        Self::window_name().to_owned()
    }

    fn show_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        self.display_context_menu(info)
    }

    fn context_menu_close(&mut self) {
        self.context_menu = false;
        self.is_selecting = MouseSelection::None;
    }

    fn handle_modal(&mut self, info: &mut EmulatorContext) -> bool {
        let mut any_open = false;
        match self.rng_select.show(info) {
            DialogState::Submit => {
                let new_seed = self.rng_select.get_result();
                let start = usize::min(self.selection_start_index, self.selection_end_index);
                let end = usize::max(self.selection_start_index, self.selection_end_index);

                assert!(start >= info.config.current_frame);
                assert!(end < info.replay.frame_count());

                for frame_index in start..(end + 1) {
                    info.replay.get_frame_mut(frame_index).unwrap().new_seed = new_seed.clone();
                }
                info.time_tree.rewind_branch(start);
                self.is_selecting = MouseSelection::None; // Once the dialog is submitted, stop displaying the selection
            },
            DialogState::Open => {
                any_open = true;

                // Kind of a hack but the dialog can only be opened with the right-click context menu by selecting certain frames.
                // Closing the context menu hides the selection so we show it again for as long as the dialog is open
                self.is_selecting = MouseSelection::Fixed;
            },
            _ => self.is_selecting = MouseSelection::None, // Once the dialog is closed, stop displaying the selection (Closed, Cancelled, Invalid, etc)
        };

        any_open
    }
}

impl Openable<Self> for InputEditWindow {
    fn window_name() -> &'static str {
        "Input Editor"
    }

    fn open(_id: usize) -> Self {
        Self::new()
    }
}

impl InputEditWindow {
    const ADDITIONAL_COLUMNS: usize = 4; // Save, Frame, RNG and Mouse
    const ADDITIONAL_COLUMNS_INFRONT: usize = 2; // Save and Frame precede the key columns

    fn new() -> Self {
        Self {
            is_open: true,
            updated: false,
            keys: Vec::new(),
            states: Vec::new(),
            last_frame: 0,
            last_rerecords: 0,
            scroll_y: 0.0,
            hovered_text: None,
            scroll_to_current_frame: false,

            setting_mouse_pos_for_frame: None,
            setting_mouse_pos_end_frame: None,
            single_frame_mouse: false,

            is_selecting: MouseSelection::None,
            selection_column: None,
            selection_start_index: 0,
            selection_end_index: 0,

            context_menu: false,
            context_menu_indices: (0, None),
            context_menu_keystate: KeyState::Neutral,

            rng_select: RNGSelect::new("Pick RNG"),
        }
    }

    fn update_mouse_position_for_frame(
        &mut self,
        frame: usize,
        end_frame: Option<usize>,
        x: i32,
        y: i32,
        replay: &mut Replay,
    ) {
        // Update the mouse position for the current frame or a range of frames.
        // If setting just the current frame, update all following frames with the same mouse position if self.single_mouse_frame is not set.
        if let Some(replay_frame) = replay.get_frame_mut(frame) {
            if self.single_frame_mouse && end_frame.is_none() {
                // Update just this frame
                replay_frame.mouse_x = x;
                replay_frame.mouse_y = y;
            } else {
                // Update this and all following frames that have had the same mouse position
                let old_mouse_x = replay_frame.mouse_x;
                let old_mouse_y = replay_frame.mouse_y;
                replay_frame.mouse_x = x;
                replay_frame.mouse_y = y;

                let mut current_frame = frame + 1;
                while let Some(next_frame) = replay.get_frame_mut(current_frame) {
                    if end_frame.is_some() && current_frame <= end_frame.unwrap()
                        || end_frame.is_none() && next_frame.mouse_x == old_mouse_x && next_frame.mouse_y == old_mouse_y
                    {
                        next_frame.mouse_x = x;
                        next_frame.mouse_y = y;
                        current_frame += 1;
                    } else {
                        break;
                    }
                }
            }
        }
    }

    fn display_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        let EmulatorContext {
            frame,
            replay,
            new_mouse_pos,
            setting_mouse_pos,
            ..
        } = info;

        if let Some(key_index) = self.context_menu_indices.1 {
            // Context menu is to modify input, show the key context menu
            if self.selection_start_index == self.selection_end_index {
                if !self.context_menu_keystate.menu(frame) {
                    let frame_index = self.context_menu_indices.0;

                    self.update_replay_keystate(frame_index, key_index, self.context_menu_keystate, replay);
                    info.time_tree.rewind_branch(frame_index);

                    self.is_selecting = MouseSelection::None;
                    self.context_menu = false;
                }
            } else {
                if let Some(state) = self.any_button_menu(frame) {
                    let start = usize::min(self.selection_start_index, self.selection_end_index);
                    let end = usize::max(self.selection_start_index, self.selection_end_index);

                    for frame_index in start..end {
                        self.update_replay_keystate(frame_index, key_index, state, replay);
                    }
                    info.time_tree.rewind_branch(start);

                    self.is_selecting = MouseSelection::None;
                    self.context_menu = false;

                    // fix key states
                    self.update_keys(info.replay);
                }
            }
        } else {
            // Context menu is not editing input, show general options
            let start = usize::min(self.selection_start_index, self.selection_end_index);
            let end = usize::max(self.selection_start_index, self.selection_end_index);

            if frame.menu_item("Add 1 frame before") {
                self.add_frames(info, start, 1);
                self.context_menu = false;
            } else if frame.menu_item("Add 10 frames before") {
                self.add_frames(info, start, 10);
                self.context_menu = false;
            } else if frame.menu_item("Add 50 frames before") {
                self.add_frames(info, start, 50);
                self.context_menu = false;
            } else if frame.menu_item("Add 1 frame after") {
                self.add_frames(info, start, 1);
                self.context_menu = false;
            } else if frame.menu_item("Add 10 frames after") {
                self.add_frames(info, start, 10);
                self.context_menu = false;
            } else if frame.menu_item("Add 50 frames after") {
                self.add_frames(info, start, 50);
                self.context_menu = false;
            } else if frame.menu_item("Delete frame(s)") {
                self.delete_frames(replay, start, end);
                info.time_tree.rewind_branch(start);
                self.context_menu = false;
            } else if frame.menu_item("Set Mouse") {
                if let Some(current_frame) = replay.get_frame(start) {
                    **setting_mouse_pos = true;
                    **new_mouse_pos = Some((current_frame.mouse_x, current_frame.mouse_y));
                    self.setting_mouse_pos_for_frame = Some(start);
                    self.setting_mouse_pos_end_frame = Some(end);
                }
                self.context_menu = false;
            } else if frame.menu_item("Run until last selected frame") {
                *info.run_until_frame = Some(end);
                self.context_menu = false;
            } else if frame.menu_item("Pick RNG") {
                info.request_modal(&mut self.rng_select);
                self.context_menu = false;
            }
        }

        self.context_menu
    }

    fn any_button_menu(&self, frame: &imgui::Ui) -> Option<KeyState> {
        Some(if frame.menu_item("Release") {
            KeyState::HeldWillRelease
        } else if frame.menu_item("Release, Press") {
            KeyState::HeldWillDouble
        } else if frame.menu_item("Release, Press, Release") {
            KeyState::HeldWillTriple
        } else if frame.menu_item("Tap Every Frame") {
            KeyState::HeldDoubleEveryFrame
        } else if frame.menu_item("Press") {
            KeyState::NeutralWillPress
        } else if frame.menu_item("Press, Release") {
            KeyState::NeutralWillDouble
        } else if frame.menu_item("Press, Release, Press") {
            KeyState::NeutralWillTriple
        } else if frame.menu_item("Tap Every Frame") {
            KeyState::NeutralDoubleEveryFrame
        } else if frame.menu_item("Cactus-Release") {
            KeyState::NeutralWillCactus
        } else {
            return None;
        })
    }

    fn update_replay_keystate(
        &mut self,
        frame_index: usize,
        key_index: usize,
        new_keystate: KeyState,
        replay: &mut Replay,
    ) {
        let old_keystate = &self.states[frame_index][key_index];
        let old_press = old_keystate.ends_in_press();
        let new_press = new_keystate.ends_in_press();

        if old_press != new_press {
            if let Some(next_keystates) = self.states.get_mut(frame_index + 1) {
                if let Some(new_state) = match next_keystates[key_index] {
                    KeyState::Held | KeyState::HeldWillDouble | KeyState::HeldDoubleEveryFrame => {
                        if new_press {
                            None
                        } else {
                            Some(KeyState::NeutralWillPress)
                        }
                    },

                    KeyState::HeldWillRelease => {
                        if new_press {
                            None
                        } else {
                            Some(KeyState::Neutral)
                        }
                    },

                    KeyState::HeldWillTriple => {
                        if new_press {
                            None
                        } else {
                            Some(KeyState::NeutralWillDouble)
                        }
                    },

                    KeyState::Neutral
                    | KeyState::NeutralWillDouble
                    | KeyState::NeutralDoubleEveryFrame
                    | KeyState::NeutralWillCactus => {
                        if new_press {
                            Some(KeyState::HeldWillRelease)
                        } else {
                            None
                        }
                    },

                    KeyState::NeutralWillPress => {
                        if new_press {
                            Some(KeyState::Held)
                        } else {
                            None
                        }
                    },

                    KeyState::NeutralWillTriple => {
                        if new_press {
                            Some(KeyState::HeldWillDouble)
                        } else {
                            None
                        }
                    },
                } {
                    // If the next frame will have to be adjusted, do that.
                    self.update_replay(frame_index + 1, key_index, replay, new_state);
                }
            }
        }

        self.update_replay(frame_index, key_index, replay, new_keystate);
    }

    fn update_keys(&mut self, replay: &mut Replay) {
        // clear selection if keys need to be updated.
        self.is_selecting = MouseSelection::None;

        self.keys.clear();
        for i in 0..replay.frame_count() {
            if let Some(frame) = replay.get_frame(i) {
                for input in &frame.inputs {
                    match input {
                        Input::KeyPress(btn) | Input::KeyRelease(btn) => {
                            if !self.keys.contains(btn) {
                                self.keys.push(*btn);
                            }
                        },
                        _ => {},
                    }
                }
            }
        }
        self.keys.sort_unstable();

        self.states.clear();
        self.states.reserve(replay.frame_count());
        self.states.push(vec![KeyState::Neutral; self.keys.len()]);

        for i in 0..replay.frame_count() {
            if let Some(frame) = replay.get_frame(i) {
                for input in &frame.inputs {
                    match input {
                        Input::KeyPress(current_key) | Input::KeyRelease(current_key) => {
                            if let Some(index) = self.keys.iter().position(|k| k == current_key) {
                                self.update_keystate(i, index, matches!(input, Input::KeyPress(_)));
                            }
                        },
                        _ => {},
                    }
                }

                self.states.push(self.states[i].clone());
                for state in self.states[i + 1].iter_mut() {
                    *state = match state {
                        KeyState::NeutralWillPress
                        | KeyState::NeutralWillTriple
                        | KeyState::HeldWillDouble
                        | KeyState::HeldDoubleEveryFrame
                        | KeyState::Held => KeyState::Held,
                        KeyState::NeutralWillDouble
                        | KeyState::NeutralDoubleEveryFrame
                        | KeyState::HeldWillRelease
                        | KeyState::NeutralWillCactus
                        | KeyState::HeldWillTriple
                        | KeyState::Neutral => KeyState::Neutral,
                    }
                }
            }
        }
    }

    fn draw_input_rows(&mut self, info: &mut EmulatorContext, row_color_stack: &mut RowColorStack) {
        let set_mouse_bind_pressed = info.keybind_pressed(Binding::SetMouse);
        
        let EmulatorContext {
            replay,
            frame,
            config,
            new_mouse_pos,
            setting_mouse_pos,
            ..
        } = info;

        let mouse_pos = frame.mouse_pos();

        let visible_height = frame.window_size()[1] - INPUT_TABLE_YPOS;
        let float_count = replay.frame_count() as f32;

        let clipped_above = (f32::max(self.scroll_y - TABLE_CLIPPING, 0.0) / TOTAL_INPUT_TABLE_HEIGHT).floor();
        let clipped_below =
            (f32::min(self.scroll_y + visible_height + TABLE_CLIPPING, float_count * TOTAL_INPUT_TABLE_HEIGHT)
                / TOTAL_INPUT_TABLE_HEIGHT).floor();

        if clipped_above > 0.0 {
            // placeholder row for everything above the visible region. To make sure the size stays the same.
            frame.table_next_row_with_height(TableRowFlags::empty(), clipped_above * TOTAL_INPUT_TABLE_HEIGHT);
        }

        let start_index = clipped_above as usize;
        let visible_rows = start_index..clipped_below as usize;
        let mut saves_by_frame = BTreeMap::new();
        for (slot, &node_id) in info.time_tree.savestate_nodes.iter().enumerate() {
            let Some(id) = node_id else { continue };
            let save_frame = info.time_tree.nodes[id].as_ref().unwrap().frame;
            if !visible_rows.contains(&save_frame) {
                continue;
            }
            // Slots are in ascending order. Only a current-path save can replace an earlier slot.
            let on_path = info.time_tree.validate_savestate(id);
            let entry = saves_by_frame.entry(save_frame).or_insert((slot + 1, on_path));
            if on_path && !entry.1 {
                *entry = (slot + 1, true);
            }
        }

        let _align = frame.push_style_var(StyleVar::SelectableTextAlign([0.5, 0.5]));
        let double_click = frame.is_mouse_double_clicked(imgui::MouseButton::Left);
        let mut seek_target = None;
        let mut draw_number = |label: &str, row: usize| {
            let _id = frame.push_id_usize(row);
            let _spacing = frame.push_style_var(StyleVar::ItemSpacing([0.0, 0.0]));
            let _hovered = frame.push_style_color(StyleColor::HeaderHovered, [0.0; 4]);
            let _active = frame.push_style_color(StyleColor::HeaderActive, [0.0; 4]);
            frame.selectable_config(label).size([0.0, TOTAL_INPUT_TABLE_HEIGHT]).build();
            if double_click && frame.is_item_hovered() {
                seek_target = Some(row);
            }
        };

        if start_index < config.current_frame {
            row_color_stack.set_table_color(TableColor::DISABLED);
        }
        for i in visible_rows {
            frame.table_next_row_with_height(TableRowFlags::empty(), TOTAL_INPUT_TABLE_HEIGHT);

            if self.is_selecting != MouseSelection::None
                && self.selection_column.is_none()
                && i >= usize::min(self.selection_start_index, self.selection_end_index)
                && i <= usize::max(self.selection_start_index, self.selection_end_index)
            {
                row_color_stack.set_table_color(TableColor::SELECTED);
            } else if i == config.current_frame {
                row_color_stack.set_table_color(TableColor::CURRENT);
            } else if i > config.current_frame {
                row_color_stack.set_table_color(TableColor::DEFAULT)
            }

            frame.table_set_column_index(0);
            let save = saves_by_frame.get(&i);
            if let Some((_, true)) = save {
                frame.table_set_bg_color(TableBgTarget::CELL_BG, frame.style_color(StyleColor::Button));
            }
            let label = save.map(|(slot, _)| format!("{slot}###save"));
            draw_number(label.as_deref().unwrap_or("###save"), i);
            frame.table_set_column_index(1);
            draw_number(&format!("{i}##frame"), i);

            let mut any_button_hovered = false;
            for j in 0..self.keys.len() {
                frame.table_set_column_index(j + Self::ADDITIONAL_COLUMNS_INFRONT);
                let keystate = &self.states[i][j];
                frame.invisible_button(keystate.repr(), [INPUT_TABLE_WIDTH, TOTAL_INPUT_TABLE_HEIGHT]);

                let hovered = frame.is_item_hovered();
                let item_rect_min: Vec2<f32> = frame.item_rect_min().into();
                let item_rect_size: Vec2<f32> = frame.item_rect_size().into();

                let mut within_selection = false;
                // If we are selecting, check if the button falls withing the range of selected items.
                if self.is_selecting != MouseSelection::None
                    && i >= config.current_frame
                    && j == self.selection_column.unwrap_or(j)
                {
                    if self.is_selecting != MouseSelection::Fixed
                        && !self.context_menu
                        && (hovered
                            || (mouse_pos.1 >= item_rect_min.1 && mouse_pos.1 <= item_rect_min.1 + item_rect_size.1))
                    {
                        // If we don't have a context menu open and the mouse is vertically on this button, mark it as selected
                        within_selection = true;
                        // And set this as the ending index
                        self.selection_end_index = i;
                    } else {
                        // Otherwise check if the index falls within the selected indices
                        within_selection = i >= usize::min(self.selection_start_index, self.selection_end_index)
                            && i <= usize::max(self.selection_start_index, self.selection_end_index);
                    }
                }

                keystate.draw_keystate(
                    frame,
                    item_rect_min - frame.window_pos().into() + Vec2(0.0, TABLE_PADDING),
                    item_rect_size - Vec2(0.0, TABLE_PADDING * 2.0),
                );
                if within_selection {
                    frame.rect(
                        item_rect_min + Vec2(0.0, TABLE_PADDING),
                        item_rect_min + item_rect_size - Vec2(0.0, TABLE_PADDING * 2.0 - 1.0),
                        crate::types::Colour::new(0.3, 0.4, 0.7),
                        128,
                    );
                }

                if hovered {
                    any_button_hovered = true;
                    self.hovered_text = Some(keystate.repr());
                    // if we clicked on an editable frame
                    if i >= config.current_frame {
                        if frame.is_mouse_clicked(imgui::MouseButton::Left) {
                            self.is_selecting = MouseSelection::Left;
                            self.selection_start_index = i;
                            self.selection_end_index = i;
                            self.selection_column = Some(j);
                        } else if frame.is_mouse_clicked(imgui::MouseButton::Right) {
                            self.is_selecting = MouseSelection::Right;
                            self.selection_start_index = i;
                            self.selection_end_index = i;
                            self.selection_column = Some(j);
                        }
                    }
                }
            }

            // RNG Changer
            let current_frame = replay.get_frame_mut(i).unwrap();
            frame.table_set_column_index(self.keys.len() + Self::ADDITIONAL_COLUMNS_INFRONT);
            let text = match current_frame.new_seed {
                None => String::from("-"),
                Some(FrameRng::Override(new_seed)) => format!("{}", new_seed),
                Some(FrameRng::Increment(count)) => format!("+{}", count),
            };

            frame.button_with_size(&text, [INPUT_TABLE_RNG_WIDTH, INPUT_TABLE_HEIGHT]);
            let hovered = frame.is_item_hovered();
            if hovered {
                any_button_hovered = true;
            }
            // If this is a rng change we haven't reached yet and is hovered
            if i >= config.current_frame && hovered {
                if frame.is_mouse_clicked(imgui::MouseButton::Left) {
                    current_frame.new_seed = Some(FrameRng::Increment(match current_frame.new_seed {
                        None | Some(FrameRng::Override(_)) => 1,
                        Some(FrameRng::Increment(count)) => count + 1,
                    }));
                    info.time_tree.rewind_branch(i);
                } else if frame.is_mouse_clicked(imgui::MouseButton::Right) {
                    current_frame.new_seed = match current_frame.new_seed {
                        None => None,
                        Some(FrameRng::Override(new_seed)) => Some(FrameRng::Override(new_seed)),
                        Some(FrameRng::Increment(count)) => {
                            if count == 1 {
                                None
                            } else {
                                Some(FrameRng::Increment(count - 1))
                            }
                        },
                    };
                    info.time_tree.rewind_branch(i);
                } else if frame.is_mouse_clicked(imgui::MouseButton::Middle) {
                    current_frame.new_seed = None;
                    info.time_tree.rewind_branch(i);
                }
            }
            let current_frame = replay.get_frame(i).unwrap();
            let prev_frame = if i == 0 { None } else { replay.get_frame(i - 1) };

            // Mouse Column
            frame.table_set_column_index(self.keys.len() + Self::ADDITIONAL_COLUMNS_INFRONT + 1);
            let mouse_text = if self.single_frame_mouse || prev_frame.is_none() {
                format!("{}, {}", current_frame.mouse_x, current_frame.mouse_y)
            } else {
                // If we are in multi-frame mode for mouse edits then only show mouse coords when it actually changed
                if prev_frame.unwrap().mouse_x == current_frame.mouse_x
                    && prev_frame.unwrap().mouse_y == current_frame.mouse_y
                {
                    String::from("-")
                } else {
                    format!("{}, {}", current_frame.mouse_x, current_frame.mouse_y)
                }
            };

            frame.button_with_size(&mouse_text, [INPUT_TABLE_MOUSE_WIDTH, INPUT_TABLE_HEIGHT]);
            let mouse_hovered = frame.is_item_hovered();
            if mouse_hovered {
                any_button_hovered = true;
            }

            // If we clicked on a mouse input we haven't reached yet
            if i >= config.current_frame {
                if (frame.is_mouse_clicked(imgui::MouseButton::Left) && mouse_hovered) // If we left clicked and are hovering this button
                    || (i == config.current_frame && set_mouse_bind_pressed) // or it's the next frame to be run and we used the keybind
                {
                    **setting_mouse_pos = true;
                    **new_mouse_pos = Some((current_frame.mouse_x, current_frame.mouse_y));
                    self.setting_mouse_pos_for_frame = Some(i);
                } else if frame.is_mouse_clicked(imgui::MouseButton::Middle) && mouse_hovered {
                    self.update_mouse_position_for_frame(
                        i,
                        None,
                        prev_frame.map(|f| f.mouse_x).unwrap_or(0),
                        prev_frame.map(|f| f.mouse_y).unwrap_or(0),
                        *replay,
                    );
                    info.time_tree.rewind_branch(i);
                }
            }

            // If we aren't hovering any of the key buttons, check if we are hovering the current row
            if frame.is_mouse_clicked(imgui::MouseButton::Right)
                && !any_button_hovered
                && frame.is_window_hovered()
                && i >= config.current_frame
            {
                let row_pos = frame.item_rect_min(); // Get last item position to figure out whether or not we are hovering the current row
                if mouse_pos.1 >= row_pos[1] && mouse_pos.1 <= row_pos[1] + INPUT_TABLE_HEIGHT {
                    self.is_selecting = MouseSelection::Right;
                    self.selection_start_index = i;
                    self.selection_end_index = i;
                    self.selection_column = None;
                }
            }
        }

        if float_count - clipped_below > 0.0 {
            // placeholder row for everything below the visible region. To make sure the size stays the same.
            frame.table_next_row_with_height(
                TableRowFlags::empty(),
                (float_count - clipped_below) * TOTAL_INPUT_TABLE_HEIGHT,
            );
        }
        if let Some(target) = seek_target {
            info.seek_to_frame(target);
        }
    }

    fn check_selection(&mut self, info: &mut EmulatorContext) {
        match self.is_selecting {
            MouseSelection::Left => {
                if info.frame.is_mouse_released(imgui::MouseButton::Left) {
                    let start = usize::min(self.selection_start_index, self.selection_end_index);
                    if self.selection_start_index == self.selection_end_index {
                        let mut target_state =
                            self.states[self.selection_start_index][self.selection_column.unwrap()].clone();
                        target_state.click();

                        self.update_replay_keystate(
                            self.selection_start_index,
                            self.selection_column.unwrap(),
                            target_state,
                            info.replay,
                        );
                    } else {
                        let key_index = self.selection_column.unwrap();
                        let end = usize::max(self.selection_start_index, self.selection_end_index);
                        for frame_index in start..end {
                            let mut target_state = self.states[frame_index][key_index].clone();
                            target_state.click();

                            self.update_replay_keystate(frame_index, key_index, target_state, info.replay);
                        }
                    }
                    info.time_tree.rewind_branch(start);
                    self.is_selecting = MouseSelection::None;
                }
            },
            MouseSelection::Right => {
                if info.frame.is_mouse_released(imgui::MouseButton::Right) {
                    if info.request_context_menu() {
                        self.is_selecting = MouseSelection::Fixed;
                        self.context_menu = true;
                        self.context_menu_indices = (self.selection_start_index, self.selection_column);
                        if let Some(index) = self.selection_column {
                            self.context_menu_keystate = self.states[self.selection_start_index][index].clone();
                        }
                    }
                }
            },
            MouseSelection::Fixed => {}, // Don't update the selection automatically if the selection was released (i.e. while context menu or popup are open)
            _ => {
                if !info.frame.is_any_mouse_down() {
                    self.is_selecting = MouseSelection::None;
                }
            },
        }
    }

    fn add_frames(&mut self, info: &mut EmulatorContext, index: usize, count: usize) {
        if count != 0 {
            let mut i = count;
            while i != 0 {
                i -= 1;
                info.replay.insert_new_frame(index);
            }

            info.time_tree.rewind_branch(index);
            self.update_keys(info.replay);
        }
    }

    fn delete_frames(&mut self, replay: &mut Replay, start: usize, end: usize) {
        assert!(start <= end, "delete_frames: start must be less or equal to end");

        if end == replay.frame_count() - 1 {
            replay.truncate_frames(start);
        } else {
            for _ in start..end + 1 {
                replay.delete_frame(start);
                self.states.remove(start);
            }

            // update all key states for the first non-deleted frame to match the previous frame.
            for key in 0..self.keys.len() {
                let start_pressed = if start == 0 {
                    false
                } else {
                    self.states[start-1][key].ends_in_press()
                };

                let state = self.update_keystate_front(start, key, start_pressed).clone();
                self.update_replay(start, key, replay, state);
            }
        }

        self.update_keys(replay);
    }

    fn update_replay(&mut self, frame_index: usize, key_index: usize, replay: &mut Replay, target_state: KeyState) {
        if let Some(replay_frame) = replay.get_frame_mut(frame_index) {
            let mut new_inputs: Vec<Input> = replay_frame
                .inputs
                .iter()
                .filter(|input| match input {
                    Input::KeyPress(key) | Input::KeyRelease(key) => *key != self.keys[key_index],
                    _ => true,
                })
                .cloned()
                .collect();

            target_state.push_key_inputs(self.keys[key_index], &mut new_inputs);
            replay_frame.inputs = new_inputs;

            self.states[frame_index][key_index] = target_state;
        }
    }

    fn update_keystate(&mut self, frame_index: usize, key_index: usize, pressed: bool) {
        let state = &mut self.states[frame_index][key_index];

        macro_rules! invalid {
            () => {{
                println!("Warning: Invalid input order {}: {}", state.repr(), pressed);
                KeyState::Neutral
            }};
        }

        *state = match state {
            KeyState::Held => {
                if pressed {
                    KeyState::Held // this one is not currently possible to enter in tas mode
                } else {
                    KeyState::HeldWillRelease
                }
            },
            KeyState::HeldWillRelease => {
                if pressed {
                    KeyState::HeldWillDouble
                } else {
                    invalid!()
                }
            },
            KeyState::HeldWillDouble => {
                if pressed {
                    invalid!()
                } else {
                    KeyState::HeldWillTriple
                }
            },
            KeyState::HeldWillTriple => invalid!(),

            KeyState::Neutral => {
                if pressed {
                    KeyState::NeutralWillPress
                } else {
                    KeyState::NeutralWillCactus
                }
            },
            KeyState::NeutralWillPress => {
                if pressed {
                    invalid!()
                } else {
                    KeyState::NeutralWillDouble
                }
            },
            KeyState::NeutralWillDouble => {
                if pressed {
                    KeyState::NeutralWillTriple
                } else {
                    invalid!()
                }
            },
            KeyState::NeutralWillTriple => invalid!(),

            _ => {
                if pressed {
                    KeyState::NeutralWillPress
                } else {
                    KeyState::HeldWillRelease
                }
            },
        };
    }

    fn update_keystate_front(&mut self, frame_index: usize, key_index: usize, start_pressed: bool) -> &KeyState {
        let state = &mut self.states[frame_index][key_index];

        if state.starts_with_press() != start_pressed {
            *state = match state {
                KeyState::NeutralWillPress => KeyState::Held,
                KeyState::Neutral | KeyState::NeutralWillDouble | KeyState::NeutralDoubleEveryFrame => {
                    KeyState::HeldWillRelease
                },
                KeyState::NeutralWillTriple => KeyState::HeldWillDouble,
                KeyState::NeutralWillCactus => KeyState::HeldWillRelease,

                KeyState::HeldWillRelease => KeyState::Neutral,
                KeyState::Held | KeyState::HeldWillDouble | KeyState::HeldDoubleEveryFrame => {
                    KeyState::NeutralWillPress
                },
                KeyState::HeldWillTriple => KeyState::NeutralWillDouble,
            }
        }

        state
    }
}
