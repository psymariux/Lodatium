use std::cmp::PartialEq;

use crate::data::advancement_data::{DynamicAdvancementNode, DynamicAdvancementTree};
use crate::data::datapack::advancement_loader::DynamicAdvancement;
use crate::entity::player::advancement::PlayerAdvancement;

static VISIBILITY_DEPTH: usize = 3;

fn evaluate_visibility_rule(advancement: &DynamicAdvancement, is_done: bool) -> VisibilityRule {
    advancement
        .display
        .as_ref()
        .map_or(VisibilityRule::Hide, |display| {
            if is_done {
                VisibilityRule::Show
            } else if display.hidden {
                VisibilityRule::Hide
            } else {
                VisibilityRule::NoChange
            }
        })
}

fn evaluate_visibility_for_unfinished_node(ascendants: &[VisibilityRule]) -> bool {
    let start = ascendants.len().saturating_sub(VISIBILITY_DEPTH);
    for visibility in ascendants[start..].iter().rev() {
        if *visibility == VisibilityRule::Show {
            return true;
        }
        if *visibility == VisibilityRule::Hide {
            return false;
        }
    }
    false
}

pub fn evaluate_visibility_with_rules(
    tree: &DynamicAdvancementTree,
    node_idx: usize,
    player_advancement: &mut PlayerAdvancement,
    ascendants: &mut Vec<VisibilityRule>,
    is_done_test: &mut impl FnMut(&mut PlayerAdvancement, &DynamicAdvancementNode) -> bool,
    output: &mut impl FnMut(&mut PlayerAdvancement, &DynamicAdvancementNode, bool),
) -> bool {
    let node = &tree.nodes_vector[node_idx];
    let is_self_done = is_done_test(player_advancement, node);
    let descendant_visibility = evaluate_visibility_rule(&node.value, is_self_done);
    let mut is_self_or_descendant_done = is_self_done;
    ascendants.push(descendant_visibility);

    for &child in &node.children {
        is_self_or_descendant_done |= evaluate_visibility_with_rules(
            tree,
            child,
            player_advancement,
            ascendants,
            is_done_test,
            output,
        );
    }

    let visibility =
        is_self_or_descendant_done || evaluate_visibility_for_unfinished_node(ascendants);
    ascendants.pop();
    output(player_advancement, node, visibility);
    is_self_or_descendant_done
}

pub fn evaluate_visibility(
    tree: &DynamicAdvancementTree,
    node_idx: usize,
    player_advancement: &mut PlayerAdvancement,
    is_done: &mut impl FnMut(&mut PlayerAdvancement, &DynamicAdvancementNode) -> bool,
    output: &mut impl FnMut(&mut PlayerAdvancement, &DynamicAdvancementNode, bool),
) -> bool {
    let root_idx = tree.root_idx_of(node_idx);
    let mut visibility_stack: Vec<VisibilityRule> = Vec::new();
    evaluate_visibility_with_rules(
        tree,
        root_idx,
        player_advancement,
        &mut visibility_stack,
        is_done,
        output,
    )
}

#[derive(PartialEq, Eq, Copy, Clone)]
pub enum VisibilityRule {
    Show,
    Hide,
    NoChange,
}
