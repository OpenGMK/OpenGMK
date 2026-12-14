use super::{
    time_tree::TimeTree,
    window::{EmulatorContext, Openable, Window},
};
use imgui::{Condition, DrawListMut, StyleColor, Ui};
use std::fmt::Write;

const CURRENT_COLOR: [f32; 4] = [0.28, 0.88, 0.90, 1.0];
const OUTLINE_GAP: f32 = 3.0;

pub struct TimeTreeWindow {
    is_open: bool,
}

impl Openable<Self> for TimeTreeWindow {
    fn window_name() -> &'static str {
        "Time Tree"
    }

    fn open(_id: usize) -> Self {
        Self { is_open: true }
    }
}

impl Window for TimeTreeWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        Some(super::WindowKind::TimeTree)
    }

    fn name(&self) -> String {
        Self::window_name().to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        let ui = info.frame;
        ui.window(Self::window_name()).opened(&mut self.is_open).size([380.0, 300.0], Condition::FirstUseEver).build(
            || {
                if ui.button("Rebuild") {
                    // Release the old frame cache before reading all slots again.
                    *info.time_tree = TimeTree::default();
                    *info.time_tree =
                        TimeTree::from_savestates(info.save_paths, info.save_buffer, &info.savestate.replay, None);
                    info.time_tree.match_current_replay(info.replay, info.config.current_frame);
                }
                ui.child_window("##time_tree_graph")
                    .horizontal_scrollbar(true)
                    .build(|| draw_tree(ui, info.time_tree, info.config.current_frame));
            },
        );
    }

    fn is_open(&self) -> bool {
        self.is_open
    }
}

#[derive(Default)]
struct NodeView {
    frame: usize,
    parent: Option<usize>,
    children: Vec<usize>,
    slots: String,
    column: usize,
    center: [f32; 2],
    half_size: [f32; 2],
    on_current_path: bool,
}

// Keep the original node IDs. Only the view needs extra nodes for the playhead and its fork.
fn build_views(tree: &TimeTree, current_frame: usize) -> (Vec<Option<NodeView>>, usize) {
    let mut views: Vec<_> = tree
        .nodes
        .iter()
        .map(|slot| {
            slot.as_ref().map(|node| NodeView { frame: node.frame, parent: node.parent(), ..NodeView::default() })
        })
        .collect();
    for id in 0..views.len() {
        if let Some(parent) = views[id].as_ref().and_then(|view| view.parent) {
            views[parent].as_mut().unwrap().children.push(id);
        }
    }
    for (slot, &node_id) in tree.savestate_nodes.iter().enumerate() {
        let Some(id) = node_id else { continue };
        let slots = &mut views[id].as_mut().unwrap().slots;
        if !slots.is_empty() {
            slots.push(',');
        }
        write!(slots, "{}", slot + 1).unwrap();
    }

    let shared_frame = tree.current_replay_branch_frame.min(current_frame);
    let shared_id = match tree.current_replay_edge_at(shared_frame) {
        Some(id) if views[id].as_ref().unwrap().frame == shared_frame => id,
        Some(id) => {
            let new_id = views.len();
            let parent = views[id].as_mut().unwrap().parent.replace(new_id);
            // Replace the child in place to preserve the left-to-right order of the branches.
            let children = &mut views[parent.unwrap()].as_mut().unwrap().children;
            *children.iter_mut().find(|child| **child == id).unwrap() = new_id;
            views.push(Some(NodeView { frame: shared_frame, parent, children: vec![id], ..NodeView::default() }));
            new_id
        },
        None => {
            views.push(Some(NodeView::default()));
            views.len() - 1
        },
    };
    let current_id = if shared_frame < current_frame {
        let id = views.len();
        views[shared_id].as_mut().unwrap().children.push(id);
        views.push(Some(NodeView { frame: current_frame, parent: Some(shared_id), ..NodeView::default() }));
        id
    } else {
        shared_id
    };

    let mut current = Some(current_id);
    while let Some(id) = current {
        let view = views[id].as_mut().unwrap();
        view.on_current_path = true;
        current = view.parent;
    }
    (views, current_id)
}

// The first child continues the parent's column. Each further subtree starts a new column.
fn place_branch(views: &mut [Option<NodeView>], id: usize, column: &mut usize) {
    let view = views[id].as_mut().unwrap();
    view.column = *column;
    for index in 0..view.children.len() {
        if index > 0 {
            *column += 1;
        }
        let child = views[id].as_ref().unwrap().children[index];
        place_branch(views, child, column);
    }
}

fn draw_tree(ui: &Ui, tree: &TimeTree, current_frame: usize) {
    let (mut views, current_id) = build_views(tree, current_frame);
    let mut columns = 0;
    for id in 0..views.len() {
        if views[id].as_ref().is_some_and(|view| view.parent.is_none()) {
            place_branch(&mut views, id, &mut columns);
            columns += 1;
        }
    }

    let font = ui.current_font_size();
    let mut frames: Vec<_> = views.iter().flatten().map(|view| view.frame).collect();
    frames.sort_unstable();
    frames.dedup();
    let mut widths = vec![0.0_f32; columns];
    for (id, slot) in views.iter_mut().enumerate() {
        let Some(view) = slot else { continue };
        let outer = if id == current_id { OUTLINE_GAP } else { 0.0 };
        view.half_size = if view.slots.is_empty() {
            [font * 0.35 + outer; 2]
        } else {
            [(ui.calc_text_size(&view.slots)[0] * 0.5 + font * 0.55).max(font) + outer, font * 0.85 + outer]
        };
        widths[view.column] = widths[view.column].max(2.0 * view.half_size[0]);
    }

    let [left, top] = ui.cursor_screen_pos();
    let draw = ui.get_window_draw_list();
    let muted = ui.style_color(StyleColor::TextDisabled);
    let accent = ui.style_color(StyleColor::CheckMark);
    let labels: Vec<_> = frames.iter().map(|frame| frame.to_string()).collect();
    let label_width = labels.iter().map(|s| ui.calc_text_size(s)[0]).fold(0.0, f32::max);
    let row_height = 3.5 * font;
    let row_y = |row: usize| top + (row as f32 + 0.5) * row_height;
    for (row, label) in labels.iter().enumerate() {
        let color = if frames[row] == current_frame { CURRENT_COLOR } else { muted };
        let x = left + label_width - ui.calc_text_size(label)[0];
        draw.add_text([x, row_y(row) - font * 0.5], color, label);
    }
    let mut x = left + label_width + font * 1.5;
    let mut column_x = Vec::new();
    for width in widths {
        column_x.push(x + width * 0.5);
        x += width + font;
    }
    for view in views.iter_mut().flatten() {
        view.center = [column_x[view.column], row_y(frames.binary_search(&view.frame).unwrap())];
    }

    // Draw the active path last so shared horizontal segments keep their highlight.
    for active in [false, true] {
        let color = if active { accent } else { muted };
        for view in views.iter().flatten().filter(|view| view.on_current_path == active) {
            if let Some(parent) = view.parent {
                draw_edge(&draw, views[parent].as_ref().unwrap(), view, color);
            }
        }
    }
    for (id, slot) in views.iter().enumerate() {
        let Some(view) = slot else { continue };
        draw_node(ui, &draw, view, id == current_id, tree.quicksave_node == Some(id));
    }
    ui.dummy([x - left, frames.len() as f32 * row_height]);
}

fn draw_node(ui: &Ui, draw: &DrawListMut<'_>, view: &NodeView, is_current: bool, is_quicksave: bool) {
    let [x, y] = view.center;
    let [w, h] = view.half_size;
    let text = ui.style_color(StyleColor::Text);
    let color = if is_current {
        CURRENT_COLOR
    } else if view.on_current_path {
        ui.style_color(StyleColor::CheckMark)
    } else {
        text
    };
    if is_quicksave {
        draw.add_rect([x - w, y - h], [x + w, y + h], [0.1, 0.4, 0.2, 0.7]).filled(true).build();
    }
    let insets = if is_current { &[0.0, OUTLINE_GAP][..] } else { &[0.0][..] };
    for inset in insets {
        if view.slots.is_empty() {
            draw.add_circle([x, y], w - inset, color)
                .num_segments(32)
                .thickness(1.5)
                .filled(view.on_current_path && !is_current)
                .build();
        } else {
            draw.add_rect([x - w + inset, y - h + inset], [x + w - inset, y + h - inset], color).build();
        }
    }
    if !view.slots.is_empty() {
        let [tw, th] = ui.calc_text_size(&view.slots);
        draw.add_text([x - tw * 0.5, y - th * 0.5], text, &view.slots);
    }
}

fn draw_edge(draw: &DrawListMut<'_>, parent: &NodeView, child: &NodeView, color: [f32; 4]) {
    let [x, y] = parent.center;
    let [cx, cy] = child.center;
    if parent.column == child.column {
        draw.add_line([x, y + parent.half_size[1]], [cx, cy - child.half_size[1]], color).thickness(1.5).build();
    } else {
        draw.add_line([x + parent.half_size[0], y], [cx, y], color).thickness(1.5).build();
        draw.add_line([cx, y], [cx, cy - child.half_size[1]], color).thickness(1.5).build();
    }
}
