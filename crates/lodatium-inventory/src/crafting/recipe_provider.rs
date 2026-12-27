use lodatium_protocol::codec::recipe::DynamicRecipe;

pub trait RecipeProvider: Send + Sync {
    fn get_dynamic_recipes(&self) -> Vec<DynamicRecipe>;

    /// Returns true if the built-in `vanilla` datapack is disabled.
    fn is_vanilla_disabled(&self) -> bool {
        false
    }

    /// Returns true if a built-in vanilla recipe (e.g. `"minecraft:chest"`) is overridden by a
    /// datapack recipe or suppressed by a pack `filter.block` rule (or `vanilla` is disabled).
    fn is_vanilla_recipe_suppressed(&self, _recipe_id: &str) -> bool {
        self.is_vanilla_disabled()
    }
}

#[derive(Clone, Copy)]
pub enum GenericRecipe<'a> {
    Vanilla(&'a lodatium_data::recipes::CraftingRecipeTypes),
    Dynamic(&'a lodatium_protocol::codec::recipe::OwnedCraftingRecipe),
}

#[derive(Clone, Copy)]
pub enum IngredientRef<'a> {
    Vanilla(&'a lodatium_data::recipes::RecipeIngredientTypes),
    Dynamic(&'a lodatium_protocol::codec::recipe::OwnedRecipeIngredient),
}

impl IngredientRef<'_> {
    #[must_use]
    pub fn match_item(&self, item: &lodatium_data::item::Item) -> bool {
        match self {
            Self::Vanilla(v) => v.match_item(item),
            Self::Dynamic(d) => d.match_item(item),
        }
    }
}
