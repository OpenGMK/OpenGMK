use crate::{
    game::{
        recording::{
            instance_report::InstanceReport,
            keybinds::{Binding, Keybindings},
            popup_dialog::Dialog,
            time_tree::TimeTree,
            KeyState, ProjectConfig, WindowKind,
        },
        replay::{FrameRng, Replay},
        savestate::{self, SaveState},
        Game,
    },
    imgui_utils::Vec2,
    render::RendererState,
};
use std::{borrow::Cow, path::PathBuf};

pub struct EmulatorContext<'a> {
    pub game: &'a mut Game,
    pub frame: &'a imgui::Ui,
    pub game_running: &'a mut bool,
    pub setting_mouse_pos: &'a mut bool,
    pub new_mouse_pos: &'a mut Option<(i32, i32)>,
    pub new_rand: &'a mut Option<FrameRng>,
    pub config: &'a mut ProjectConfig,
    pub err_string: &'a mut Option<String>,
    pub replay: &'a mut Replay,
    pub(super) time_tree: &'a mut TimeTree,

    pub keyboard_state: &'a mut [KeyState; 256],
    pub mouse_state: &'a mut [KeyState; 3],
    pub savestate: &'a mut SaveState,
    pub renderer_state: &'a mut RendererState,
    pub save_buffer: &'a mut savestate::Buffer,
    pub instance_reports: &'a mut Vec<(i32, Option<InstanceReport>)>,

    pub clean_state: &'a mut bool,
    pub run_until_frame: &'a mut Option<usize>,

    pub save_paths: &'a Vec<PathBuf>,
    pub fps_text: &'a String,
    pub ui_renderer_state: &'a RendererState,
    pub startup_successful: &'a bool,
    pub project_path: &'a PathBuf,

    pub win_padding: Vec2<f32>,
    pub win_frame_height: f32,
    pub win_border_size: f32,

    pub keybindings: &'a mut Keybindings,

    // These probably shouldn't be pub. I just don't know how to initialize the struct otherwise.
    pub(crate) _clear_context_menu: bool,
    pub(crate) _request_context_menu: bool,
    pub(crate) _context_menu_requested: bool,
    pub(crate) _modal_dialog: Option<&'static str>,
}

pub trait WindowType {
    fn window_type_self(&self) -> std::any::TypeId;
}

pub trait Window: WindowType {
    fn show_window(&mut self, info: &mut EmulatorContext);

    fn is_open(&self) -> bool;

    fn name(&self) -> String;

    fn window_id(&self) -> usize {
        0
    }

    /// Returns the WindowType that is stored in the config. If it returns None it will not be stored in the config and won't automatically open on startup.
    fn stored_kind(&self) -> Option<WindowKind> {
        None
    }

    /// Displays the context menu. Returns false if the context menu is not open anymore.
    fn show_context_menu(&mut self, _info: &mut EmulatorContext) -> bool {
        false
    }

    /// Runs when an open context menu on this window is closed.
    fn context_menu_close(&mut self) {}

    /// Handles potential modal windows that can be opened from this window. Returns true if any of the modal windows are currently open, false otherwise
    fn handle_modal(&mut self, _info: &mut EmulatorContext) -> bool {
        false
    }
}

impl<T> WindowType for T
where
    T: Window + 'static,
{
    fn window_type_self(&self) -> std::any::TypeId {
        std::any::TypeId::of::<T>()
    }
}

pub trait Openable<T>: Window
where
    T: 'static,
{
    fn window_type() -> std::any::TypeId {
        std::any::TypeId::of::<T>()
    }

    fn window_name() -> &'static str;

    fn open(id: usize) -> Self;
}

impl EmulatorContext<'_> {
    pub fn update_instance_reports(&mut self) {
        *self.instance_reports =
            self.config.watched_ids.iter().map(|id| (*id, InstanceReport::new(self.game, *id))).collect();
    }

    pub fn keybind_pressed(&self, binding: Binding) -> bool {
        self.keybindings.keybind_pressed(binding, self.frame)
    }

    pub fn savestate_exists(&mut self, slot: usize) -> bool {
        slot < self.save_paths.len() && self.save_paths[slot].exists()
    }

    pub fn savestate_save(&mut self, slot: usize) -> bool {
        if slot >= self.save_paths.len() {
            false
        } else {
            let savestate_replay = Replay {
                start_time: self.replay.start_time,
                start_seed: self.replay.start_seed,
                startup_events: self.replay.startup_events.clone(),
                frames: self.replay.frames[..self.config.current_frame].to_vec(),
            };

            let state = SaveState::from(self.game, savestate_replay, self.renderer_state.clone(), *self.clean_state);
            let result = self.savestate_save_to_file(slot, &state);
            if slot == self.config.quicksave_slot {
                // The in-memory quicksave is replaced even if writing the file failed.
                let node_id = self.time_tree.add_savestate(result.then_some(slot), Cow::Borrowed(&state.replay));
                self.time_tree.set_quicksave_node(node_id);
                *self.savestate = state;
            } else if result {
                self.time_tree.add_savestate(Some(slot), Cow::Owned(state.into_replay()));
            }
            self.time_tree.prune();
            result
        }
    }

    pub fn seek_to_frame(&mut self, target: usize) {
        if !self.config.is_read_only || !*self.startup_successful || target == self.config.current_frame {
            return;
        }

        if target < self.config.current_frame {
            *self.run_until_frame = None;
            let Some(node_id) = self.time_tree.find_nearest_savestate(target) else {
                *self.err_string = Some("No matching savestate at or before the requested frame.".into());
                return;
            };
            // The quicksave in memory can differ from the file in the same slot.
            let state = if self.time_tree.quicksave_node == Some(node_id) {
                self.savestate.clone()
            } else {
                let slot = self.time_tree.savestate_nodes.iter().position(|&id| id == Some(node_id)).unwrap();
                let Some(state) = self.savestate_from_slot(slot) else {
                    self.err_string.get_or_insert_with(|| "Could not load the matching savestate.".into());
                    return;
                };
                state
            };
            self.savestate_load_from_state(state, node_id, false);
        }

        *self.run_until_frame = (target > self.config.current_frame).then_some(target);
    }

    pub fn savestate_load(&mut self, slot: usize, with_replay: bool) -> bool {
        *self.run_until_frame = None;
        let quicksave = slot == self.config.quicksave_slot;
        let node = if quicksave {
            self.time_tree.quicksave_node
        } else {
            self.time_tree.savestate_nodes.get(slot).copied().flatten()
        };
        let Some(node_id) = node else { return false };
        if !with_replay {
            let target_frame = self.time_tree.nodes[node_id].as_ref().unwrap().frame;
            self.time_tree.advance_branch_to(self.replay, self.config.current_frame, target_frame);
            if !self.time_tree.validate_savestate(node_id) {
                *self.err_string = Some("Savestate is not part of recording.\nPlease load a savestate that's part of the current recording or try again in Read/Write mode.".into());
                return false;
            }
        }

        let state = if quicksave {
            self.savestate.clone()
        } else {
            let Some(state) = self.savestate_from_slot(slot) else { return false };
            state
        };
        self.savestate_load_from_state(state, node_id, with_replay);
        true
    }

    pub fn savestate_set_quicksave_slot(&mut self, slot: usize) -> bool {
        let Some(node_id) = self.time_tree.savestate_nodes.get(slot).copied().flatten() else { return false };
        if let Some(state) = self.savestate_from_slot(slot) {
            *self.savestate = state;
            self.time_tree.set_quicksave_node(node_id);
            self.time_tree.prune();
            self.config.quicksave_slot = slot;
            self.config.save();
            true
        } else {
            false
        }
    }

    fn savestate_save_to_file(&mut self, slot: usize, state: &SaveState) -> bool {
        let path = &self.save_paths[slot];
        match state.save_to_file(&path, self.save_buffer) {
            Ok(()) => true,
            Err(err) => {
                if matches!(err, savestate::WriteError::IncompleteWrite(_)) {
                    self.time_tree.remove_savestate(slot);
                }
                *self.err_string = Some(match err {
                    savestate::WriteError::IOErr(err) | savestate::WriteError::IncompleteWrite(err) => {
                        format!("Failed to write savestate #{}: {}", slot, err)
                    },
                    savestate::WriteError::CompressErr(err) => {
                        format!("Failed to compress savestate #{}: {}", slot, err)
                    },
                    savestate::WriteError::SerializeErr(err) => {
                        format!("Failed to serialize savestate #{}: {}", slot, err)
                    },
                });
                false
            },
        }
    }

    fn savestate_from_slot(&mut self, slot: usize) -> Option<SaveState> {
        if slot < self.save_paths.len() {
            let path = &self.save_paths[slot];
            if !path.exists() {
                return None;
            }

            match SaveState::from_file(&path, self.save_buffer) {
                Ok(state) => Some(state),
                Err(err) => {
                    let filename = path.to_string_lossy();
                    *self.err_string = Some(match err {
                        savestate::ReadError::IOErr(err) => format!("Error reading {}:\n\n{}", filename, err),
                        savestate::ReadError::DecompressErr(err) => {
                            format!("Error decompressing {}:\n\n{}", filename, err)
                        },
                        savestate::ReadError::DeserializeErr(err) => {
                            format!("Error deserializing {}:\n\n{}", filename, err)
                        },
                    });
                    None
                },
            }
        } else {
            None
        }
    }

    fn savestate_load_from_state(&mut self, state: SaveState, node_id: usize, with_replay: bool) {
        *self.clean_state = state.clean_state;
        let (new_replay, new_renderer_state) = state.load_into(self.game);
        *self.renderer_state = new_renderer_state;

        for (i, state) in self.keyboard_state.iter_mut().enumerate() {
            *state = if self.game.input.keyboard_check_direct(i as u8) { KeyState::Held } else { KeyState::Neutral };
        }
        for (i, state) in self.mouse_state.iter_mut().enumerate() {
            *state = if self.game.input.mouse_check_button(i as i8 + 1) { KeyState::Held } else { KeyState::Neutral };
        }

        self.clear_context_menu();
        *self.new_rand = None;
        *self.new_mouse_pos = None;
        *self.err_string = None;
        *self.game_running = true;

        self.config.current_frame = new_replay.frame_count();

        if with_replay {
            *self.replay = new_replay;
            self.time_tree.set_branch_to_node(node_id);
        }
        self.config.rerecords += 1;
        self.config.save();

        self.update_instance_reports();
    }

    pub fn clear_context_menu(&mut self) {
        self._clear_context_menu = true;
    }

    pub fn context_menu_clear_requested(&self) -> bool {
        self._clear_context_menu
    }

    pub fn request_context_menu(&mut self) -> bool {
        if !self._clear_context_menu && !self._context_menu_requested {
            self._request_context_menu = true;
            // don't allow another context menu to be requested in the same frame
            self._context_menu_requested = true;
            true
        } else {
            false
        }
    }

    pub fn context_menu_requested(&self) -> bool {
        self._request_context_menu
    }

    pub fn reset_context_menu_state(&mut self, clear_context_menu: bool) {
        self._clear_context_menu = clear_context_menu;
        self._request_context_menu = false;
    }

    pub fn request_modal(&mut self, modal: &mut dyn Dialog) {
        modal.reset();
        self._modal_dialog = Some(modal.get_name());
    }
}
