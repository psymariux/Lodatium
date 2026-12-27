use std::collections::HashSet;
use std::sync::Arc;

use arc_swap::ArcSwap;
use indexmap::IndexMap;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::recipes::{
    CookingRecipeKind, CookingRecipeType, RECIPES_COOKING, RECIPES_CRAFTING_IDS,
    RECIPES_SMITHING_TRANSFORM_IDS, RECIPES_SMITHING_TRIM_IDS, RECIPES_STONECUTTING_IDS,
};
use lodatium_inventory::crafting::recipe_provider::RecipeProvider;
pub use lodatium_protocol::codec::recipe::DynamicRecipe;
use lodatium_protocol::codec::recipe::{
    OwnedCookingRecipeType, set_runtime_cooking_recipes, set_vanilla_recipe_filter,
};

use crate::data::datapack::pack_resources::{VanillaResourceFilter, normalize_resource_id};

/// Unified resolved cooking recipe (from either a datapack or active vanilla table).
#[derive(Clone)]
pub struct ResolvedCookingRecipe {
    pub recipe_id: String,
    pub result_stack: ItemStack,
    pub cooking_time: i32,
    pub experience: f32,
}

/// Immutable snapshot of active recipes, atomically swapped on reload.
#[derive(Clone, Debug, Default)]
pub struct RecipeSnapshot {
    pub dynamic_recipes: Vec<DynamicRecipe>,
    pub vanilla_disabled: bool,
    pub suppressed_vanilla_ids: HashSet<String>,
}

impl RecipeSnapshot {
    #[must_use]
    pub fn from_datapack_load(
        raw_recipes: Vec<DynamicRecipe>,
        vanilla_filter: &VanillaResourceFilter,
    ) -> Self {
        // Deduplicate by recipe_id: later packs override earlier packs while preserving priority order.
        let mut by_id: IndexMap<String, DynamicRecipe> = IndexMap::with_capacity(raw_recipes.len());
        let mut anonymous: Vec<DynamicRecipe> = Vec::new();
        for recipe in raw_recipes {
            if let Some(id) = recipe.recipe_id() {
                let norm = normalize_resource_id(id);
                by_id.insert(norm, recipe);
            } else {
                anonymous.push(recipe);
            }
        }

        let mut suppressed_vanilla_ids = HashSet::new();
        // Any dynamic recipe with a vanilla ID overrides that built-in vanilla recipe.
        for id in by_id.keys() {
            suppressed_vanilla_ids.insert(id.clone());
            if let Some(short) = id.strip_prefix("minecraft:") {
                suppressed_vanilla_ids.insert(short.to_owned());
            }
        }

        // Also record vanilla recipes suppressed by pack `filter.block` rules.
        if !vanilla_filter.vanilla_disabled && !vanilla_filter.patterns_after_vanilla.is_empty() {
            let all_vanilla_ids = RECIPES_CRAFTING_IDS
                .iter()
                .copied()
                .chain(RECIPES_STONECUTTING_IDS.iter().copied())
                .chain(RECIPES_SMITHING_TRANSFORM_IDS.iter().copied())
                .chain(RECIPES_SMITHING_TRIM_IDS.iter().copied())
                .chain(RECIPES_COOKING.iter().map(|r| match r {
                    CookingRecipeType::Smelting(c)
                    | CookingRecipeType::Blasting(c)
                    | CookingRecipeType::Smoking(c)
                    | CookingRecipeType::CampfireCooking(c) => c.recipe_id,
                }));
            for vanilla_id in all_vanilla_ids {
                let norm = normalize_resource_id(vanilla_id);
                if vanilla_filter.is_vanilla_entry_suppressed("recipe", &norm) {
                    suppressed_vanilla_ids.insert(norm);
                    suppressed_vanilla_ids.insert(vanilla_id.to_owned());
                }
            }
        }

        let mut dynamic_recipes: Vec<DynamicRecipe> = by_id.into_values().collect();
        dynamic_recipes.extend(anonymous);

        Self {
            dynamic_recipes,
            vanilla_disabled: vanilla_filter.vanilla_disabled,
            suppressed_vanilla_ids,
        }
    }

    #[must_use]
    pub fn is_vanilla_suppressed(&self, recipe_id: &str) -> bool {
        if self.vanilla_disabled {
            return true;
        }
        if self.suppressed_vanilla_ids.is_empty() {
            return false;
        }
        if self.suppressed_vanilla_ids.contains(recipe_id) {
            return true;
        }
        let norm = normalize_resource_id(recipe_id);
        self.suppressed_vanilla_ids.contains(&norm)
    }
}

pub struct RecipeManager {
    snapshot: ArcSwap<RecipeSnapshot>,
}

impl Default for RecipeManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RecipeManager {
    #[must_use]
    pub fn new() -> Self {
        Self {
            snapshot: ArcSwap::from_pointee(RecipeSnapshot::default()),
        }
    }

    pub fn add_recipe(&self, recipe: DynamicRecipe) {
        self.add_recipes(std::iter::once(recipe));
    }

    pub fn add_recipes(&self, new_recipes: impl IntoIterator<Item = DynamicRecipe>) {
        let mut next = (**self.snapshot.load()).clone();
        let mut by_id: IndexMap<String, DynamicRecipe> = IndexMap::new();
        let mut anonymous = Vec::new();
        for r in next.dynamic_recipes.drain(..).chain(new_recipes) {
            if let Some(id) = r.recipe_id() {
                let norm = normalize_resource_id(id);
                next.suppressed_vanilla_ids.insert(norm.clone());
                if let Some(short) = norm.strip_prefix("minecraft:") {
                    next.suppressed_vanilla_ids.insert(short.to_owned());
                }
                by_id.insert(norm, r);
            } else {
                anonymous.push(r);
            }
        }
        next.dynamic_recipes = by_id.into_values().collect();
        next.dynamic_recipes.extend(anonymous);
        self.apply_snapshot(Arc::new(next));
    }

    pub fn set_recipes(&self, new_recipes: Vec<DynamicRecipe>) {
        let snapshot =
            RecipeSnapshot::from_datapack_load(new_recipes, &VanillaResourceFilter::default());
        self.apply_snapshot(Arc::new(snapshot));
    }

    pub fn set_recipes_with_filter(
        &self,
        new_recipes: Vec<DynamicRecipe>,
        vanilla_filter: &VanillaResourceFilter,
    ) {
        let snapshot = RecipeSnapshot::from_datapack_load(new_recipes, vanilla_filter);
        self.apply_snapshot(Arc::new(snapshot));
    }

    pub fn apply_snapshot(&self, snapshot: Arc<RecipeSnapshot>) {
        let dynamic_cooking: Vec<OwnedCookingRecipeType> = snapshot
            .dynamic_recipes
            .iter()
            .filter_map(|r| match r {
                DynamicRecipe::Cooking(c) => Some(c.clone()),
                _ => None,
            })
            .collect();
        set_runtime_cooking_recipes(dynamic_cooking);
        set_vanilla_recipe_filter(
            snapshot.vanilla_disabled,
            snapshot.suppressed_vanilla_ids.clone(),
        );
        self.snapshot.store(snapshot);
    }

    pub fn clear(&self) {
        self.apply_snapshot(Arc::new(RecipeSnapshot::default()));
    }

    #[must_use]
    pub fn load_snapshot(&self) -> Arc<RecipeSnapshot> {
        self.snapshot.load_full()
    }

    #[must_use]
    pub fn get_dynamic_recipes_internal(&self) -> Vec<DynamicRecipe> {
        self.snapshot.load().dynamic_recipes.clone()
    }

    /// Finds the active cooking recipe for `(item, kind)`, checking dynamic datapack recipes first
    /// and then active (non-suppressed, non-disabled) built-in vanilla cooking recipes.
    #[must_use]
    #[allow(clippy::needless_pass_by_value)]
    pub fn find_cooking_recipe(
        &self,
        item: &Item,
        kind: CookingRecipeKind,
    ) -> Option<ResolvedCookingRecipe> {
        let snapshot = self.snapshot.load();

        // 1. Dynamic datapack cooking recipes take precedence.
        for recipe in &snapshot.dynamic_recipes {
            let DynamicRecipe::Cooking(cooking) = recipe else {
                continue;
            };
            let matched = match (&kind, cooking) {
                (CookingRecipeKind::Smelting, OwnedCookingRecipeType::Smelting(r))
                | (CookingRecipeKind::Blasting, OwnedCookingRecipeType::Blasting(r))
                | (CookingRecipeKind::Smoking, OwnedCookingRecipeType::Smoking(r))
                | (
                    CookingRecipeKind::CampfireCooking,
                    OwnedCookingRecipeType::CampfireCooking(r),
                ) => Some(r),
                _ => None,
            };
            if let Some(r) = matched
                && r.ingredient.match_item(item)
                && let Some(result_stack) = r.result.to_item_stack()
            {
                return Some(ResolvedCookingRecipe {
                    recipe_id: r.recipe_id.clone(),
                    result_stack,
                    cooking_time: r.cooking_time,
                    experience: r.experience,
                });
            }
        }

        if snapshot.vanilla_disabled {
            return None;
        }

        // 2. Active vanilla cooking recipes (skipping overridden/filtered IDs).
        for recipe in RECIPES_COOKING {
            let matched = match (&kind, recipe) {
                (CookingRecipeKind::Smelting, CookingRecipeType::Smelting(r))
                | (CookingRecipeKind::Blasting, CookingRecipeType::Blasting(r))
                | (CookingRecipeKind::Smoking, CookingRecipeType::Smoking(r))
                | (CookingRecipeKind::CampfireCooking, CookingRecipeType::CampfireCooking(r)) => {
                    Some(r)
                }
                _ => None,
            };
            if let Some(r) = matched
                && !snapshot.is_vanilla_suppressed(r.recipe_id)
                && r.ingredient.match_item(item)
            {
                let key = r
                    .result
                    .id
                    .strip_prefix("minecraft:")
                    .unwrap_or(r.result.id);
                if let Some(out_item) = Item::from_registry_key(key) {
                    let mut stack = ItemStack::new(r.result.count, out_item);
                    for (comp, val) in r.result.components {
                        stack.patch.push((*comp, Some(val.clone_dyn())));
                    }
                    return Some(ResolvedCookingRecipe {
                        recipe_id: r.recipe_id.to_owned(),
                        result_stack: stack,
                        cooking_time: r.cookingtime,
                        experience: r.experience,
                    });
                }
            }
        }

        None
    }
}

impl RecipeProvider for RecipeManager {
    fn get_dynamic_recipes(&self) -> Vec<DynamicRecipe> {
        self.snapshot.load().dynamic_recipes.clone()
    }

    fn is_vanilla_disabled(&self) -> bool {
        self.snapshot.load().vanilla_disabled
    }

    fn is_vanilla_recipe_suppressed(&self, recipe_id: &str) -> bool {
        self.snapshot.load().is_vanilla_suppressed(recipe_id)
    }
}
