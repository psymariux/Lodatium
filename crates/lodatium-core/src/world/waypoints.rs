//! The locator bar: vanilla `ServerWaypointManager` and the connections of
//! `WaypointTransmitter`.
//!
//! Vanilla updates a waypoint from inside every position change. Here [`WaypointManager::tick`]
//! compares each tracked entity with what it last saw, so only entities that moved cost a pass
//! over their pairs.

use std::num::NonZero;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lodatium_data::attributes::Attributes;
use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
use lodatium_protocol::java::client::play::{
    CWaypoint, WaypointIcon, WaypointOperation, WaypointTarget,
};
use lodatium_util::identifier::Identifier;
use lodatium_util::math::{atan2, vector2::Vector2, vector3::Vector3};
use lodatium_util::text::color::NamedColor;
use rustc_hash::FxHashMap;

use crate::entity::{EntityBase, player::Player};
use crate::world::{World, chunks::chunker::get_view_distance};

/// `WaypointTransmitter.REALLY_FAR_DISTANCE`
const REALLY_FAR_DISTANCE: f32 = 332.0;
/// Half a degree in radians, the smallest direction change that is sent.
const AZIMUTH_STEP: f32 = 0.008_726_646;
/// A black team shows as dark gray, or it could not be seen on the bar.
const BLACK_TEAM_COLOR: i32 = 0x0030_3030;

/// `Waypoint.Icon`, saved as `locator_bar_icon`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Icon {
    /// `None` is `minecraft:default`.
    style: Option<String>,
    pub color: Option<i32>,
}

impl Icon {
    pub fn set_style(&mut self, style: String) {
        self.style = (style != WaypointIcon::DEFAULT_STYLE).then_some(style);
    }

    fn packet(&self) -> WaypointIcon<'_> {
        WaypointIcon {
            style: self.style.as_deref().unwrap_or(WaypointIcon::DEFAULT_STYLE),
            color: self.color,
        }
    }

    pub fn write_nbt(&self, nbt: &mut NbtCompound) {
        if *self == Self::default() {
            return;
        }
        let mut icon = NbtCompound::new();
        icon.put_string("style", self.packet().style.to_string());
        if let Some(color) = self.color {
            icon.put_int("color", color);
        }
        nbt.put("locator_bar_icon", NbtTag::Compound(icon));
    }

    /// A missing or malformed icon reads as the default one, like vanilla's codec.
    #[must_use]
    pub fn read_nbt(nbt: &NbtCompound) -> Self {
        Self::parse_nbt(nbt).unwrap_or_default()
    }

    fn parse_nbt(nbt: &NbtCompound) -> Option<Self> {
        let tag = nbt.get_compound("locator_bar_icon")?;
        let mut icon = Self::default();
        icon.set_style(
            Identifier::parse(tag.get_string("style")?)
                .ok()?
                .to_string(),
        );
        if let Some(color) = tag.get("color") {
            icon.color = Some(color.as_numeric_int().or_else(|| {
                // `ExtraCodecs.VECTOR3F`, channels from 0 to 1
                let [red, green, blue] = color.extract_list()? else {
                    return None;
                };
                let channel =
                    |tag: &NbtTag| Some((tag.as_numeric_float()? * 255.0).floor() as i32 as u8);
                Some(i32::from_be_bytes([
                    u8::MAX,
                    channel(red)?,
                    channel(green)?,
                    channel(blue)?,
                ]))
            })?);
        }
        Some(icon)
    }
}

/// What one receiver is told about one transmitter. The target is also the connection type.
struct Connection {
    icon: Icon,
    target: WaypointTarget,
}

/// Connections by receiver and transmitter entity id.
type Connections = FxHashMap<(i32, i32), Connection>;

impl Connection {
    /// `LivingEntity.makeWaypointConnectionWith`
    fn new(source: &dyn EntityBase, receiver: &Player) -> Option<Self> {
        let living = source.get_living_entity()?;
        if ignores(source, receiver) {
            return None;
        }
        let mut icon = living
            .locator_bar_icon
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if icon.color.is_none() {
            icon.color = team_color(source);
        }
        let entity = source.get_entity();
        let target = if is_really_far(source, receiver) {
            WaypointTarget::Azimuth(azimuth(source, receiver))
        } else if is_chunk_visible(entity.chunk_pos.load(), receiver) {
            WaypointTarget::Position(entity.block_pos.load())
        } else {
            WaypointTarget::Chunk(entity.chunk_pos.load())
        };
        Some(Self { icon, target })
    }

    fn is_broken(&self, source: &dyn EntityBase, receiver: &Player) -> bool {
        let entity = source.get_entity();
        match self.target {
            WaypointTarget::Position(last) => {
                let now = entity.block_pos.load().0;
                let moved = u64::from(last.0.x.abs_diff(now.x))
                    + u64::from(last.0.y.abs_diff(now.y))
                    + u64::from(last.0.z.abs_diff(now.z));
                moved > 1 || ignores(source, receiver)
            }
            WaypointTarget::Chunk(last) => {
                let now = entity.chunk_pos.load();
                last.x.abs_diff(now.x).max(last.y.abs_diff(now.y)) > 1
                    || ignores(source, receiver)
                    || is_chunk_visible(last, receiver)
            }
            WaypointTarget::Azimuth(_) => {
                ignores(source, receiver)
                    || is_chunk_visible(entity.chunk_pos.load(), receiver)
                    || !is_really_far(source, receiver)
            }
            WaypointTarget::Empty => true,
        }
    }

    fn update(&mut self, source: &dyn EntityBase, receiver: &Player) {
        let entity = source.get_entity();
        let target = match self.target {
            WaypointTarget::Position(_) => WaypointTarget::Position(entity.block_pos.load()),
            WaypointTarget::Chunk(_) => WaypointTarget::Chunk(entity.chunk_pos.load()),
            WaypointTarget::Azimuth(last) => {
                let angle = azimuth(source, receiver);
                if (angle - last).abs() <= AZIMUTH_STEP {
                    return;
                }
                WaypointTarget::Azimuth(angle)
            }
            WaypointTarget::Empty => return,
        };
        if target != self.target {
            self.target = target;
            self.send(WaypointOperation::Update, source, receiver);
        }
    }

    fn send(&self, operation: WaypointOperation, source: &dyn EntityBase, receiver: &Player) {
        receiver.try_send_client_packet(&CWaypoint::new(
            operation,
            source.get_entity().entity_uuid,
            self.icon.packet(),
            self.target,
        ));
    }
}

/// Whether the pair can have a connection at all right now.
fn applies(source: &dyn EntityBase, receiver: &Player) -> bool {
    receiver.entity_id() != source.get_entity().entity_id
        && receiver.world().level_info.load().game_rules.locator_bar
}

/// `createConnection`
fn create(connections: &mut Connections, source: &dyn EntityBase, receiver: &Player) {
    if !applies(source, receiver) {
        return;
    }
    let key = (receiver.entity_id(), source.get_entity().entity_id);
    if let Some(connection) = Connection::new(source, receiver) {
        connection.send(WaypointOperation::Track, source, receiver);
        connections.insert(key, connection);
    } else {
        disconnect(connections, source, receiver);
    }
}

/// `updateConnection`, or `createConnection` for a pair without one.
fn refresh(connections: &mut Connections, source: &dyn EntityBase, receiver: &Player) {
    if !applies(source, receiver) {
        return;
    }
    let key = (receiver.entity_id(), source.get_entity().entity_id);
    match connections.get_mut(&key) {
        Some(connection) if !connection.is_broken(source, receiver) => {
            connection.update(source, receiver);
        }
        _ => create(connections, source, receiver),
    }
}

fn disconnect(connections: &mut Connections, source: &dyn EntityBase, receiver: &Player) {
    let entity = source.get_entity();
    if connections
        .remove(&(receiver.entity_id(), entity.entity_id))
        .is_some()
    {
        receiver.try_send_client_packet(&CWaypoint::remove(entity.entity_uuid));
    }
}

/// `WaypointTransmitter.doesSourceIgnoreReceiver`
fn ignores(source: &dyn EntityBase, receiver: &Player) -> bool {
    // Not vanilla: a player a plugin hid must not be located.
    if source.get_player().is_some() && !receiver.can_see(&source.get_entity().entity_uuid) {
        return true;
    }
    if receiver.is_spectator() {
        return false;
    }
    if source.is_spectator() || rides(receiver, source.get_entity().entity_id) {
        return true;
    }
    let range = transmit_range(source).min(
        receiver
            .living_entity
            .get_attribute_value(&Attributes::WAYPOINT_RECEIVE_RANGE),
    );
    f64::from(distance(source, receiver)) >= range
}

/// `Entity.hasIndirectPassenger`
fn rides(receiver: &Player, vehicle_id: i32) -> bool {
    let mut vehicle = receiver.get_entity().get_vehicle();
    while let Some(ridden) = vehicle {
        if ridden.get_entity().entity_id == vehicle_id {
            return true;
        }
        vehicle = ridden.get_entity().get_vehicle();
    }
    false
}

fn transmit_range(source: &dyn EntityBase) -> f64 {
    source.get_living_entity().map_or(0.0, |living| {
        living.get_attribute_value(&Attributes::WAYPOINT_TRANSMIT_RANGE)
    })
}

fn distance(source: &dyn EntityBase, receiver: &Player) -> f32 {
    let from = source.get_entity().pos.load();
    let to = receiver.get_entity().pos.load();
    let (x, y, z) = (
        (from.x - to.x) as f32,
        (from.y - to.y) as f32,
        (from.z - to.z) as f32,
    );
    (x * x + y * y + z * z).sqrt()
}

fn is_really_far(source: &dyn EntityBase, receiver: &Player) -> bool {
    distance(source, receiver) > REALLY_FAR_DISTANCE
}

/// `ChunkTrackingView.isInViewDistance`, from where the receiver is now.
fn is_chunk_visible(chunk: Vector2<i32>, receiver: &Player) -> bool {
    let center = receiver.get_entity().chunk_pos.load();
    let view_distance = std::num::NonZeroI64::from(get_view_distance(receiver)).get();
    let x = i64::from(chunk.x.abs_diff(center.x).saturating_sub(1));
    let z = i64::from(chunk.y.abs_diff(center.y).saturating_sub(1));
    x * x + z * z < view_distance * view_distance
}

fn azimuth(source: &dyn EntityBase, receiver: &Player) -> f32 {
    let from = source.get_entity().pos.load();
    let to = receiver.get_entity().pos.load();
    // `receiver - source`, rotated clockwise by a quarter turn
    atan2(to.x - from.x, -(to.z - from.z)) as f32
}

fn team_color(source: &dyn EntityBase) -> Option<i32> {
    let world = source.get_entity().world.load();
    let name = source.get_player().map_or_else(
        || std::borrow::Cow::Owned(source.get_scoreboard_name()),
        |player| std::borrow::Cow::Borrowed(player.gameprofile.name.as_str()),
    );
    let color = world
        .scoreboard
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_entity_team(&name)?
        .color?;
    Some(if matches!(color, NamedColor::Black) {
        BLACK_TEAM_COLOR
    } else {
        let rgb = color.to_rgb();
        i32::from_be_bytes([0, rgb.red, rgb.green, rgb.blue])
    })
}

struct Receiver {
    player: Arc<Player>,
    seen: (Vector3<f64>, bool, NonZero<u8>),
}

impl Receiver {
    /// What can change this player's view of the others.
    fn look(player: &Player) -> (Vector3<f64>, bool, NonZero<u8>) {
        (
            player.get_entity().pos.load(),
            player.is_spectator(),
            get_view_distance(player),
        )
    }
}

struct Transmitter {
    entity: Arc<dyn EntityBase>,
    seen: (Vector3<f64>, bool),
    /// Only watched for players, vanilla remakes no other waypoint on a team change.
    team_color: Option<i32>,
}

impl Transmitter {
    fn look(entity: &dyn EntityBase) -> (Vector3<f64>, bool) {
        (entity.get_entity().pos.load(), entity.is_spectator())
    }

    fn player_team_color(entity: &dyn EntityBase) -> Option<i32> {
        entity.get_player()?;
        team_color(entity)
    }
}

struct State {
    receivers: Vec<Receiver>,
    transmitters: Vec<Transmitter>,
    connections: Connections,
    /// The `locator_bar` game rule at the last tick.
    locator_bar: bool,
}

impl State {
    fn track(&mut self, entity: &Arc<dyn EntityBase>) {
        let transmitter = Transmitter {
            entity: entity.clone(),
            seen: Transmitter::look(entity.as_ref()),
            team_color: Transmitter::player_team_color(entity.as_ref()),
        };
        let id = entity.get_entity().entity_id;
        match self
            .transmitters
            .iter_mut()
            .find(|other| other.entity.get_entity().entity_id == id)
        {
            Some(other) => *other = transmitter,
            None => self.transmitters.push(transmitter),
        }
        for receiver in &self.receivers {
            create(&mut self.connections, entity.as_ref(), &receiver.player);
        }
    }

    fn untrack(&mut self, entity_id: i32) {
        let Some(index) = self
            .transmitters
            .iter()
            .position(|other| other.entity.get_entity().entity_id == entity_id)
        else {
            return;
        };
        let transmitter = self.transmitters.remove(index);
        for receiver in &self.receivers {
            disconnect(
                &mut self.connections,
                transmitter.entity.as_ref(),
                &receiver.player,
            );
        }
    }

    fn add_player(&mut self, player: &Arc<Player>) {
        // Only Java clients have a locator bar packet.
        if player.client.java().is_some()
            && player
                .living_entity
                .get_attribute_value(&Attributes::WAYPOINT_RECEIVE_RANGE)
                > 0.0
        {
            self.receivers
                .retain(|other| other.player.entity_id() != player.entity_id());
            self.receivers.push(Receiver {
                player: player.clone(),
                seen: Receiver::look(player),
            });
            for transmitter in &self.transmitters {
                create(&mut self.connections, transmitter.entity.as_ref(), player);
            }
        }
        let entity: Arc<dyn EntityBase> = player.clone();
        if transmit_range(entity.as_ref()) > 0.0 {
            self.track(&entity);
        }
    }

    fn remove_player(&mut self, player: &Player) {
        if let Some(index) = self
            .receivers
            .iter()
            .position(|other| other.player.entity_id() == player.entity_id())
        {
            self.receivers.remove(index);
            for transmitter in &self.transmitters {
                disconnect(&mut self.connections, transmitter.entity.as_ref(), player);
            }
        }
        self.untrack(player.entity_id());
    }

    fn apply_range_change(&mut self, world: &World, entity_id: i32, attribute: u8) {
        if attribute == Attributes::WAYPOINT_TRANSMIT_RANGE.id {
            let Some(entity) = world.get_entity_by_id(entity_id) else {
                return;
            };
            if transmit_range(entity.as_ref()) > 0.0 {
                self.track(&entity);
            } else {
                self.untrack(entity_id);
            }
        } else if let Some(player) = world
            .players
            .load()
            .iter()
            .find(|player| player.entity_id() == entity_id)
        {
            if player
                .living_entity
                .get_attribute_value(&Attributes::WAYPOINT_RECEIVE_RANGE)
                > 0.0
            {
                self.add_player(player);
            } else {
                self.remove_player(player);
            }
        }
    }

    fn set_locator_bar(&mut self, enabled: bool) {
        self.locator_bar = enabled;
        for receiver in &self.receivers {
            for transmitter in &self.transmitters {
                let source = transmitter.entity.as_ref();
                if enabled {
                    refresh(&mut self.connections, source, &receiver.player);
                } else {
                    disconnect(&mut self.connections, source, &receiver.player);
                }
            }
        }
    }

    fn update_moved(&mut self) {
        for transmitter in &mut self.transmitters {
            let source = transmitter.entity.as_ref();
            let team_color = Transmitter::player_team_color(source);
            let seen = Transmitter::look(source);
            if team_color != transmitter.team_color {
                // `remakeConnections`
                for receiver in &self.receivers {
                    create(&mut self.connections, source, &receiver.player);
                }
            } else if seen != transmitter.seen {
                for receiver in &self.receivers {
                    refresh(&mut self.connections, source, &receiver.player);
                }
            }
            transmitter.team_color = team_color;
            transmitter.seen = seen;
        }
        for receiver in &mut self.receivers {
            let seen = Receiver::look(&receiver.player);
            if seen != receiver.seen {
                receiver.seen = seen;
                for transmitter in &self.transmitters {
                    refresh(
                        &mut self.connections,
                        transmitter.entity.as_ref(),
                        &receiver.player,
                    );
                }
            }
        }
    }
}

/// The waypoints of one world. Sending a packet only queues it, so it happens under the lock
/// and every client gets the changes in order.
pub struct WaypointManager {
    state: Mutex<State>,
    /// Range attributes that changed while entities ticked, applied by [`Self::tick`].
    range_changes: Mutex<Vec<(i32, u8)>>,
}

impl Default for WaypointManager {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                receivers: Vec::new(),
                transmitters: Vec::new(),
                connections: Connections::default(),
                locator_bar: true,
            }),
            range_changes: Mutex::new(Vec::new()),
        }
    }
}

impl WaypointManager {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A player entered the world: it starts receiving and transmitting.
    pub fn add_player(&self, player: &Arc<Player>) {
        self.state().add_player(player);
    }

    /// A player left the world.
    pub fn remove_player(&self, player: &Player) {
        self.state().remove_player(player);
    }

    /// Re-checks what one player receives, after something else than a movement changed it.
    pub fn refresh_player(&self, player: &Player) {
        let state = &mut *self.state();
        let Some(receiver) = state
            .receivers
            .iter()
            .find(|other| other.player.entity_id() == player.entity_id())
        else {
            return;
        };
        for transmitter in &state.transmitters {
            refresh(
                &mut state.connections,
                transmitter.entity.as_ref(),
                &receiver.player,
            );
        }
    }

    /// Changes an icon the way `/waypoint modify` does: untrack, change, track.
    pub fn change_icon(&self, entity: &Arc<dyn EntityBase>, change: impl FnOnce(&mut Icon)) {
        let Some(living) = entity.get_living_entity() else {
            return;
        };
        let mut state = self.state();
        state.untrack(entity.get_entity().entity_id);
        change(
            &mut living
                .locator_bar_icon
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        state.track(entity);
    }

    #[must_use]
    pub fn transmitters(&self) -> Vec<Arc<dyn EntityBase>> {
        self.state()
            .transmitters
            .iter()
            .map(|transmitter| transmitter.entity.clone())
            .collect()
    }

    pub(crate) fn range_changed(&self, entity_id: i32, attribute: u8) {
        self.range_changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((entity_id, attribute));
    }

    pub(crate) fn tick(&self, world: &World) {
        let changes = std::mem::take(
            &mut *self
                .range_changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let state = &mut *self.state();
        let locator_bar = world.level_info.load().game_rules.locator_bar;
        if locator_bar != state.locator_bar {
            state.set_locator_bar(locator_bar);
        }
        for (entity_id, attribute) in changes {
            state.apply_range_change(world, entity_id, attribute);
        }
        let removed: Vec<i32> = state
            .transmitters
            .iter()
            .filter(|transmitter| {
                transmitter.entity.get_player().is_none()
                    && transmitter.entity.get_entity().is_removed()
            })
            .map(|transmitter| transmitter.entity.get_entity().entity_id)
            .collect();
        for entity_id in removed {
            state.untrack(entity_id);
        }
        state.update_moved();
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use lodatium_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
    use lodatium_data::data_component_impl::EquipmentSlot;
    use lodatium_data::dimension::Dimension;
    use lodatium_data::effect::StatusEffect;
    use lodatium_data::entity::EntityType;
    use lodatium_data::game_rules::{GameRule, GameRuleValue};
    use lodatium_data::item::Item;
    use lodatium_data::item_stack::ItemStack;
    use lodatium_data::packet::CURRENT_MC_VERSION;
    use lodatium_data::potion::Effect;
    use lodatium_protocol::java::client::play::CKeepAlive;
    use lodatium_protocol::java::packet_decoder::TCPNetworkDecoder;
    use lodatium_protocol::{ClientPacket, MultiVersionJavaPacket};
    use lodatium_util::GameMode;
    use lodatium_util::math::position::BlockPos;
    use lodatium_world::chunk::ChunkData;
    use tokio::io::{BufReader, DuplexStream};
    use uuid::Uuid;

    use super::*;
    use crate::data::VanillaData;
    use crate::entity::ai::test_support::{java_sound_recipient, read_java_packets_through_marker};
    use crate::server::Server;
    use crate::test_support::TestServer;
    use crate::world::scoreboard::{CollisionRule, NameTagVisibility, Team};

    type TestResult = Result<(), Box<dyn Error>>;

    fn server() -> Result<TestServer, Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let basic = BasicConfiguration {
            default_level_name: directory
                .path()
                .join("world")
                .to_string_lossy()
                .into_owned(),
            allow_end: false,
            allow_chat_reports: false,
            ..Default::default()
        };
        let mut advanced = AdvancedConfiguration::default();
        advanced.update_checker.enabled = false;
        advanced.networking.bedrock.enabled = false;
        Ok(TestServer::configured(
            directory,
            Server::new(
                basic,
                advanced,
                TelemetryConfig::default(),
                VanillaData::default(),
                Vec::new(),
            ),
        )?)
    }

    /// A world with its origin chunk in memory, so nothing has to generate.
    fn world_of(server: &Server, dimension: &Dimension) -> Arc<World> {
        let world = server.get_world_from_dimension(dimension);
        world
            .level
            .loaded_chunks
            .insert(Vector2::new(0, 0), ChunkData::empty_sync(0, 0));
        world
    }

    fn at(x: f64, z: f64) -> Vector3<f64> {
        Vector3::new(x, 64.0, z)
    }

    struct Client {
        player: Arc<Player>,
        decoder: TCPNetworkDecoder<BufReader<DuplexStream>>,
    }

    impl Client {
        fn join(
            server: &Arc<Server>,
            world: &Arc<World>,
            name: &str,
            x: f64,
        ) -> Result<Self, Box<dyn Error>> {
            let (player, peer) = java_sound_recipient(server, world, name)?;
            player.get_entity().set_pos(at(x, 0.5));
            world.add_arriving_player(&player);
            Ok(Self {
                player,
                decoder: TCPNetworkDecoder::new(BufReader::new(peer)),
            })
        }

        fn move_to(&self, x: f64, z: f64) {
            self.player.get_entity().set_pos(at(x, z));
        }

        fn id(&self) -> Uuid {
            self.player.get_entity().entity_uuid
        }

        /// The waypoint packets sent since the last call.
        async fn waypoints(&mut self) -> Result<Vec<Vec<u8>>, Box<dyn Error>> {
            const MARKER: i64 = 0x7a7a;
            let java = self.player.client.java().ok_or("not a Java client")?;
            java.try_send_packet(&CKeepAlive::new(MARKER));
            let id = CWaypoint::to_id(CURRENT_MC_VERSION);
            Ok(
                read_java_packets_through_marker(&mut self.decoder, CURRENT_MC_VERSION, MARKER)
                    .await?
                    .into_iter()
                    .filter(|packet| packet.id == id)
                    .map(|packet| packet.payload.to_vec())
                    .collect(),
            )
        }
    }

    fn encoded(packet: &CWaypoint<'_>) -> Vec<u8> {
        let mut bytes = Vec::new();
        packet
            .write_packet_data(&mut bytes, &CURRENT_MC_VERSION)
            .unwrap();
        bytes
    }

    fn packet(
        operation: WaypointOperation,
        source: Uuid,
        color: Option<i32>,
        target: WaypointTarget,
    ) -> Vec<u8> {
        let icon = WaypointIcon {
            style: WaypointIcon::DEFAULT_STYLE,
            color,
        };
        encoded(&CWaypoint::new(operation, source, icon, target))
    }

    fn position(x: i32) -> WaypointTarget {
        WaypointTarget::Position(BlockPos::new(x, 64, 0))
    }

    fn chunk(x: i32) -> WaypointTarget {
        WaypointTarget::Chunk(Vector2::new(x, 0))
    }

    fn track(source: Uuid, x: i32) -> Vec<u8> {
        packet(WaypointOperation::Track, source, None, position(x))
    }

    fn untrack(source: Uuid) -> Vec<u8> {
        encoded(&CWaypoint::remove(source))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_waypoint_follows_its_player_and_changes_type_with_distance() -> TestResult {
        use WaypointOperation::{Track, Update};
        let server = server()?;
        let world = world_of(&server, &Dimension::OVERWORLD);
        let mut a = Client::join(&server, &world, "A", 0.5)?;
        let mut b = Client::join(&server, &world, "B", 10.5)?;
        world.tick(&server);
        assert_eq!(a.waypoints().await?, [track(b.id(), 10)]);
        assert_eq!(b.waypoints().await?, [track(a.id(), 0)]);
        world.tick(&server);
        assert!(a.waypoints().await?.is_empty());
        let id = b.id();
        let color = None;
        // With a view distance of 8, chunk 8 is the last one in view.
        assert_eq!(get_view_distance(&a.player).get(), 8);

        macro_rules! step {
            ($x:expr, $z:expr, $expected:expr) => {
                b.move_to($x, $z);
                world.tick(&server);
                assert_eq!(a.waypoints().await?, $expected, "at {} {}", $x, $z);
            };
        }
        let none: [Vec<u8>; 0] = [];
        step!(11.5, 0.5, [packet(Update, id, color, position(11))]);
        assert!(b.waypoints().await?.is_empty(), "A did not move");
        step!(11.7, 0.5, none);
        step!(143.5, 0.5, [track(id, 143)]);
        // A step out of view keeps the exact position, a jump does not.
        step!(144.5, 0.5, [packet(Update, id, color, position(144))]);
        step!(146.5, 0.5, [packet(Track, id, color, chunk(9))]);
        step!(150.5, 0.5, none);
        step!(162.5, 0.5, [packet(Update, id, color, chunk(10))]);
        step!(143.5, 0.5, [track(id, 143)]);
        // 332 blocks is not yet really far.
        step!(332.5, 0.5, [packet(Track, id, color, chunk(20))]);
        step!(10.5, 0.5, [track(id, 10)]);
        let west = WaypointTarget::Azimuth(-std::f32::consts::FRAC_PI_2);
        step!(332.6, 0.5, [packet(Track, id, color, west)]);
        // Less than half a degree is not sent.
        step!(400.5, 0.5, none);
        step!(400.5, 2.5, none);
        b.move_to(400.5, 40.5);
        world.tick(&server);
        let update = a.waypoints().await?;
        assert_eq!(update.len(), 1);
        assert_eq!(update[0][..18], packet(Update, id, color, west)[..18]);
        assert_eq!(update[0][update[0].len() - 5], 3, "still a direction");
        step!(332.5, 0.5, [packet(Track, id, color, chunk(20))]);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn every_reason_to_hide_a_player_untracks_its_waypoint() -> TestResult {
        let server = server()?;
        let world = world_of(&server, &Dimension::OVERWORLD);
        let nether = world_of(&server, &Dimension::THE_NETHER);
        world.set_game_rule(&GameRule::RespawnRadius, GameRuleValue::Int(0));
        let spawn = world.get_spawn_location().0.chunk_position();
        world
            .level
            .loaded_chunks
            .insert(spawn, ChunkData::empty_sync(spawn.x, spawn.y));
        let mut a = Client::join(&server, &world, "A", 0.5)?;
        let mut b = Client::join(&server, &world, "B", 10.5)?;
        world.tick(&server);
        a.waypoints().await?;
        b.waypoints().await?;
        let b_id = b.id();
        let gone = [untrack(b_id)];
        let back = [track(b_id, 10)];
        let b_player = b.player.clone();
        let living = &b_player.living_entity;

        macro_rules! hides {
            ($reason:literal, $hide:expr, $show:expr) => {
                $hide;
                world.tick(&server);
                world.tick(&server);
                assert_eq!(a.waypoints().await?, gone, $reason);
                $show;
                world.tick(&server);
                world.tick(&server);
                assert_eq!(a.waypoints().await?, back, $reason);
                b.waypoints().await?;
            };
        }
        hides!(
            "sneaking",
            living.entity.set_sneaking(true),
            living.entity.set_sneaking(false)
        );
        hides!(
            "invisibility",
            living.add_effect(Effect {
                effect_type: &StatusEffect::INVISIBILITY,
                duration: 1000,
                amplifier: 0,
                ambient: false,
                show_particles: true,
                show_icon: true,
                blend: false,
            }),
            living.remove_effect(&StatusEffect::INVISIBILITY)
        );
        let wear = |stack: ItemStack| {
            living
                .entity_equipment
                .lock()
                .unwrap()
                .put(&EquipmentSlot::HEAD, stack);
        };
        hides!(
            "carved pumpkin",
            wear(ItemStack::new(1, &Item::CARVED_PUMPKIN)),
            wear(ItemStack::EMPTY.clone())
        );
        hides!(
            "spectator",
            b_player.set_gamemode(GameMode::Spectator),
            b_player.set_gamemode(GameMode::Survival)
        );
        hides!(
            "hidden by a plugin",
            a.player.hide_player(b_id),
            a.player.show_player(b_id)
        );
        hides!(
            "game rule",
            world.set_game_rule(&GameRule::LocatorBar, GameRuleValue::Bool(false)),
            world.set_game_rule(&GameRule::LocatorBar, GameRuleValue::Bool(true))
        );
        let a_player = a.player.clone();
        let receive = |range: f64| {
            a_player
                .living_entity
                .set_attribute_base(&Attributes::WAYPOINT_RECEIVE_RANGE, range);
        };
        hides!("receive range", receive(0.0), receive(6.0e7));

        check_team_and_lifecycle(&server, &world, &nether, &mut a, &mut b).await
    }

    fn add_dark_team(world: &Arc<World>) {
        let mut scoreboard = world.scoreboard.lock().unwrap();
        scoreboard.create_team(
            &**world,
            Team {
                name: "dark".to_string(),
                display_name: lodatium_util::text::TextComponent::text("dark"),
                options: 0,
                nametag_visibility: NameTagVisibility::Always,
                collision_rule: CollisionRule::Always,
                color: Some(NamedColor::Black),
                death_message_visibility: NameTagVisibility::Always,
                player_prefix: lodatium_util::text::TextComponent::empty(),
                player_suffix: lodatium_util::text::TextComponent::empty(),
                players: Vec::new(),
            },
        );
        scoreboard.add_player_to_team(&**world, "dark", "B".to_string());
    }

    async fn check_team_and_lifecycle(
        server: &Arc<Server>,
        world: &Arc<World>,
        nether: &Arc<World>,
        a: &mut Client,
        b: &mut Client,
    ) -> TestResult {
        let (a_id, b_id) = (a.id(), b.id());
        let gone = [untrack(b_id)];
        let back = [track(b_id, 10)];
        let b_player = b.player.clone();
        // A team colour remakes the waypoint.
        add_dark_team(world);
        world.tick(server);
        let dark = |operation, color| packet(operation, b_id, color, position(10));
        assert_eq!(
            a.waypoints().await?,
            [dark(WaypointOperation::Track, Some(BLACK_TEAM_COLOR))]
        );
        // `/waypoint modify` wins over the team colour.
        let entity: Arc<dyn EntityBase> = b_player.clone();
        world
            .waypoints
            .change_icon(&entity, |icon| icon.color = Some(0x0012_3456));
        assert_eq!(
            a.waypoints().await?,
            [
                untrack(b_id),
                dark(WaypointOperation::Track, Some(0x0012_3456))
            ]
        );
        world
            .waypoints
            .change_icon(&entity, |icon| icon.color = None);
        world
            .scoreboard
            .lock()
            .unwrap()
            .remove_player_from_team(&**world, "dark", "B");
        world.tick(server);
        a.waypoints().await?;
        b.waypoints().await?;

        world.respawn_player(&b_player, false).await;
        let sent = a.waypoints().await?;
        assert_eq!(sent.first(), Some(&untrack(b_id)), "respawn");
        assert_eq!(sent.len(), 2, "respawn tracks again");
        assert_eq!(b.waypoints().await?.first(), Some(&untrack(a_id)));
        b.move_to(10.5, 0.5);
        world.tick(server);
        a.waypoints().await?;
        b.waypoints().await?;

        b_player
            .teleport_world(nether.clone(), at(0.5, 0.5), None, None)
            .await;
        assert_eq!(a.waypoints().await?, gone, "left for the nether");
        assert_eq!(b.waypoints().await?, [untrack(a_id)]);
        b_player
            .teleport_world(world.clone(), at(10.5, 0.5), None, None)
            .await;
        assert_eq!(a.waypoints().await?, back, "back from the nether");
        b.waypoints().await?;

        world.remove_player(&b_player, false).await;
        assert_eq!(a.waypoints().await?, gone, "left");
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_mob_with_a_transmit_range_has_a_waypoint_while_it_exists() -> TestResult {
        let server = server()?;
        let world = world_of(&server, &Dimension::OVERWORLD);
        let mut a = Client::join(&server, &world, "A", 0.5)?;
        let stand = crate::entity::r#type::from_type(
            &EntityType::ARMOR_STAND,
            at(5.5, 0.5),
            &world,
            Uuid::new_v4(),
        );
        stand.get_entity().set_has_no_gravity(true);
        assert!(world.add_entity_silent(stand.clone()));
        let living = stand.get_living_entity().ok_or("not living")?;
        let id = stand.get_entity().entity_uuid;
        world.tick(&server);
        assert!(a.waypoints().await?.is_empty(), "no range, no waypoint");

        living.set_attribute_base(&Attributes::WAYPOINT_TRANSMIT_RANGE, 60.0);
        stand.tick(stand.as_ref(), &server);
        world.tick(&server);
        assert_eq!(a.waypoints().await?, [track(id, 5)]);

        stand.get_entity().set_pos(at(70.5, 0.5));
        world.tick(&server);
        assert_eq!(a.waypoints().await?, [untrack(id)], "out of its range");
        stand.get_entity().set_pos(at(5.5, 0.5));
        world.tick(&server);
        assert_eq!(a.waypoints().await?, [track(id, 5)]);

        world.remove_entity(stand.as_ref());
        world.tick(&server);
        assert_eq!(a.waypoints().await?, [untrack(id)], "removed");
        assert_eq!(world.waypoints.transmitters().len(), 1);
        Ok(())
    }

    #[test]
    fn the_saved_icon_reads_like_vanillas_codec() {
        let mut icon = Icon {
            color: Some(0x0012_3456),
            ..Default::default()
        };
        icon.set_style("minecraft:bowtie".to_string());
        let mut nbt = NbtCompound::new();
        icon.write_nbt(&mut nbt);
        assert_eq!(Icon::read_nbt(&nbt), icon);

        // `ExtraCodecs.RGB_COLOR_CODEC` also takes three floats, and a bare style name.
        let mut saved = NbtCompound::new();
        saved.put_string("style", "bowtie".to_string());
        saved.put_list(
            "color",
            [1.0, 0.0, 0.5].map(NbtTag::Float).into_iter().collect(),
        );
        let mut nbt = NbtCompound::new();
        nbt.put("locator_bar_icon", NbtTag::Compound(saved));
        let read = Icon::read_nbt(&nbt);
        assert_eq!(read.packet().style, "minecraft:bowtie");
        assert_eq!(read.color, Some(0xffff_007fu32 as i32));

        assert_eq!(Icon::read_nbt(&NbtCompound::new()), Icon::default());
    }
}
