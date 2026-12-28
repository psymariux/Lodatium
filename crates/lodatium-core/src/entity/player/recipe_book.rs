use std::collections::HashSet;

use lodatium_nbt::NbtCompound;
use lodatium_nbt::tag::NbtTag;
use lodatium_protocol::java::client::play::CRecipeBookSettings;

/// Normalizes a recipe identifier to include the `minecraft:` namespace by default.
#[must_use]
pub fn normalize_recipe_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// Persistent per-player open and filter state for each recipe book tab.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecipeBookSettings {
    pub crafting_open: bool,
    pub crafting_filtering: bool,
    pub furnace_open: bool,
    pub furnace_filtering: bool,
    pub blast_furnace_open: bool,
    pub blast_furnace_filtering: bool,
    pub smoker_open: bool,
    pub smoker_filtering: bool,
}

impl RecipeBookSettings {
    /// Updates the open and filter state for a vanilla recipe book type ordinal.
    pub const fn set(&mut self, book_type: i32, is_open: bool, is_filtering: bool) {
        match book_type {
            0 => {
                self.crafting_open = is_open;
                self.crafting_filtering = is_filtering;
            }
            1 => {
                self.furnace_open = is_open;
                self.furnace_filtering = is_filtering;
            }
            2 => {
                self.blast_furnace_open = is_open;
                self.blast_furnace_filtering = is_filtering;
            }
            3 => {
                self.smoker_open = is_open;
                self.smoker_filtering = is_filtering;
            }
            _ => {}
        }
    }

    #[must_use]
    pub const fn to_packet(self) -> CRecipeBookSettings {
        CRecipeBookSettings {
            crafting_open: self.crafting_open,
            crafting_filtering: self.crafting_filtering,
            furnace_open: self.furnace_open,
            furnace_filtering: self.furnace_filtering,
            blast_furnace_open: self.blast_furnace_open,
            blast_furnace_filtering: self.blast_furnace_filtering,
            smoker_open: self.smoker_open,
            smoker_filtering: self.smoker_filtering,
        }
    }
}

/// Server-side recipe book state persisted under the player's `recipeBook` NBT compound.
#[derive(Debug, Clone, Default)]
pub struct ServerRecipeBook {
    pub known: HashSet<String>,
    pub highlight: HashSet<String>,
    pub settings: RecipeBookSettings,
}

impl ServerRecipeBook {
    #[must_use]
    pub fn has_recipe(&self, recipe_id: &str) -> bool {
        self.known.contains(&normalize_recipe_id(recipe_id))
    }

    /// Marks recipes as known and highlighted. Returns the newly added normalized IDs.
    pub fn award_recipes<I, S>(&mut self, recipe_ids: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut added = Vec::new();
        for id in recipe_ids {
            let norm = normalize_recipe_id(id.as_ref());
            if self.known.insert(norm.clone()) {
                self.highlight.insert(norm.clone());
                added.push(norm);
            }
        }
        added
    }

    /// Revokes known recipes and clears any highlight. Returns the removed normalized IDs.
    pub fn revoke_recipes<I, S>(&mut self, recipe_ids: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut removed = Vec::new();
        for id in recipe_ids {
            let norm = normalize_recipe_id(id.as_ref());
            if self.known.remove(&norm) {
                self.highlight.remove(&norm);
                removed.push(norm);
            }
        }
        removed
    }

    /// Clears all known and highlighted recipes. Returns the number revoked.
    pub fn clear_recipes(&mut self) -> usize {
        let count = self.known.len();
        self.known.clear();
        self.highlight.clear();
        count
    }

    pub fn remove_highlight(&mut self, recipe_id: &str) -> bool {
        self.highlight.remove(&normalize_recipe_id(recipe_id))
    }

    #[must_use]
    pub fn to_nbt(&self) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        let mut known: Vec<&String> = self.known.iter().collect();
        known.sort_unstable();
        nbt.put_list(
            "recipes",
            known
                .into_iter()
                .map(|id| NbtTag::String(id.clone().into_boxed_str()))
                .collect(),
        );
        let mut highlight: Vec<&String> = self.highlight.iter().collect();
        highlight.sort_unstable();
        nbt.put_list(
            "toBeDisplayed",
            highlight
                .into_iter()
                .map(|id| NbtTag::String(id.clone().into_boxed_str()))
                .collect(),
        );
        nbt.put_bool("isGuiOpen", self.settings.crafting_open);
        nbt.put_bool("isFilteringCraftable", self.settings.crafting_filtering);
        nbt.put_bool("isFurnaceGuiOpen", self.settings.furnace_open);
        nbt.put_bool(
            "isFurnaceFilteringCraftable",
            self.settings.furnace_filtering,
        );
        nbt.put_bool("isBlastingFurnaceGuiOpen", self.settings.blast_furnace_open);
        nbt.put_bool(
            "isBlastingFurnaceFilteringCraftable",
            self.settings.blast_furnace_filtering,
        );
        nbt.put_bool("isSmokerGuiOpen", self.settings.smoker_open);
        nbt.put_bool("isSmokerFilteringCraftable", self.settings.smoker_filtering);
        nbt
    }

    #[must_use]
    pub fn from_nbt(nbt: &NbtCompound) -> Self {
        let mut book = Self::default();
        if let Some(recipes) = nbt.get_list("recipes") {
            for tag in recipes {
                if let NbtTag::String(id) = tag {
                    book.known.insert(normalize_recipe_id(id));
                }
            }
        }
        if let Some(to_display) = nbt.get_list("toBeDisplayed") {
            for tag in to_display {
                if let NbtTag::String(id) = tag {
                    book.highlight.insert(normalize_recipe_id(id));
                }
            }
        }
        book.settings.crafting_open = nbt.get_bool("isGuiOpen").unwrap_or(false);
        book.settings.crafting_filtering = nbt.get_bool("isFilteringCraftable").unwrap_or(false);
        book.settings.furnace_open = nbt.get_bool("isFurnaceGuiOpen").unwrap_or(false);
        book.settings.furnace_filtering =
            nbt.get_bool("isFurnaceFilteringCraftable").unwrap_or(false);
        book.settings.blast_furnace_open =
            nbt.get_bool("isBlastingFurnaceGuiOpen").unwrap_or(false);
        book.settings.blast_furnace_filtering = nbt
            .get_bool("isBlastingFurnaceFilteringCraftable")
            .unwrap_or(false);
        book.settings.smoker_open = nbt.get_bool("isSmokerGuiOpen").unwrap_or(false);
        book.settings.smoker_filtering =
            nbt.get_bool("isSmokerFilteringCraftable").unwrap_or(false);
        book
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_book_nbt_round_trip_and_settings() {
        let mut book = ServerRecipeBook::default();
        assert_eq!(
            book.award_recipes(["oak_planks", "minecraft:crafting_table"]),
            vec!["minecraft:oak_planks", "minecraft:crafting_table"]
        );
        // Re-awarding does not duplicate.
        assert!(book.award_recipes(["minecraft:oak_planks"]).is_empty());
        assert!(book.has_recipe("oak_planks"));
        assert!(book.remove_highlight("oak_planks"));
        book.settings.set(0, true, true);
        book.settings.set(2, true, false);

        let nbt = book.to_nbt();
        let restored = ServerRecipeBook::from_nbt(&nbt);
        assert!(restored.has_recipe("minecraft:oak_planks"));
        assert!(restored.has_recipe("crafting_table"));
        assert!(!restored.highlight.contains("minecraft:oak_planks"));
        assert!(restored.highlight.contains("minecraft:crafting_table"));
        assert!(restored.settings.crafting_open);
        assert!(restored.settings.crafting_filtering);
        assert!(restored.settings.blast_furnace_open);
        assert!(!restored.settings.blast_furnace_filtering);
    }

    #[test]
    fn revoke_clears_known_and_highlight() {
        let mut book = ServerRecipeBook::default();
        book.award_recipes(["minecraft:stick", "minecraft:torch"]);
        assert_eq!(book.revoke_recipes(["stick"]), vec!["minecraft:stick"]);
        assert!(!book.has_recipe("minecraft:stick"));
        assert!(!book.highlight.contains("minecraft:stick"));
        assert!(book.has_recipe("minecraft:torch"));
    }

    #[tokio::test]
    async fn settings_seen_recipe_and_commands_update_recipe_book()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::command::CommandSender;
        use crate::entity::ai::test_support;
        use crate::net::java::recipe_helper::{display_id_for_recipe_id, recipe_id_for_display_id};
        use lodatium_data::dimension::Dimension;
        use lodatium_protocol::java::client::play::CRecipeBookAddFiltered;
        use lodatium_protocol::java::server::play::{
            SRecipeBookChangeSettings, SRecipeBookSeenRecipe,
        };
        use lodatium_protocol::{ClientPacket, VarInt};
        use lodatium_util::version::JavaMinecraftVersion;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "Crafter")?;
        let client = player.client.java().expect("java client");
        let s = SRecipeBookChangeSettings {
            book_type: VarInt(0),
            is_open: true,
            is_filtering: true,
        };
        client.handle_recipe_book_change_settings(&server, &player, &s);
        let mut nbt = NbtCompound::new();
        let book_nbt = {
            let mut book = player.recipe_book.lock().unwrap();
            book.settings.set(1, true, false);
            book.to_nbt()
        };
        nbt.put_compound("recipeBook", book_nbt);
        let restored = ServerRecipeBook::from_nbt(nbt.get_compound("recipeBook").unwrap());
        assert!(restored.settings.crafting_open && restored.settings.crafting_filtering);
        assert!(restored.settings.furnace_open && !restored.settings.furnace_filtering);

        let src = CommandSender::Console.into_source(&server);
        let disp = server.command_dispatcher.load();
        disp.handle_command(&src, "recipe give Crafter minecraft:crafting_table");
        assert!(
            player
                .recipe_book
                .lock()
                .unwrap()
                .has_recipe("crafting_table")
        );
        let id = display_id_for_recipe_id(&server, "minecraft:crafting_table").unwrap();
        assert_eq!(
            recipe_id_for_display_id(&server, id).as_deref(),
            Some("minecraft:crafting_table")
        );
        client.handle_recipe_book_seen_recipe(
            &server,
            &player,
            &SRecipeBookSeenRecipe {
                recipe_display_id: VarInt(id as i32),
            },
        );
        let (known, hl) = {
            let b = player.recipe_book.lock().unwrap();
            (b.known.clone(), b.highlight.clone())
        };
        assert!(!hl.contains("minecraft:crafting_table"));
        let mut buf = Vec::new();
        CRecipeBookAddFiltered::new(true, &[], &known, &hl)
            .write_packet_data(&mut buf, &JavaMinecraftVersion::V_26_4)?;
        assert_eq!(buf[0], 1);
        disp.handle_command(&src, "recipe take Crafter minecraft:crafting_table");
        assert!(
            !player
                .recipe_book
                .lock()
                .unwrap()
                .has_recipe("minecraft:crafting_table")
        );
        disp.handle_command(&src, "recipe give Crafter *");
        assert!(
            player
                .recipe_book
                .lock()
                .unwrap()
                .has_recipe("minecraft:crafting_table")
        );
        disp.handle_command(&src, "recipe take Crafter *");
        assert!(player.recipe_book.lock().unwrap().known.is_empty());
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn limited_crafting_broadcasts_game_event_and_guards_place_recipe()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use crate::entity::ai::test_support;
        use crate::net::java::recipe_helper::display_id_for_recipe_id;
        use crate::plugin::api::events::player::player_recipe_book_click::PlayerRecipeBookClickEvent;
        use crate::plugin::{BoxFuture, EventPriority, EventRwHandler};
        use crate::server::Server;
        use lodatium_data::dimension::Dimension;
        use lodatium_data::game_rules::{GameRule, GameRuleValue};
        use lodatium_protocol::VarInt;
        use lodatium_protocol::java::client::play::GameEvent;
        use lodatium_protocol::java::server::play::SPlaceRecipe;
        use tokio::io::AsyncReadExt;

        struct RecordClick(Arc<AtomicBool>);
        impl EventRwHandler<PlayerRecipeBookClickEvent> for RecordClick {
            fn handle<'a>(
                &'a self,
                _: &'a Arc<Server>,
                _: &'a mut PlayerRecipeBookClickEvent,
            ) -> BoxFuture<'a, ()> {
                Box::pin(async move {
                    self.0.store(true, Ordering::SeqCst);
                })
            }
        }

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, mut peer) = test_support::java_sound_recipient(&server, &world, "Crafter")?;
        let client = player.client.java().expect("java client");
        let display_id = display_id_for_recipe_id(&server, "minecraft:crafting_table")
            .expect("crafting_table display id");

        let clicked = Arc::new(AtomicBool::new(false));
        server.plugin_manager.register_blocking(
            Arc::new(RecordClick(clicked.clone())),
            EventPriority::Normal,
            None,
        );

        while let Ok(Ok(_)) = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            peer.read(&mut [0u8; 4096]),
        )
        .await
        {}
        assert!(world.set_game_rule_by(
            &GameRule::LimitedCrafting,
            GameRuleValue::Bool(true),
            None,
        ));
        let mut buf = vec![0u8; 1024];
        let n =
            tokio::time::timeout(std::time::Duration::from_secs(2), peer.read(&mut buf)).await??;
        let received = &buf[..n];
        let expected_event = [GameEvent::LimitedCrafting as u8];
        let expected_value = 1.0f32.to_be_bytes();
        assert!(
            received
                .windows(5)
                .any(|w| w[0] == expected_event[0] && w[1..5] == expected_value),
            "missing CGameEvent::LimitedCrafting(1.0) in {received:?}"
        );

        client.handle_place_recipe(
            &server,
            &player,
            &SPlaceRecipe {
                container_id: 0,
                recipe_display_id: VarInt(display_id as i32),
                use_max_items: false,
            },
        );
        assert!(
            !clicked.load(Ordering::SeqCst),
            "limited_crafting should reject unknown recipe before firing click event"
        );
        Ok(())
    }
}
