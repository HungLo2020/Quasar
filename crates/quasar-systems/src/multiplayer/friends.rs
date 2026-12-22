//! Playing with a friend by name instead of an address: through the store
//! where players have an account.
//!
//! A [`Platform`] is what Quasar needs of such a store. `quasar-steam` has
//! the one for Steam, and [`PretendStore`] is for trying out menus and for
//! tests. Without any the game runs as always.
//!
//! ```
//! use quasar_runtime::prelude::*;
//! use quasar_systems::multiplayer::{friends::*, *};
//!
//! /// The buttons of a menu.
//! fn play_together(mut friends: ResMut<Friends>, mut multiplayer: ResMut<Multiplayer>) {
//!     // Friends can join from now on. `invite(None)` opens the store's own window.
//!     friends.host(&mut multiplayer);
//!     for friend in friends.list() {
//!         if friend.game.is_none() && friend.online {
//!             friends.invite(Some(friend.id));
//!         }
//!     }
//! }
//!
//! /// Someone clicked "Join game" in the store, or on an invitation.
//! fn invited(mut asked: MessageReader<WantsToJoin>, mut friends: ResMut<Friends>) {
//!     for wish in asked.read() {
//!         friends.join(wish.game);
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(FriendsPlugin::new(PretendStore::new().player("Ada")));
//! app.add_systems(Frame, invited);
//! ```
use super::{Multiplayer, MultiplayerSystems};
use quasar_ecs::prelude::*;
use quasar_net::{AnyAddr, AnyTransport, MemoryNetwork};
use quasar_runtime::{App, InputSchedule, Plugin};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The number of a game that friends can join, given by the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GameId(pub u64);

/// Somebody the player knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Friend {
    /// The store's number for them.
    pub id: u64,
    pub name: String,
    pub online: bool,
    /// The game of this kind that they are in, if one can join it.
    pub game: Option<GameId>,
}

/// What a store tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformNews {
    /// Friends can join now.
    Opened(GameId),
    /// We may join: that is who hosts.
    Found { game: GameId, host: AnyAddr },
    /// The player wants to join a game, and said so outside of ours.
    Wish(GameId),
    /// It didn't work, and why, for the player to read.
    Failed(String),
}

/// A store where players have an account and friends. All of it returns at
/// once: what comes of it is in [`news`](Self::news) later.
pub trait Platform: Send + Sync {
    /// What it is called.
    fn name(&self) -> &str;
    /// What the player is called there.
    fn player(&self) -> String;
    fn friends(&self) -> Vec<Friend>;
    /// Lets friends find the game that is hosted here, `most` with the host.
    fn open(&mut self, most: usize);
    /// Nobody can find or join it any more.
    fn close(&mut self);
    /// Invites a friend, or opens a window of the store to choose one.
    fn invite(&mut self, friend: Option<u64>);
    /// Looks who hosts a game.
    fn find(&mut self, game: GameId);
    /// A way to send messages to others of this store.
    fn line(&mut self) -> AnyTransport;
    /// What happened since the last time. Asked in each frame.
    fn news(&mut self) -> Vec<PlatformNews>;
}

/// The store that the player is signed in to (a resource).
#[derive(Resource)]
pub struct Friends {
    platform: Box<dyn Platform>,
    game: Option<GameId>,
    /// Which game we are looking for.
    looks_for: Option<GameId>,
    problem: Option<String>,
}

impl Friends {
    /// What the store is called.
    pub fn store(&self) -> &str {
        self.platform.name()
    }

    /// Everyone the player knows there, those who can be joined first.
    pub fn list(&self) -> Vec<Friend> {
        let mut all = self.platform.friends();
        all.sort_by(|a, b| {
            let order = |f: &Friend| (f.game.is_none(), !f.online);
            order(a).cmp(&order(b)).then_with(|| a.name.cmp(&b.name))
        });
        all
    }

    /// Lets friends join the game that is played here.
    pub fn host(&mut self, multiplayer: &mut Multiplayer) {
        multiplayer.name = self.platform.player();
        multiplayer.host_on(self.platform.line());
        self.problem = None;
        self.looks_for = None;
        self.platform.open(multiplayer.settings.most);
    }

    /// Invites a friend to the game that is hosted here. Without one the
    /// store shows a window to choose them.
    pub fn invite(&mut self, friend: Option<u64>) {
        self.platform.invite(friend);
    }

    /// Joins a game: that of a [`Friend`], or of a [`WantsToJoin`]. Go to
    /// the loading screen, as with [`Multiplayer::join`].
    pub fn join(&mut self, game: GameId) {
        self.problem = None;
        self.looks_for = Some(game);
        self.platform.find(game);
    }

    /// Whether it still looks for who hosts the game to join. After that
    /// [`Multiplayer::is_joining`] tells how it goes.
    pub fn is_looking(&self) -> bool {
        self.looks_for.is_some()
    }

    /// The game that is hosted here, once friends can join it.
    pub fn game(&self) -> Option<GameId> {
        self.game
    }

    /// What didn't work the last time.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }
}

/// The player chose to join a game in the store, or was invited and said
/// yes (a message). Ask whether to leave the game that is on, if one is,
/// and then [`Friends::join`].
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct WantsToJoin {
    pub game: GameId,
}

/// Lets friends find each other through a [`Platform`]. Add it after
/// [`MultiplayerPlugin`](super::MultiplayerPlugin).
pub struct FriendsPlugin(Mutex<Option<Box<dyn Platform>>>);

impl FriendsPlugin {
    pub fn new(platform: impl Platform + 'static) -> Self {
        Self(Mutex::new(Some(Box::new(platform))))
    }
}

impl Plugin for FriendsPlugin {
    fn build(&self, app: &mut App) {
        let platform = self.0.lock().expect("nobody else has it").take();
        let platform = platform.expect("a plugin is added once");
        app.insert_resource(Friends {
            platform,
            game: None,
            looks_for: None,
            problem: None,
        })
        .add_message::<WantsToJoin>()
        .add_systems(InputSchedule, hear.before(MultiplayerSystems));
    }
}

fn hear(
    mut friends: ResMut<Friends>,
    multiplayer: Option<ResMut<Multiplayer>>,
    mut wishes: MessageWriter<WantsToJoin>,
) {
    let friends = &mut *friends;
    let mut multiplayer = multiplayer;
    for news in friends.platform.news() {
        match news {
            PlatformNews::Opened(game) => friends.game = Some(game),
            PlatformNews::Found { game, host } => {
                // Unless the player thought better of it.
                if friends.looks_for == Some(game)
                    && let Some(multiplayer) = &mut multiplayer
                {
                    friends.looks_for = None;
                    if friends.game.take().is_some() {
                        friends.platform.close();
                    }
                    multiplayer.name = friends.platform.player();
                    multiplayer.join_on(friends.platform.line(), host);
                }
            }
            PlatformNews::Wish(game) => {
                wishes.write(WantsToJoin { game });
            }
            PlatformNews::Failed(why) => {
                friends.looks_for = None;
                friends.problem = Some(why);
            }
        }
    }
    let hosts = multiplayer.is_some_and(|m| m.is_host());
    if !hosts && friends.game.take().is_some() {
        friends.platform.close();
    }
}

/// A store in memory: to try out menus without an account, and for tests.
/// Clones of it are the same store.
#[derive(Clone)]
pub struct PretendStore {
    inner: Arc<Mutex<Inner>>,
    network: MemoryNetwork,
}

#[derive(Default)]
struct Inner {
    /// Name, address and news of each player.
    players: Vec<(String, usize, Vec<PlatformNews>)>,
    /// Who hosts, and how many fit in.
    games: BTreeMap<u64, (usize, usize)>,
    last: u64,
}

impl Default for PretendStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PretendStore {
    pub fn new() -> Self {
        Self::on(MemoryNetwork::new(Default::default(), 1))
    }

    /// Over a network with troubles of its own. Call its `step`.
    pub fn on(network: MemoryNetwork) -> Self {
        let inner = Arc::default();
        Self { inner, network }
    }

    /// Signs somebody in. All that are signed in are friends.
    pub fn player(&self, name: &str) -> PretendPlayer {
        let mut inner = self.inner.lock().expect("no panic");
        inner
            .players
            .push((name.to_owned(), usize::MAX, Vec::new()));
        PretendPlayer {
            store: self.clone(),
            me: inner.players.len() - 1,
        }
    }
}

/// Somebody who is signed in to a [`PretendStore`].
pub struct PretendPlayer {
    store: PretendStore,
    me: usize,
}

impl PretendPlayer {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.store.inner.lock().expect("no panic")
    }
}

impl Platform for PretendPlayer {
    fn name(&self) -> &str {
        "Pretend"
    }

    fn player(&self) -> String {
        self.inner().players[self.me].0.clone()
    }

    fn friends(&self) -> Vec<Friend> {
        let inner = self.inner();
        let game = |i: usize| {
            inner
                .games
                .iter()
                .find(|g| g.1.0 == i)
                .map(|g| GameId(*g.0))
        };
        let others = inner.players.iter().enumerate();
        others
            .filter(|(i, _)| *i != self.me)
            .map(|(i, p)| Friend {
                id: i as u64,
                name: p.0.clone(),
                online: true,
                game: game(i),
            })
            .collect()
    }

    fn open(&mut self, most: usize) {
        self.close();
        let mut inner = self.inner();
        inner.last += 1;
        let game = inner.last;
        inner.games.insert(game, (self.me, most));
        inner.players[self.me]
            .2
            .push(PlatformNews::Opened(GameId(game)));
    }

    fn close(&mut self) {
        let me = self.me;
        self.inner().games.retain(|_, g| g.0 != me);
    }

    fn invite(&mut self, friend: Option<u64>) {
        let mut inner = self.inner();
        let game = inner
            .games
            .iter()
            .find(|g| g.1.0 == self.me)
            .map(|g| GameId(*g.0));
        if let Some(game) = game
            && let Some(friend) = friend.and_then(|f| inner.players.get_mut(f as usize))
        {
            friend.2.push(PlatformNews::Wish(game));
        }
    }

    fn find(&mut self, game: GameId) {
        let mut inner = self.inner();
        let news = match inner.games.get(&game.0) {
            Some((host, _)) => PlatformNews::Found {
                game,
                host: inner.players[*host].1.into(),
            },
            None => PlatformNews::Failed("That game is over.".into()),
        };
        inner.players[self.me].2.push(news);
    }

    fn line(&mut self) -> AnyTransport {
        let line = self.store.network.endpoint();
        let mut inner = self.inner();
        inner.players[self.me].1 = line.address();
        AnyTransport::new(line)
    }

    fn news(&mut self) -> Vec<PlatformNews> {
        std::mem::take(&mut self.inner().players[self.me].2)
    }
}
