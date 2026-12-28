use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::recipes::RecipeIngredientTypes;
use lodatium_inventory::crafting::recipe_provider::RecipeProvider;
use lodatium_inventory::player::player_inventory::PlayerInventory;
use lodatium_protocol::codec::recipe::OwnedRecipeIngredient;

#[derive(Clone, Copy)]
pub enum GenericIngredient<'a> {
    Vanilla(&'a RecipeIngredientTypes),
    Dynamic(&'a OwnedRecipeIngredient),
}

impl GenericIngredient<'_> {
    #[must_use]
    pub fn match_item(&self, item: &Item) -> bool {
        match self {
            Self::Vanilla(v) => v.match_item(item),
            Self::Dynamic(d) => d.match_item(item),
        }
    }
}

pub fn take_n_ingredient(
    inventory: &PlayerInventory,
    ingredient: &GenericIngredient<'_>,
    count: u8,
) -> ItemStack {
    let mut taken = 0u8;
    let mut result: Option<ItemStack> = None;

    let mut main_inventory = inventory
        .main_inventory
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for stack in main_inventory.iter_mut() {
        if !stack.is_empty() && ingredient.match_item(stack.item) {
            if let Some(existing) = &result
                && !existing.are_items_and_components_equal(stack)
            {
                continue;
            }
            let max_stack = result
                .as_ref()
                .map_or_else(|| stack.get_max_stack_size(), ItemStack::get_max_stack_size);
            let target_count = count.min(max_stack);
            if taken >= target_count {
                break;
            }
            let to_take = (target_count - taken).min(stack.item_count);
            let sub_stack = stack.split(to_take);
            taken += sub_stack.item_count;

            match &mut result {
                None => result = Some(sub_stack),
                Some(r) => r.item_count += sub_stack.item_count,
            }

            if taken >= target_count {
                break;
            }
        }
    }
    result.unwrap_or_else(|| ItemStack::EMPTY.clone())
}

pub fn compute_biggest_craftable(
    ingredients: &[GenericIngredient<'_>],
    inventory: &PlayerInventory,
) -> u8 {
    let mut available: Vec<(&'static Item, u8, u32)> = Vec::new();
    let main_inventory = inventory
        .main_inventory
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for stack in main_inventory.iter() {
        if !stack.is_empty() {
            let max_stack = stack.get_max_stack_size();
            if let Some(e) = available
                .iter_mut()
                .find(|(i, ms, _)| i.id == stack.item.id && *ms == max_stack)
            {
                e.2 += u32::from(stack.item_count);
            } else {
                available.push((stack.item, max_stack, u32::from(stack.item_count)));
            }
        }
    }

    'outer: for amount in (1u32..=64).rev() {
        let mut budget = available.clone();
        for ing in ingredients {
            let Some(idx) = budget.iter().position(|(item, max_stack, count)| {
                *count >= amount && u32::from(*max_stack) >= amount && ing.match_item(item)
            }) else {
                continue 'outer;
            };
            budget[idx].2 -= amount;
        }
        return amount as u8;
    }
    0
}

/// Returns every displayable recipe ID in the exact order used by `CRecipeBookAdd`.
#[must_use]
pub(crate) fn all_displayable_recipe_ids(server: &crate::server::Server) -> Vec<String> {
    use crate::server::recipe::DynamicRecipe;
    use lodatium_data::recipes::{
        CookingRecipeType, CraftingRecipeTypes, RECIPES_COOKING, RECIPES_CRAFTING,
        RECIPES_CRAFTING_IDS,
    };

    let mut ids = Vec::new();
    for (recipe, id) in RECIPES_CRAFTING.iter().zip(RECIPES_CRAFTING_IDS.iter()) {
        if !server.recipe_manager.is_vanilla_recipe_suppressed(id)
            && !matches!(
                recipe,
                CraftingRecipeTypes::CraftingSpecial(_)
                    | CraftingRecipeTypes::CraftingDecoratedPot { .. }
            )
        {
            ids.push(crate::entity::player::recipe_book::normalize_recipe_id(id));
        }
    }
    for recipe in RECIPES_COOKING {
        let id = match recipe {
            CookingRecipeType::Smelting(c)
            | CookingRecipeType::Blasting(c)
            | CookingRecipeType::Smoking(c)
            | CookingRecipeType::CampfireCooking(c) => c.recipe_id,
        };
        if !server.recipe_manager.is_vanilla_recipe_suppressed(id) {
            ids.push(crate::entity::player::recipe_book::normalize_recipe_id(id));
        }
    }
    for recipe in server.recipe_manager.get_dynamic_recipes() {
        if matches!(
            recipe,
            DynamicRecipe::Crafting(_) | DynamicRecipe::Cooking(_)
        ) && let Some(id) = recipe.recipe_id()
        {
            ids.push(crate::entity::player::recipe_book::normalize_recipe_id(id));
        }
    }
    ids
}

/// Resolves a client recipe book `display_id` to its normalized recipe ID.
#[must_use]
pub(crate) fn recipe_id_for_display_id(
    server: &crate::server::Server,
    target_id: usize,
) -> Option<String> {
    use crate::server::recipe::DynamicRecipe;
    use lodatium_data::recipes::{
        CookingRecipeType, CraftingRecipeTypes, RECIPES_COOKING, RECIPES_CRAFTING,
        RECIPES_CRAFTING_IDS,
    };

    let mut index = 0usize;
    for (recipe, id) in RECIPES_CRAFTING.iter().zip(RECIPES_CRAFTING_IDS.iter()) {
        if !server.recipe_manager.is_vanilla_recipe_suppressed(id)
            && !matches!(
                recipe,
                CraftingRecipeTypes::CraftingSpecial(_)
                    | CraftingRecipeTypes::CraftingDecoratedPot { .. }
            )
        {
            if index == target_id {
                return Some(crate::entity::player::recipe_book::normalize_recipe_id(id));
            }
            index += 1;
        }
    }
    for recipe in RECIPES_COOKING {
        let id = match recipe {
            CookingRecipeType::Smelting(c)
            | CookingRecipeType::Blasting(c)
            | CookingRecipeType::Smoking(c)
            | CookingRecipeType::CampfireCooking(c) => c.recipe_id,
        };
        if !server.recipe_manager.is_vanilla_recipe_suppressed(id) {
            if index == target_id {
                return Some(crate::entity::player::recipe_book::normalize_recipe_id(id));
            }
            index += 1;
        }
    }
    for recipe in server.recipe_manager.get_dynamic_recipes() {
        if matches!(
            recipe,
            DynamicRecipe::Crafting(_) | DynamicRecipe::Cooking(_)
        ) {
            if index == target_id {
                return recipe
                    .recipe_id()
                    .map(crate::entity::player::recipe_book::normalize_recipe_id);
            }
            index += 1;
        }
    }
    None
}

/// Resolves a normalized or bare recipe ID to its client recipe book `display_id`.
#[must_use]
pub(crate) fn display_id_for_recipe_id(
    server: &crate::server::Server,
    target_id: &str,
) -> Option<usize> {
    use crate::entity::player::recipe_book::normalize_recipe_id;
    use crate::server::recipe::DynamicRecipe;
    use lodatium_data::recipes::{
        CookingRecipeType, CraftingRecipeTypes, RECIPES_COOKING, RECIPES_CRAFTING,
        RECIPES_CRAFTING_IDS,
    };

    let target = normalize_recipe_id(target_id);
    let mut index = 0usize;
    for (recipe, id) in RECIPES_CRAFTING.iter().zip(RECIPES_CRAFTING_IDS.iter()) {
        if !server.recipe_manager.is_vanilla_recipe_suppressed(id)
            && !matches!(
                recipe,
                CraftingRecipeTypes::CraftingSpecial(_)
                    | CraftingRecipeTypes::CraftingDecoratedPot { .. }
            )
        {
            if normalize_recipe_id(id) == target {
                return Some(index);
            }
            index += 1;
        }
    }
    for recipe in RECIPES_COOKING {
        let id = match recipe {
            CookingRecipeType::Smelting(c)
            | CookingRecipeType::Blasting(c)
            | CookingRecipeType::Smoking(c)
            | CookingRecipeType::CampfireCooking(c) => c.recipe_id,
        };
        if !server.recipe_manager.is_vanilla_recipe_suppressed(id) {
            if normalize_recipe_id(id) == target {
                return Some(index);
            }
            index += 1;
        }
    }
    for recipe in server.recipe_manager.get_dynamic_recipes() {
        if matches!(
            recipe,
            DynamicRecipe::Crafting(_) | DynamicRecipe::Cooking(_)
        ) {
            if recipe
                .recipe_id()
                .is_some_and(|id| normalize_recipe_id(id) == target)
            {
                return Some(index);
            }
            index += 1;
        }
    }
    None
}
