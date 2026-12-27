use std::collections::BTreeSet;

use crate::{
    ClientPacket, ServerPacket, VarInt,
    codec::{
        item_stack_seralizer::ItemStackTemplateSerializer,
        recipe::{
            DynamicRecipe, OwnedCookingRecipeType, OwnedRecipeIngredient,
            is_vanilla_recipe_suppressed,
        },
    },
    ser::{NetworkReadSliceExt, NetworkWriteExt, ReadingError, WritingError},
};
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::packet::clientbound::play::UPDATE_RECIPES;
use lodatium_data::recipes::{
    CookingRecipeType, RECIPES_COOKING, RECIPES_SMITHING_TRANSFORM, RECIPES_SMITHING_TRANSFORM_IDS,
    RECIPES_SMITHING_TRIM, RECIPES_SMITHING_TRIM_IDS, RECIPES_STONECUTTING,
    RECIPES_STONECUTTING_IDS, RecipeIngredientTypes,
};
use lodatium_macros::java_packet;
use lodatium_util::version::JavaMinecraftVersion;

const SLOT_DISPLAY_EMPTY: i32 = 0;
const SLOT_DISPLAY_ITEM_STACK: i32 = 5;

#[java_packet(UPDATE_RECIPES)]
pub struct CUpdateRecipes<'a> {
    pub raw_data: &'a [u8],
}

impl<'a> CUpdateRecipes<'a> {
    #[must_use]
    pub const fn new(raw_data: &'a [u8]) -> Self {
        Self { raw_data }
    }

    /// Encodes the JE 1.21.2+ / 26.4 `ClientboundUpdateRecipesPacket` payload:
    /// - `itemSets`: `Map<ResourceKey<RecipePropertySet>, List<Holder<Item>>>`
    /// - `stonecutterRecipes`: `SelectableRecipe.SingleInputSet<StonecutterRecipe>`
    #[allow(clippy::too_many_lines)]
    pub fn build_payload(
        dynamic_recipes: &[DynamicRecipe],
        version: &JavaMinecraftVersion,
    ) -> Result<Vec<u8>, WritingError> {
        let mut smithing_base = BTreeSet::new();
        let mut smithing_template = BTreeSet::new();
        let mut smithing_addition = BTreeSet::new();
        let mut furnace_input = BTreeSet::new();
        let mut blast_furnace_input = BTreeSet::new();
        let mut smoker_input = BTreeSet::new();
        let mut campfire_input = BTreeSet::new();

        // Collect property sets from active vanilla recipes
        for (recipe, id) in RECIPES_SMITHING_TRANSFORM
            .iter()
            .zip(RECIPES_SMITHING_TRANSFORM_IDS.iter())
        {
            if is_vanilla_recipe_suppressed(id) {
                continue;
            }
            collect_static_ingredient_ids(&recipe.template, &mut smithing_template);
            collect_static_ingredient_ids(&recipe.base, &mut smithing_base);
            collect_static_ingredient_ids(&recipe.addition, &mut smithing_addition);
        }
        for (recipe, id) in RECIPES_SMITHING_TRIM
            .iter()
            .zip(RECIPES_SMITHING_TRIM_IDS.iter())
        {
            if is_vanilla_recipe_suppressed(id) {
                continue;
            }
            collect_static_ingredient_ids(&recipe.template, &mut smithing_template);
            collect_static_ingredient_ids(&recipe.base, &mut smithing_base);
            collect_static_ingredient_ids(&recipe.addition, &mut smithing_addition);
        }
        for recipe in RECIPES_COOKING {
            let (id, ing, target) = match recipe {
                CookingRecipeType::Smelting(r) => (r.recipe_id, &r.ingredient, &mut furnace_input),
                CookingRecipeType::Blasting(r) => {
                    (r.recipe_id, &r.ingredient, &mut blast_furnace_input)
                }
                CookingRecipeType::Smoking(r) => (r.recipe_id, &r.ingredient, &mut smoker_input),
                CookingRecipeType::CampfireCooking(r) => {
                    (r.recipe_id, &r.ingredient, &mut campfire_input)
                }
            };
            if is_vanilla_recipe_suppressed(id) {
                continue;
            }
            collect_static_ingredient_ids(ing, target);
        }

        // Collect property sets from dynamic datapack recipes
        let mut dynamic_stonecutter = Vec::new();
        for recipe in dynamic_recipes {
            match recipe {
                DynamicRecipe::SmithingTransform(r) => {
                    collect_dynamic_ingredient_ids(&r.template, &mut smithing_template);
                    collect_dynamic_ingredient_ids(&r.base, &mut smithing_base);
                    collect_dynamic_ingredient_ids(&r.addition, &mut smithing_addition);
                }
                DynamicRecipe::SmithingTrim(r) => {
                    collect_dynamic_ingredient_ids(&r.template, &mut smithing_template);
                    collect_dynamic_ingredient_ids(&r.base, &mut smithing_base);
                    collect_dynamic_ingredient_ids(&r.addition, &mut smithing_addition);
                }
                DynamicRecipe::Cooking(cooking) => match cooking {
                    OwnedCookingRecipeType::Smelting(r) => {
                        collect_dynamic_ingredient_ids(&r.ingredient, &mut furnace_input);
                    }
                    OwnedCookingRecipeType::Blasting(r) => {
                        collect_dynamic_ingredient_ids(&r.ingredient, &mut blast_furnace_input);
                    }
                    OwnedCookingRecipeType::Smoking(r) => {
                        collect_dynamic_ingredient_ids(&r.ingredient, &mut smoker_input);
                    }
                    OwnedCookingRecipeType::CampfireCooking(r) => {
                        collect_dynamic_ingredient_ids(&r.ingredient, &mut campfire_input);
                    }
                },
                DynamicRecipe::Stonecutting(r) => {
                    dynamic_stonecutter.push(r);
                }
                DynamicRecipe::Crafting(_)
                | DynamicRecipe::Brewing(_)
                | DynamicRecipe::SpecialCrafting(_) => {}
            }
        }

        let property_sets: [(&str, &BTreeSet<i32>); 7] = [
            ("minecraft:smithing_base", &smithing_base),
            ("minecraft:smithing_template", &smithing_template),
            ("minecraft:smithing_addition", &smithing_addition),
            ("minecraft:furnace_input", &furnace_input),
            ("minecraft:blast_furnace_input", &blast_furnace_input),
            ("minecraft:smoker_input", &smoker_input),
            ("minecraft:campfire_input", &campfire_input),
        ];

        let mut buf = Vec::with_capacity(4096);
        buf.write_var_int(&VarInt(property_sets.len() as i32))?;
        for (set_id, item_ids) in property_sets {
            buf.write_string(set_id)?;
            buf.write_var_int(&VarInt(item_ids.len() as i32))?;
            for &id in item_ids {
                buf.write_var_int(&VarInt(id))?;
            }
        }

        // Stonecutter recipes: dynamic first (matching StonecutterScreenHandler order), then active vanilla.
        let active_vanilla_stonecutter: Vec<_> = RECIPES_STONECUTTING
            .iter()
            .zip(RECIPES_STONECUTTING_IDS.iter())
            .filter(|(_, id)| !is_vanilla_recipe_suppressed(id))
            .map(|(r, _)| r)
            .collect();

        let total_sc = dynamic_stonecutter.len() + active_vanilla_stonecutter.len();
        buf.write_var_int(&VarInt(total_sc as i32))?;

        for recipe in dynamic_stonecutter {
            write_dynamic_ingredient_holderset(&mut buf, &recipe.ingredient)?;
            if let Some(stack) = recipe.result.to_item_stack()
                && !stack.is_empty()
            {
                buf.write_var_int(&VarInt(SLOT_DISPLAY_ITEM_STACK))?;
                ItemStackTemplateSerializer::from(stack).write_with_version(&mut buf, version)?;
            } else {
                buf.write_var_int(&VarInt(SLOT_DISPLAY_EMPTY))?;
            }
        }

        for recipe in active_vanilla_stonecutter {
            write_static_ingredient_holderset(&mut buf, &recipe.ingredient)?;
            let key = recipe
                .result
                .id
                .strip_prefix("minecraft:")
                .unwrap_or(recipe.result.id);
            if let Some(item) = Item::from_registry_key(key) {
                let mut stack = ItemStack::new(recipe.result.count, item);
                for (comp, val) in recipe.result.components {
                    stack.patch.push((*comp, Some(val.clone_dyn())));
                }
                if stack.is_empty() {
                    buf.write_var_int(&VarInt(SLOT_DISPLAY_EMPTY))?;
                } else {
                    buf.write_var_int(&VarInt(SLOT_DISPLAY_ITEM_STACK))?;
                    ItemStackTemplateSerializer::from(stack)
                        .write_with_version(&mut buf, version)?;
                }
            } else {
                buf.write_var_int(&VarInt(SLOT_DISPLAY_EMPTY))?;
            }
        }

        Ok(buf)
    }
}

fn collect_static_ingredient_ids(ing: &RecipeIngredientTypes, out: &mut BTreeSet<i32>) {
    match ing {
        RecipeIngredientTypes::Simple(id) => {
            let key = id.strip_prefix("minecraft:").unwrap_or(id);
            if let Some(item) = Item::from_registry_key(key) {
                out.insert(i32::from(item.id));
            }
        }
        RecipeIngredientTypes::Tagged(tag) => {
            let clean = tag.strip_prefix('#').unwrap_or(tag);
            if let Some(names) = lodatium_data::tag_runtime::get_tag_values_resolved(
                lodatium_data::tag::RegistryKey::Item,
                clean,
            ) {
                for name in &names {
                    let key = name.strip_prefix("minecraft:").unwrap_or(name);
                    if let Some(item) = Item::from_registry_key(key) {
                        out.insert(i32::from(item.id));
                    }
                }
            }
        }
        RecipeIngredientTypes::OneOf(ids) => {
            for id in *ids {
                let key = id.strip_prefix("minecraft:").unwrap_or(id);
                if let Some(item) = Item::from_registry_key(key) {
                    out.insert(i32::from(item.id));
                }
            }
        }
    }
}

fn collect_dynamic_ingredient_ids(ing: &OwnedRecipeIngredient, out: &mut BTreeSet<i32>) {
    for item in ing.matching_items() {
        out.insert(i32::from(item.id));
    }
}

fn write_static_ingredient_holderset(
    write: &mut impl std::io::Write,
    ing: &RecipeIngredientTypes,
) -> Result<(), WritingError> {
    let mut ids = BTreeSet::new();
    collect_static_ingredient_ids(ing, &mut ids);
    if ids.is_empty() {
        write.write_var_int(&VarInt(2))?;
        write.write_var_int(&VarInt(0))?;
    } else {
        write.write_var_int(&VarInt(ids.len() as i32 + 1))?;
        for id in ids {
            write.write_var_int(&VarInt(id))?;
        }
    }
    Ok(())
}

fn write_dynamic_ingredient_holderset(
    write: &mut impl std::io::Write,
    ing: &OwnedRecipeIngredient,
) -> Result<(), WritingError> {
    let items = ing.matching_items();
    if items.is_empty() {
        write.write_var_int(&VarInt(2))?;
        write.write_var_int(&VarInt(0))?;
    } else {
        write.write_var_int(&VarInt(items.len() as i32 + 1))?;
        for item in items {
            write.write_var_int(&VarInt(i32::from(item.id)))?;
        }
    }
    Ok(())
}

impl ClientPacket for CUpdateRecipes<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), WritingError> {
        write.write_slice(self.raw_data)?;
        Ok(())
    }
}

impl<'a> ServerPacket<'a> for CUpdateRecipes<'a> {
    fn read(bytebuf: &mut &'a [u8], _version: &JavaMinecraftVersion) -> Result<Self, ReadingError> {
        let raw_data = bytebuf.read_remaining_slice_borrowed(usize::MAX)?;
        Ok(Self { raw_data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ser::NetworkReadExt;

    #[test]
    fn builds_valid_update_recipes_payload() {
        let payload = CUpdateRecipes::build_payload(&[], &JavaMinecraftVersion::V_26_4)
            .expect("must build payload");
        assert!(!payload.is_empty());
        let mut slice = payload.as_slice();
        let set_count = slice.get_var_int().expect("set count").0;
        assert_eq!(set_count, 7);
    }
}
