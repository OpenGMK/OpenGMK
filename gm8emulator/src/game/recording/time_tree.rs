use crate::game::{
    replay::{Event, Frame, Replay},
    savestate::{Buffer, ReadError, SaveState},
};
use std::{borrow::Cow, io::ErrorKind, mem, path::PathBuf};

pub(super) struct TimeTreeNode {
    pub(super) frame: usize,
    data: NodeData,
}

impl TimeTreeNode {
    pub(super) fn parent(&self) -> Option<usize> {
        match self.data {
            NodeData::Root { .. } => None,
            NodeData::Segment { parent, .. } => Some(parent),
        }
    }
}

enum NodeData {
    Root {
        start_time: u128,
        start_seed: i32,
        startup_events: Vec<Event>,
    },
    Segment {
        parent: usize,
        // Inputs in [parent.frame, frame).
        frames: Vec<Frame>,
    },
}

#[derive(Default)]
pub(super) struct TimeTree {
    pub(super) nodes: Vec<Option<TimeTreeNode>>,
    pub(super) savestate_nodes: Vec<Option<usize>>,
    pub(super) quicksave_node: Option<usize>,
    current_replay_branch_edge: Option<usize>,
    pub(super) current_replay_branch_frame: usize,
    // The playhead can be past the last frame shared with a savestate.
    pub(super) snapshot_frame: usize,
}

// Construction
impl TimeTree {
    pub(super) fn from_savestates(
        paths: &[PathBuf],
        buffer: &mut Buffer,
        quicksave_replay: &Replay,
        cached_savestate_slot: Option<usize>,
    ) -> Self {
        let mut tree = Self { savestate_nodes: vec![None; paths.len()], ..Self::default() };
        for (slot, path) in paths.iter().enumerate() {
            if Some(slot) == cached_savestate_slot {
                continue;
            }
            let replay = match SaveState::from_file(path, buffer) {
                Ok(state) => state.into_replay(),
                Err(ReadError::IOErr(e)) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => {
                    eprintln!("Time Tree: failed to read {}: {:?}", path.display(), e);
                    continue;
                },
            };
            tree.savestate_nodes[slot] = Some(tree.insert_replay(Cow::Owned(replay)));
        }
        // Insert the borrowed snapshot last so only its unique suffix needs a copy.
        tree.quicksave_node = Some(tree.insert_replay(Cow::Borrowed(quicksave_replay)));
        if let Some(slot) = cached_savestate_slot {
            tree.savestate_nodes[slot] = tree.quicksave_node;
        }

        tree
    }

    fn insert_replay(&mut self, mut replay: Cow<'_, Replay>) -> usize {
        let frame_count = replay.frame_count();
        let (edge, matched_frames) = self.match_prefix(&replay, frame_count);
        let parent_id = match edge {
            Some(node_id) if matched_frames < self.nodes[node_id].as_ref().unwrap().frame => {
                self.split_edge(node_id, matched_frames)
            },
            Some(node_id) => node_id,
            None => {
                let startup_events = match &mut replay {
                    Cow::Owned(replay) => mem::take(&mut replay.startup_events),
                    Cow::Borrowed(replay) => replay.startup_events.clone(),
                };
                let data =
                    NodeData::Root { start_time: replay.start_time, start_seed: replay.start_seed, startup_events };
                self.add_node(TimeTreeNode { frame: 0, data })
            },
        };

        if matched_frames == frame_count {
            return parent_id;
        }
        let frames = match replay {
            Cow::Owned(replay) if matched_frames == 0 => replay.frames,
            Cow::Owned(mut replay) => replay.frames.split_off(matched_frames),
            Cow::Borrowed(replay) => replay.frames[matched_frames..].to_vec(),
        };
        self.add_node(TimeTreeNode { frame: frame_count, data: NodeData::Segment { parent: parent_id, frames } })
    }

    // Return the edge containing the end of the matched prefix, without splitting it.
    fn match_prefix(&self, replay: &Replay, frame_count: usize) -> (Option<usize>, usize) {
        let Some(mut parent_id) = self.find_root(replay) else { return (None, 0) };
        let inputs = &replay.frames[..frame_count];
        let mut matched_frames = 0;
        while let Some(first_frame) = inputs.get(matched_frames) {
            let Some((child_id, frames)) = self.find_matching_child(parent_id, first_frame) else { break };
            // The first frame already matched when selecting the child.
            matched_frames += 1;
            for frame in &frames[1..] {
                if inputs.get(matched_frames) != Some(frame) {
                    return (Some(child_id), matched_frames);
                }
                matched_frames += 1;
            }
            parent_id = child_id;
        }
        (Some(parent_id), matched_frames)
    }

    fn find_root(&self, replay: &Replay) -> Option<usize> {
        for (node_id, node) in self.nodes.iter().enumerate() {
            let Some(node) = node else { continue };
            let NodeData::Root { start_time, start_seed, startup_events } = &node.data else { continue };
            if *start_time == replay.start_time
                && *start_seed == replay.start_seed
                && *startup_events == replay.startup_events
            {
                return Some(node_id);
            }
        }
        None
    }
}

// Current replay
impl TimeTree {
    pub(super) fn set_branch_to_quicksave(&mut self) {
        self.set_branch_to_node(self.quicksave_node.unwrap());
        self.snapshot_frame = self.current_replay_branch_frame;
    }

    pub(super) fn match_current_replay(&mut self, replay: &Replay, current_frame: usize) {
        (self.current_replay_branch_edge, self.current_replay_branch_frame) = self.match_prefix(replay, current_frame);
        self.snapshot_frame = current_frame;
    }

    pub(super) fn set_branch_to_node(&mut self, node_id: usize) {
        self.current_replay_branch_edge = Some(node_id);
        self.current_replay_branch_frame = self.nodes[node_id].as_ref().unwrap().frame;
    }

    pub(super) fn current_replay_edge_at(&self, frame: usize) -> Option<usize> {
        let mut edge = self.current_replay_branch_edge?;
        while let Some(parent) = self.nodes[edge].as_ref().unwrap().parent() {
            if self.nodes[parent].as_ref().unwrap().frame < frame {
                break;
            }
            edge = parent;
        }
        Some(edge)
    }
}

// Node operations
impl TimeTree {
    fn find_matching_child(&self, parent_id: usize, first_frame: &Frame) -> Option<(usize, &[Frame])> {
        self.nodes.iter().enumerate().find_map(|(node_id, node)| {
            let NodeData::Segment { parent, frames } = &node.as_ref()?.data else { return None };
            (*parent == parent_id && frames.first() == Some(first_frame)).then_some((node_id, frames.as_slice()))
        })
    }

    fn add_node(&mut self, node: TimeTreeNode) -> usize {
        if let Some(node_id) = self.nodes.iter().position(Option::is_none) {
            self.nodes[node_id] = Some(node);
            node_id
        } else {
            self.nodes.push(Some(node));
            self.nodes.len() - 1
        }
    }

    // Keep the old endpoint ID so slots that already point to it stay valid.
    fn split_edge(&mut self, child_id: usize, split_frame: usize) -> usize {
        let node = self.nodes[child_id].as_mut().unwrap();
        let NodeData::Segment { parent, frames } = &mut node.data else { unreachable!() };
        let end_frame = node.frame;
        let start_frame = end_frame - frames.len();
        let mut prefix = mem::take(frames);
        let suffix = prefix.split_off(split_frame - start_frame);
        prefix.shrink_to_fit();
        let data = NodeData::Segment { parent: *parent, frames: prefix };
        let new_node_id = self.add_node(TimeTreeNode { frame: split_frame, data });
        self.nodes[child_id] =
            Some(TimeTreeNode { frame: end_frame, data: NodeData::Segment { parent: new_node_id, frames: suffix } });
        new_node_id
    }
}
