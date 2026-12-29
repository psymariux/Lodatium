#[allow(clippy::wildcard_imports)]
use super::*;
use lodatium_util::version::JavaMinecraftVersion;

impl JavaClient {
    #[expect(clippy::too_many_lines)]
    pub fn handle_interact(
        &self,
        player: &Arc<Player>,
        interact: &SInteract,
        server: &Arc<Server>,
    ) {
        if !player.has_client_loaded() {
            return;
        }
        player.update_last_action_time();
        let entity_id = interact.entity_id;

        let sneaking = interact.sneaking;
        let player_entity = &player.get_entity();
        if player_entity.is_sneaking() != sneaking {
            player_entity.set_sneaking(sneaking);
        }
        let Ok(action) = ActionType::try_from(interact.r#type.0) else {
            self.try_kick(&TextComponent::text("Invalid action type"));
            return;
        };

        // Resolve the target entity for the event
        let world = player_entity.world.load_full();
        let player_target = world.get_player_by_id(entity_id.0);
        let target: Option<Arc<dyn EntityBase>> = player_target
            .as_ref()
            .map(|p| Arc::clone(p) as Arc<dyn EntityBase>)
            .or_else(|| world.get_entity_or_part(entity_id.0));

        if let Some(target) = target {
            if !player.can_interact_with_entity(target.as_ref(), 1.0) {
                return;
            }
            if player.gamemode.load() == GameMode::Spectator {
                if !player.allows_camera_change(Some(entity_id.0)) {
                    return;
                }
                player.camera_target_id.store(Some(entity_id.0));
                player.try_send_client_packet(&CSetCamera::new(entity_id));
                return;
            }
            send_cancellable_blocking! {{
                server;
                PlayerInteractEntityEvent::new(
                    player,
                    Arc::clone(&target),
                    action,
                    interact.target_position,
                    sneaking,
                );

                'after: {
                    if event.target.get_entity().is_removed() {
                        return;
                    }
                    match event.action {
                        ActionType::Attack => {
                            let config = &server.advanced_config.pvp;
                            if !config.enabled {
                                return;
                            }

                            if entity_id.0 == player.entity_id() {
                                self.try_kick(&TextComponent::translate_cross(translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, []));
                                return;
                            }

                            if let Some(player_victim) = &player_target {
                                if player_victim.living_entity.health.load() <= 0.0 {
                                    return;
                                }
                                if config.protect_creative
                                    && player_victim.gamemode.load() == GameMode::Creative
                                {
                                    world
                                        .play_sound(
                                            Sound::EntityPlayerAttackNodamage,
                                            SoundCategory::Players,
                                            &player_victim.position(),
                                        )
                                        ;
                                    return;
                                }
                            }
                            player.attack(&event.target);
                        }
                        ActionType::Interact | ActionType::InteractAt => {
                            if event.action == ActionType::InteractAt
                                && let Some(pos) = interact.target_position
                            {
                                let mut at_event = crate::plugin::api::events::player::player_interact_at_entity::PlayerInteractAtEntityEvent::new(
                                    player.clone(),
                                    entity_id.0,
                                    pos.x,
                                    pos.y,
                                    pos.z,
                                    u8::from(interact.hand.map_or(0, |h| h.0) != 0),
                                );
                                at_event = server.plugin_manager.fire_blocking(server, at_event);
                                if at_event.cancelled {
                                    return;
                                }
                            }
                            let packet_hand = interact.hand.map_or(0, |hand| hand.0);
                            let Ok(hand) = lodatium_util::Hand::from_packet_id(packet_hand) else {
                                return;
                            };
                            let mut stack = player.inventory().get_stack_in_hand(hand);
                            let group = stack
                                .get_use_cooldown()
                                .and_then(|c| c.cooldown_group.clone())
                                .unwrap_or_else(|| stack.item.registry_key.to_string());
                            if player.is_on_cooldown(&group) {
                                return;
                            }
                            let before = stack.clone();
                            let single_packet_interact =
                                self.version.load() >= JavaMinecraftVersion::V_26_1;
                            if event.action == ActionType::InteractAt {
                                let at_interaction = event.target.interact_at(
                                    player,
                                    &mut stack,
                                    hand,
                                    interact.target_position.unwrap_or_default(),
                                );
                                if let Some(interacted) = at_interaction {
                                    if interacted || !stack.are_equal(&before) {
                                        player.trigger_interacted_with_entity(
                                            event.target.get_entity(),
                                            &before,
                                        );
                                    }
                                    let changed = !stack.are_equal(&before);
                                    player.inventory().set_stack_in_hand(hand, stack);
                                    if changed {
                                        player.sync_inventory_to_client();
                                    }
                                    return;
                                }
                                if !single_packet_interact {
                                    return;
                                }
                            }
                            let uses_interact_at = event.target.uses_interact_at();
                            let native_interaction = if uses_interact_at {
                                None
                            } else {
                                event.target.interact_with_hand(player, &mut stack, hand)
                            };
                            let mut interacted = native_interaction.unwrap_or_else(|| {
                                if uses_interact_at {
                                    false
                                } else {
                                    event.target.interact(player, &mut stack)
                                }
                            });
                            let item_id = before.item.id;
                            if !interacted {
                                interacted = server
                                    .item_registry
                                    .use_on_entity(&mut stack, player, event.target.clone());
                            }
                            if interacted || !stack.are_equal(&before) {
                                player.trigger_interacted_with_entity(
                                    event.target.get_entity(),
                                    &before,
                                );
                            }
                            let changed = !stack.are_equal(&before);
                            if native_interaction.is_none() && changed {
                                player.increment_stat(StatisticCategory::Used, item_id as i32, 1);
                                if before.is_damageable() && stack.is_empty() {
                                    player.increment_stat(
                                        StatisticCategory::Broken,
                                        item_id as i32,
                                        1,
                                    );
                                    player.world().send_entity_status(
                                        player.get_entity(),
                                        crate::entity::equipment_break_status(
                                            &crate::entity::hand_equipment_slot(hand),
                                        ),
                                        ActorEventID::None,
                                    );
                                }
                            }
                            player.inventory().set_stack_in_hand(hand, stack);
                            if changed {
                                player.sync_inventory_to_client();
                            }
                        }
                    }
                }
            }}
        } else {
            // Entity not found
            send_cancellable_blocking! {{
                server;
                PlayerInteractUnknownEntityEvent::new(player, entity_id.0, action);

                'after: {
                    if event.action == ActionType::Attack {
                        error!(
                            "Player id {} interacted with entity id {}, which was not found.",
                            player.entity_id(),
                            event.entity_id
                        );
                        self.try_kick(&TextComponent::translate_cross(translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, translation::java::MULTIPLAYER_DISCONNECT_INVALID_ENTITY_ATTACKED, []));
                    }
                }
            }}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::Entity;
    use crate::entity::ai::test_support::{java_sound_recipient, server as test_server};
    use crate::entity::decoration::armor_stand::ArmorStandEntity;
    use crate::entity::vehicle::boat::BoatEntity;
    use lodatium_data::data_component_impl::EquipmentSlot;
    use lodatium_data::dimension::Dimension;
    use lodatium_data::entity::EntityType;
    use lodatium_data::item::Item;
    use lodatium_data::item_stack::ItemStack;
    use lodatium_util::Hand;
    use lodatium_util::math::vector3::Vector3;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pre_26_1_interact_at_and_interact_do_not_double_swap_armor_stand()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "StandPre26")?;
        let client = player.client.java().ok_or("missing java client")?;
        client.version.store(JavaMinecraftVersion::V_1_21_11);
        player.set_client_loaded(true);
        player.gamemode.store(GameMode::Survival);

        let stand = Arc::new(ArmorStandEntity::new(Entity::new(
            world.clone(),
            player.position() + Vector3::new(1.0, 0.0, 0.0),
            &EntityType::ARMOR_STAND,
        )));
        let stand_id = stand.get_entity().entity_id;
        assert!(world.spawn_entity(stand.clone()));

        player
            .inventory()
            .set_stack_in_hand(Hand::Right, ItemStack::new(1, &Item::DIAMOND_CHESTPLATE));

        let interact_at = SInteract {
            entity_id: VarInt(stand_id),
            r#type: VarInt(ActionType::InteractAt as i32),
            target_position: Some(Vector3::new(0.0, 1.2, 0.0)),
            hand: Some(VarInt(0)),
            sneaking: false,
        };
        let interact = SInteract {
            entity_id: VarInt(stand_id),
            r#type: VarInt(ActionType::Interact as i32),
            target_position: None,
            hand: Some(VarInt(0)),
            sneaking: false,
        };
        client.handle_interact(&player, &interact_at, &server);
        client.handle_interact(&player, &interact, &server);

        let chest = stand
            .get_living_entity()
            .ok_or("missing living entity")?
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&EquipmentSlot::CHEST);
        assert_eq!(chest.item.id, Item::DIAMOND_CHESTPLATE.id);
        assert!(player.inventory().get_stack_in_hand(Hand::Right).is_empty());

        server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn v26_4_single_interact_at_boards_boat_and_dresses_armor_stand()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "Stand26")?;
        let client = player.client.java().ok_or("missing java client")?;
        client.version.store(JavaMinecraftVersion::V_26_4);
        player.set_client_loaded(true);
        player.gamemode.store(GameMode::Survival);

        let stand = Arc::new(ArmorStandEntity::new(Entity::new(
            world.clone(),
            player.position() + Vector3::new(1.0, 0.0, 0.0),
            &EntityType::ARMOR_STAND,
        )));
        let stand_id = stand.get_entity().entity_id;
        assert!(world.spawn_entity(stand.clone()));
        player
            .inventory()
            .set_stack_in_hand(Hand::Right, ItemStack::new(1, &Item::DIAMOND_CHESTPLATE));
        client.handle_interact(
            &player,
            &SInteract {
                entity_id: VarInt(stand_id),
                r#type: VarInt(ActionType::InteractAt as i32),
                target_position: Some(Vector3::new(0.0, 1.2, 0.0)),
                hand: Some(VarInt(0)),
                sneaking: false,
            },
            &server,
        );
        let chest = stand
            .get_living_entity()
            .ok_or("missing living entity")?
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&EquipmentSlot::CHEST);
        assert_eq!(chest.item.id, Item::DIAMOND_CHESTPLATE.id);
        assert!(player.inventory().get_stack_in_hand(Hand::Right).is_empty());

        let boat = Arc::new(BoatEntity::new(Entity::new(
            world.clone(),
            player.position() + Vector3::new(0.0, 0.0, 1.0),
            &EntityType::OAK_BOAT,
        )));
        let boat_id = boat.get_entity().entity_id;
        assert!(world.spawn_entity(boat.clone()));
        client.handle_interact(
            &player,
            &SInteract {
                entity_id: VarInt(boat_id),
                r#type: VarInt(ActionType::InteractAt as i32),
                target_position: Some(Vector3::new(0.0, 0.2, 0.0)),
                hand: Some(VarInt(0)),
                sneaking: false,
            },
            &server,
        );
        assert!(boat.get_entity().has_passenger(player.entity_id()));

        server.shutdown().await;
        Ok(())
    }
}
