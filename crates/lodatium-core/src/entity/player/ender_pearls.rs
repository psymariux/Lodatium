use super::Player;
use crate::entity::projectile::ender_pearl::EnderPearlEntity;
use crate::entity::r#type::{load_entity_from_nbt, self_and_passengers};
use crate::entity::{EntityBase, RemovalReason};
use crate::world::World;
use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
use lodatium_util::{identifier::Identifier, math::vector3::Vector3};
use rustc_hash::FxHashSet;
use std::sync::{Arc, MutexGuard, PoisonError};
use tracing::warn;
use uuid::Uuid;

/// Vanilla `ServerPlayer.enderPearls` and the list it is saved as.
#[derive(Default)]
pub(super) struct EnderPearls {
    /// Pearls in a world.
    flying: FxHashSet<Uuid>,
    /// Saved pearls that are in no world: not spawned yet, or gone with the player.
    stored: Vec<NbtCompound>,
}

fn saved_pearl(world: &World, pearl: &dyn EntityBase) -> NbtCompound {
    let mut tag = NbtCompound::new();
    pearl.write_nbt(&mut tag);
    tag.put_string(
        "ender_pearl_dimension",
        world.dimension.minecraft_name.to_string(),
    );
    tag
}

impl Player {
    fn lock_ender_pearls(&self) -> MutexGuard<'_, EnderPearls> {
        self.ender_pearls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn register_ender_pearl(&self, uuid: Uuid) {
        self.lock_ender_pearls().flying.insert(uuid);
    }

    pub(crate) fn deregister_ender_pearl(&self, uuid: Uuid) {
        self.lock_ender_pearls().flying.remove(&uuid);
    }

    #[must_use]
    pub(crate) fn holds_ender_pearl(&self, uuid: Uuid) -> bool {
        self.lock_ender_pearls().flying.contains(&uuid)
    }

    fn flying_ender_pearls(&self) -> Vec<(Arc<World>, Arc<dyn EntityBase>)> {
        let uuids: Vec<Uuid> = self.lock_ender_pearls().flying.iter().copied().collect();
        if uuids.is_empty() {
            return Vec::new();
        }
        let world = self.world();
        let worlds = world.server.upgrade().map_or_else(
            || vec![world.clone()],
            |server| server.worlds.load().to_vec(),
        );
        uuids
            .into_iter()
            .filter_map(|uuid| {
                worlds.iter().find_map(|world| {
                    let pearl = world.get_entity_by_uuid(uuid)?;
                    let thrown_by_us = pearl
                        .cast_any()
                        .downcast_ref::<EnderPearlEntity>()
                        .is_some_and(|pearl| {
                            pearl.thrown.owner.uuid() == Some(self.gameprofile.id)
                        });
                    (thrown_by_us && !pearl.get_entity().is_removed())
                        .then(|| (world.clone(), pearl))
                })
            })
            .collect()
    }

    pub(super) fn write_ender_pearls(&self, nbt: &mut NbtCompound) {
        let mut pearls = self.lock_ender_pearls().stored.clone();
        pearls.extend(
            self.flying_ender_pearls()
                .iter()
                .map(|(world, pearl)| saved_pearl(world, pearl.as_ref())),
        );
        if !pearls.is_empty() {
            nbt.put_list(
                "ender_pearls",
                pearls.into_iter().map(NbtTag::Compound).collect(),
            );
        }
    }

    pub(super) fn read_ender_pearls(&self, nbt: &NbtCompound) {
        self.lock_ender_pearls().stored = nbt
            .get_list("ender_pearls")
            .unwrap_or_default()
            .iter()
            .filter_map(NbtTag::extract_compound)
            .cloned()
            .collect();
    }

    /// The pearls leave the world with their thrower and stay in its data.
    pub(super) fn unload_ender_pearls(&self) {
        for (world, pearl) in self.flying_ender_pearls() {
            let tag = saved_pearl(&world, pearl.as_ref());
            // A pearl that hit in the meantime is not kept.
            if world.remove_entity_with_reason(pearl.as_ref(), RemovalReason::UnloadedWithPlayer) {
                self.lock_ender_pearls().stored.push(tag);
            }
        }
        self.lock_ender_pearls().flying.clear();
    }

    /// Vanilla `ServerPlayer.loadAndSpawnEnderPearls`.
    pub(crate) fn spawn_ender_pearls(&self) {
        let Some(server) = self.world().server.upgrade() else {
            return;
        };
        let stored = std::mem::take(&mut self.lock_ender_pearls().stored);
        for tag in &stored {
            let Some(dimension) = tag
                .get_string("ender_pearl_dimension")
                .and_then(|name| Identifier::try_from(name).ok())
            else {
                continue;
            };
            let dimension = dimension.to_string();
            let Some(world) = server
                .worlds
                .load()
                .iter()
                .find(|world| world.dimension.minecraft_name == dimension)
                .cloned()
            else {
                warn!(
                    "Trying to load ender pearl without level ({dimension}) being loaded, skipping"
                );
                continue;
            };
            let Some(pearl) = load_entity_from_nbt(tag, Vector3::default(), &world) else {
                warn!("Failed to spawn player ender pearl in level ({dimension}), skipping");
                continue;
            };
            let mut entities = self_and_passengers(&pearl).into_iter();
            let Some(root) = entities.next() else {
                continue;
            };
            root.init_data_tracker();
            if !world.add_entity_silent(root) {
                warn!("Failed to spawn player ender pearl in level ({dimension}), skipping");
                continue;
            }
            for passenger in entities {
                passenger.init_data_tracker();
                world.add_entity_silent(passenger);
            }
            world.place_ender_pearl_ticket(pearl.get_entity().chunk_pos.load());
            if let Some(thrown) = pearl.cast_any().downcast_ref::<EnderPearlEntity>()
                && thrown.thrown.owner.uuid() == Some(self.gameprofile.id)
            {
                self.register_ender_pearl(pearl.get_entity().entity_uuid);
            }
        }
    }
}
