use std::collections::HashSet;
use std::sync::{
    RwLock,
    atomic::{AtomicBool, Ordering},
};

use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::recipes::RecipeCategoryTypes;
use lodatium_data::tag::Taggable;
use serde_json::{Map, Value};

use super::item_components::apply_json_components_to_stack;

/// Runtime filter for built-in vanilla recipes.
///
/// Tracks whether vanilla recipes are disabled or individually suppressed by datapacks.
/// Read by `CRecipeBookAdd`, `CUpdateRecipes`, and `place_recipe` to stay in lockstep with
/// `RecipeManager`.
#[derive(Clone, Debug, Default)]
pub struct VanillaRecipeFilterState {
    pub vanilla_disabled: bool,
    pub suppressed_ids: HashSet<String>,
}

static HAS_VANILLA_RECIPE_FILTER: AtomicBool = AtomicBool::new(false);
static VANILLA_RECIPE_FILTER: RwLock<Option<VanillaRecipeFilterState>> = RwLock::new(None);
static RUNTIME_COOKING_RECIPES: RwLock<Vec<OwnedCookingRecipeType>> = RwLock::new(Vec::new());

#[allow(clippy::implicit_hasher)]
pub fn set_vanilla_recipe_filter(vanilla_disabled: bool, suppressed_ids: HashSet<String>) {
    let active = vanilla_disabled || !suppressed_ids.is_empty();
    let mut guard = VANILLA_RECIPE_FILTER
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if active {
        *guard = Some(VanillaRecipeFilterState {
            vanilla_disabled,
            suppressed_ids,
        });
        HAS_VANILLA_RECIPE_FILTER.store(true, Ordering::Release);
    } else {
        *guard = None;
        HAS_VANILLA_RECIPE_FILTER.store(false, Ordering::Release);
    }
}

pub fn set_runtime_cooking_recipes(recipes: Vec<OwnedCookingRecipeType>) {
    *RUNTIME_COOKING_RECIPES
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = recipes;
}

/// Returns true if `item` can be cooked by any active datapack or non-suppressed vanilla recipe
/// of the given [`lodatium_data::recipes::CookingRecipeKind`].
#[must_use]
pub fn can_cook_item_runtime(item: &Item, kind: lodatium_data::recipes::CookingRecipeKind) -> bool {
    find_cooking_time_runtime(item, kind).is_some()
}

/// Returns the cooking duration (in ticks) of the highest-priority active cooking recipe for
/// `(item, kind)`, checking dynamic datapack recipes before non-suppressed vanilla recipes.
#[must_use]
#[allow(clippy::needless_pass_by_value)]
pub fn find_cooking_time_runtime(
    item: &Item,
    kind: lodatium_data::recipes::CookingRecipeKind,
) -> Option<i32> {
    use lodatium_data::recipes::{CookingRecipeKind, CookingRecipeType, RECIPES_COOKING};
    {
        let dynamic = RUNTIME_COOKING_RECIPES
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for recipe in dynamic.iter() {
            let matched = match (&kind, recipe) {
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
            {
                return Some(r.cooking_time);
            }
        }
    }
    if is_vanilla_recipe_disabled() {
        return None;
    }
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
            && !is_vanilla_recipe_suppressed(r.recipe_id)
            && r.ingredient.match_item(item)
        {
            return Some(r.cookingtime);
        }
    }
    None
}

/// Returns the experience reward for a cooking recipe ID, checking dynamic datapack recipes
/// before vanilla recipes.
#[must_use]
pub fn get_cooking_experience_runtime(recipe_id: &str) -> Option<f32> {
    {
        let dynamic = RUNTIME_COOKING_RECIPES
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for recipe in dynamic.iter() {
            let r = match recipe {
                OwnedCookingRecipeType::Smelting(r)
                | OwnedCookingRecipeType::Blasting(r)
                | OwnedCookingRecipeType::Smoking(r)
                | OwnedCookingRecipeType::CampfireCooking(r) => r,
            };
            if r.recipe_id == recipe_id
                || r.recipe_id.strip_prefix("minecraft:") == Some(recipe_id)
                || recipe_id.strip_prefix("minecraft:") == Some(r.recipe_id.as_str())
            {
                return Some(r.experience);
            }
        }
    }
    lodatium_data::recipes::get_recipe_experience(recipe_id)
}

#[must_use]
pub fn is_vanilla_recipe_disabled() -> bool {
    if !HAS_VANILLA_RECIPE_FILTER.load(Ordering::Acquire) {
        return false;
    }
    VANILLA_RECIPE_FILTER
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|state| state.vanilla_disabled)
}

#[must_use]
pub fn is_vanilla_recipe_suppressed(recipe_id: &str) -> bool {
    if !HAS_VANILLA_RECIPE_FILTER.load(Ordering::Acquire) {
        return false;
    }
    let guard = VANILLA_RECIPE_FILTER
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(state) = guard.as_ref() else {
        return false;
    };
    if state.vanilla_disabled {
        return true;
    }
    if state.suppressed_ids.contains(recipe_id) {
        return true;
    }
    recipe_id.strip_prefix("minecraft:").map_or_else(
        || {
            state
                .suppressed_ids
                .contains(&format!("minecraft:{recipe_id}"))
        },
        |short| state.suppressed_ids.contains(short),
    )
}

#[derive(Clone, Debug)]
pub enum OwnedRecipeIngredient {
    Simple(String),
    Tagged(String),
    OneOf(Vec<String>),
}

impl OwnedRecipeIngredient {
    #[must_use]
    pub fn match_item(&self, item: &Item) -> bool {
        match self {
            Self::Simple(id) => {
                let key = id.strip_prefix("minecraft:").unwrap_or(id);
                item.registry_key == key
            }
            Self::Tagged(tag) => item
                .is_tagged_with(tag.strip_prefix('#').unwrap_or(tag))
                .unwrap_or(false),
            Self::OneOf(ids) => ids.iter().any(|entry| {
                entry.strip_prefix('#').map_or_else(
                    || {
                        let key = entry.strip_prefix("minecraft:").unwrap_or(entry);
                        item.registry_key == key
                    },
                    |tag| item.is_tagged_with(tag).unwrap_or(false),
                )
            }),
        }
    }

    /// Resolves all matching static items for this ingredient (consulting runtime tags).
    #[must_use]
    pub fn matching_items(&self) -> Vec<&'static Item> {
        let mut out = Vec::new();
        let mut push_unique = |item: &'static Item| {
            if !out
                .iter()
                .any(|existing: &&'static Item| existing.id == item.id)
            {
                out.push(item);
            }
        };
        match self {
            Self::Simple(id) => {
                let key = id.strip_prefix("minecraft:").unwrap_or(id);
                if let Some(item) = Item::from_registry_key(key) {
                    push_unique(item);
                }
            }
            Self::Tagged(tag) => {
                let clean = tag.strip_prefix('#').unwrap_or(tag);
                if let Some(names) = lodatium_data::tag_runtime::get_tag_values_resolved(
                    lodatium_data::tag::RegistryKey::Item,
                    clean,
                ) {
                    for name in &names {
                        let key = name.strip_prefix("minecraft:").unwrap_or(name);
                        if let Some(item) = Item::from_registry_key(key) {
                            push_unique(item);
                        }
                    }
                }
            }
            Self::OneOf(ids) => {
                for entry in ids {
                    if let Some(tag) = entry.strip_prefix('#') {
                        if let Some(names) = lodatium_data::tag_runtime::get_tag_values_resolved(
                            lodatium_data::tag::RegistryKey::Item,
                            tag,
                        ) {
                            for name in &names {
                                let key = name.strip_prefix("minecraft:").unwrap_or(name);
                                if let Some(item) = Item::from_registry_key(key) {
                                    push_unique(item);
                                }
                            }
                        }
                    } else {
                        let key = entry.strip_prefix("minecraft:").unwrap_or(entry);
                        if let Some(item) = Item::from_registry_key(key) {
                            push_unique(item);
                        }
                    }
                }
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct OwnedRecipeResult {
    pub item_id: String,
    pub count: u8,
    pub components: Option<Map<String, Value>>,
}

impl OwnedRecipeResult {
    #[must_use]
    pub fn to_item_stack(&self) -> Option<ItemStack> {
        let key = self
            .item_id
            .strip_prefix("minecraft:")
            .unwrap_or(&self.item_id);
        let item = Item::from_registry_key(key)?;
        let mut stack = ItemStack::new(self.count, item);
        self.apply_components_to(&mut stack);
        Some(stack)
    }

    pub fn apply_components_to(&self, stack: &mut ItemStack) {
        if let Some(components) = &self.components {
            apply_json_components_to_stack(stack, components);
        }
    }
}

#[derive(Clone, Debug)]
pub enum OwnedCraftingRecipe {
    Shaped {
        recipe_id: Option<String>,
        category: RecipeCategoryTypes,
        group: Option<String>,
        show_notification: bool,
        key: Vec<(char, OwnedRecipeIngredient)>,
        pattern: Vec<String>,
        result: OwnedRecipeResult,
    },
    Shapeless {
        recipe_id: Option<String>,
        category: RecipeCategoryTypes,
        group: Option<String>,
        ingredients: Vec<OwnedRecipeIngredient>,
        result: OwnedRecipeResult,
    },
}

#[derive(Clone, Debug)]
pub struct OwnedCookingRecipe {
    pub recipe_id: String,
    pub category: RecipeCategoryTypes,
    pub group: Option<String>,
    pub ingredient: OwnedRecipeIngredient,
    pub cooking_time: i32,
    pub experience: f32,
    pub result: OwnedRecipeResult,
}

#[derive(Clone, Debug)]
pub enum OwnedCookingRecipeType {
    Blasting(OwnedCookingRecipe),
    Smelting(OwnedCookingRecipe),
    Smoking(OwnedCookingRecipe),
    CampfireCooking(OwnedCookingRecipe),
}

#[derive(Clone, Debug)]
pub struct OwnedBrewingRecipe {
    pub recipe_id: String,
    pub input_item: String,
    pub input_potion: Option<String>,
    pub reagent: String,
    pub output_item: String,
    pub output_potion: Option<String>,
}

#[derive(Clone, Debug)]
pub struct OwnedStonecutterRecipe {
    pub recipe_id: String,
    pub group: Option<String>,
    pub ingredient: OwnedRecipeIngredient,
    pub result: OwnedRecipeResult,
}

#[derive(Clone, Debug)]
pub struct OwnedSmithingTransformRecipe {
    pub recipe_id: String,
    pub template: OwnedRecipeIngredient,
    pub base: OwnedRecipeIngredient,
    pub addition: OwnedRecipeIngredient,
    pub result: OwnedRecipeResult,
}

#[derive(Clone, Debug)]
pub struct OwnedSmithingTrimRecipe {
    pub recipe_id: String,
    pub template: OwnedRecipeIngredient,
    pub base: OwnedRecipeIngredient,
    pub addition: OwnedRecipeIngredient,
    pub pattern: String,
}

#[derive(Clone, Debug)]
pub struct OwnedSpecialCraftingRecipe {
    pub recipe_id: String,
    pub category: RecipeCategoryTypes,
}

#[derive(Clone, Debug)]
pub enum DynamicRecipe {
    Crafting(OwnedCraftingRecipe),
    Cooking(OwnedCookingRecipeType),
    Brewing(OwnedBrewingRecipe),
    Stonecutting(OwnedStonecutterRecipe),
    SmithingTransform(OwnedSmithingTransformRecipe),
    SmithingTrim(OwnedSmithingTrimRecipe),
    SpecialCrafting(OwnedSpecialCraftingRecipe),
}

impl DynamicRecipe {
    #[must_use]
    pub fn recipe_id(&self) -> Option<&str> {
        match self {
            Self::Crafting(
                OwnedCraftingRecipe::Shaped { recipe_id, .. }
                | OwnedCraftingRecipe::Shapeless { recipe_id, .. },
            ) => recipe_id.as_deref(),
            Self::Cooking(
                OwnedCookingRecipeType::Blasting(r)
                | OwnedCookingRecipeType::Smelting(r)
                | OwnedCookingRecipeType::Smoking(r)
                | OwnedCookingRecipeType::CampfireCooking(r),
            ) => Some(&r.recipe_id),
            Self::Brewing(r) => Some(&r.recipe_id),
            Self::Stonecutting(r) => Some(&r.recipe_id),
            Self::SmithingTransform(r) => Some(&r.recipe_id),
            Self::SmithingTrim(r) => Some(&r.recipe_id),
            Self::SpecialCrafting(r) => Some(&r.recipe_id),
        }
    }
}
