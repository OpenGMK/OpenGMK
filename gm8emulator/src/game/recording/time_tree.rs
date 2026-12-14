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

    fn insert_replay(&mut self, replay: Cow<'_, Replay>) -> usize {
        let (edge, matched_frames) = self.match_prefix(&replay, replay.frame_count());
        self.insert_suffix(replay, edge, matched_frames)
    }

    fn insert_suffix(&mut self, mut replay: Cow<'_, Replay>, edge: Option<usize>, matched_frames: usize) -> usize {
        let frame_count = replay.frame_count();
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

    // An edit invalidates the matched prefix starting at the first changed input.
    pub(super) fn rewind_branch(&mut self, frame: usize) {
        if frame < self.current_replay_branch_frame {
            self.current_replay_branch_edge = self.current_replay_edge_at(frame);
            self.current_replay_branch_frame = frame;
        }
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

    // Use the pre-step input index and the completed frame, including its events.
    pub(super) fn advance_branch(&mut self, frame_index: usize, frame: &Frame) {
        if frame_index != self.current_replay_branch_frame {
            return;
        }
        let Some(edge) = self.current_replay_branch_edge else { return };
        let node = self.nodes[edge].as_ref().unwrap();
        if frame_index == node.frame {
            let Some((child, _)) = self.find_matching_child(edge, frame) else { return };
            self.current_replay_branch_edge = Some(child);
        } else {
            let NodeData::Segment { frames, .. } = &node.data else { unreachable!() };
            let start_frame = node.frame - frames.len();
            if frames[frame_index - start_frame] != *frame {
                return;
            }
        }
        self.current_replay_branch_frame += 1;
    }

    pub(super) fn advance_branch_to(&mut self, replay: &Replay, current_frame: usize, target_frame: usize) {
        if self.current_replay_branch_frame < current_frame {
            return;
        }
        for index in self.current_replay_branch_frame..target_frame.min(replay.frame_count()) {
            self.advance_branch(index, &replay.frames[index]);
            if self.current_replay_branch_frame == index {
                break;
            }
        }
    }
}

// Savestate management
impl TimeTree {
    // The snapshot ends at the playhead. A memory-only quicksave has no disk slot.
    pub(super) fn add_savestate(&mut self, slot: Option<usize>, replay: Cow<'_, Replay>) -> usize {
        let frame = replay.frame_count();
        let matched = frame.min(self.current_replay_branch_frame);
        let edge = self.current_replay_edge_at(matched);
        let node_id = self.insert_suffix(replay, edge, matched);
        if frame >= self.current_replay_branch_frame {
            self.set_branch_to_node(node_id);
        }
        if let Some(slot) = slot {
            self.savestate_nodes[slot] = Some(node_id);
        }
        node_id
    }

    // Only for deletion. Saving to an occupied slot replaces its node directly.
    pub(super) fn remove_savestate(&mut self, slot: usize) {
        self.savestate_nodes[slot] = None;
    }

    pub(super) fn set_quicksave_node(&mut self, node_id: usize) {
        self.quicksave_node = Some(node_id);
    }

    // Prune only after all slot and quicksave changes so an overwrite can reuse the old path.
    pub(super) fn prune(&mut self) {
        let mut candidates = Vec::new();
        for (id, node) in self.nodes.iter().enumerate() {
            let Some(node) = node else { continue };
            if self.quicksave_node != Some(id) && !self.savestate_nodes.contains(&Some(id)) {
                candidates.push((node.frame, id));
            }
        }
        // Children always have a later frame than their parent, regardless of ID reuse.
        candidates.sort_unstable();
        for (_, id) in candidates.into_iter().rev() {
            let parent = self.nodes[id].as_ref().unwrap().parent();
            let mut children = self
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(child, node)| (node.as_ref()?.parent() == Some(id)).then_some(child));
            match (children.next(), children.next()) {
                (None, _) => {
                    self.nodes[id] = None;
                    if self.current_replay_branch_edge == Some(id) {
                        self.current_replay_branch_edge = parent;
                        self.current_replay_branch_frame = parent.map_or(0, |p| self.nodes[p].as_ref().unwrap().frame);
                    }
                },
                (Some(child), None) if parent.is_some() => {
                    self.merge_edges(id, child);
                    if self.current_replay_branch_edge == Some(id) {
                        self.current_replay_branch_edge = Some(child);
                    }
                },
                _ => (),
            }
        }
    }
}

// Savestate queries
impl TimeTree {
    pub(super) fn validate_savestate(&self, node_id: usize) -> bool {
        let Some(node) = self.nodes.get(node_id).and_then(Option::as_ref) else { return false };
        self.find_nearest_savestate(node.frame) == Some(node_id)
    }

    // Return a node ID so a memory-only quicksave is eligible too.
    pub(super) fn find_nearest_savestate(&self, target_frame: usize) -> Option<usize> {
        let limit = target_frame.min(self.current_replay_branch_frame);
        let mut id = self.current_replay_branch_edge?;
        loop {
            let node = self.nodes[id].as_ref().unwrap();
            if node.frame <= limit && (self.quicksave_node == Some(id) || self.savestate_nodes.contains(&Some(id))) {
                return Some(id);
            }
            id = node.parent()?;
        }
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

    // Keep the child's ID and move both frame segments into its incoming edge.
    fn merge_edges(&mut self, id: usize, child: usize) {
        let NodeData::Segment { parent, mut frames } = self.nodes[id].take().unwrap().data else { unreachable!() };
        let child = self.nodes[child].as_mut().unwrap();
        let NodeData::Segment { frames: suffix, .. } = &mut child.data else { unreachable!() };
        frames.append(suffix);
        child.data = NodeData::Segment { parent, frames };
    }
}
