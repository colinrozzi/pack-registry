//! pack-registry, from a host: run the app, and talk to its packs core.
//!
//! [`App::run`] starts a Theater runtime (runtime.rs) and the root actor in it, which spawns the app's node
//! and packs core as its children. The commands and the tests are this host: they call the core through
//! [`App`].
//!
//! ```ignore
//! let app = pack_registry::App::run(Options::new(home, ntwk_syncer::free_address()?)).await?;
//! let packs = app.start("packs").await?;
//! ```

pub mod names;
pub mod runtime;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::pack_bridge::{Value, ValueType};
use packs_bytes::{sha256, PIECE};

/// Where packs cores on this machine list themselves, to find each other: `$NTWK_PEERS/packs`
pub fn default_peers_dir() -> PathBuf {
    ntwk_syncer::default_peers_dir().join("packs")
}

/// A key that may release a pack
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Publisher {
    pub pack: String,
    pub key: String,
}

/// A packs ntwk
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Packs {
    pub id: String,
    pub name: String,
    /// its creator, who says who may release what, and may release anything
    pub author: String,
    pub publishers: Vec<Publisher>,
    /// how many of its members make a tag final (0: it has none), and their nodes' keys
    pub quorum: u32,
    pub members: Vec<String>,
    /// the members' accepting ntwks, in the same order: [`App::events`] lists what's here of each
    pub accepting: Vec<String>,
    /// how many events count so far
    pub events: u32,
    /// and how much is here of its members' accepting ntwks
    pub accepts: u32,
    /// false while it's being followed and hasn't arrived
    pub here: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Release {
    pub id: String,
    /// the packs ntwk it's in
    pub ntwk: String,
    pub author: String,
    pub pack: String,
    pub version: String,
    /// `module` or `actor`
    #[serde(rename = "type")]
    pub kind: String,
    /// the sha256 of its bytes, and of each piece of them in turn
    pub hash: String,
    pub pieces: Vec<String>,
    /// an actor's: its Theater manifest, without its name, version and package
    pub manifest: String,
    /// one line on what the pack is, or ""
    pub description: String,
    /// when its author says it was released, in ms since 1970, or 0. In JSON it's text, or null
    #[serde(serialize_with = "as_text")]
    pub time: u64,
    /// its version was released as something else too, so it goes by its hash only
    pub clashes: bool,
}

/// A tag of a pack that stands: what it means now, or one that isn't final, and that none of its others follows
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Tag {
    pub id: String,
    pub ntwk: String,
    pub author: String,
    pub pack: String,
    pub tag: String,
    /// the release it names: its event, its version, and the sha256 of its bytes
    pub release: String,
    pub version: String,
    pub hash: String,
    /// enough members accepted it
    #[serde(rename = "final")]
    pub is_final: bool,
}

/// A signed event, whether or not it counts
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    pub author: String,
    /// `packs`, `publisher`, `remove`, `release`, `tag`; `accepting` or `accept` in a member's ntwk
    pub kind: String,
    /// when its author says it was written, in ms since 1970, or 0
    pub time: u64,
    pub parents: Vec<String>,
    /// its whole body
    pub says: String,
}

/// Some of a ntwk's events, in the order this node stored them
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub events: Vec<Event>,
    /// where the next page starts after
    pub last: u64,
    pub more: bool,
}

/// A time in ms since 1970 as text, if it is one
pub fn when(ms: u64) -> Option<String> {
    let at = i64::try_from(ms).ok().filter(|ms| *ms > 0)?;
    Some(chrono::DateTime::from_timestamp_millis(at)?.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn as_text<S: serde::Serializer>(ms: &u64, to: S) -> Result<S::Ok, S::Error> {
    serde::Serialize::serialize(&when(*ms), to)
}

/// How far a fetch is
#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub have: u32,
    pub pieces: u32,
    /// once all of it is here
    pub release: Option<Release>,
}

/// A core this one is connected to
#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    /// empty until it has proved it
    pub key: String,
    /// the ids of the packs ntwks synced with it
    pub ntwks: Vec<String>,
}

/// Who an event can be signed as, besides you: `--as <name>`. Only what's written is signed with
/// their key; the node is yours whoever writes, and proves itself with `ntwk-me`
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Identity {
    /// this machine's agent runner, for one of its agents. A runner makes its key: with none here
    /// there's no runner, and a new key would be nobody's
    Runner,
    /// the session that hands out your agents' work. Its key is made the first time it's asked for
    Coordinator,
}

impl Identity {
    pub fn named(name: &str) -> Option<Identity> {
        match name {
            "runner" => Some(Identity::Runner),
            "coordinator" => Some(Identity::Coordinator),
            _ => None,
        }
    }

    /// Its key's name, among yours
    pub fn key_name(self) -> &'static str {
        match self {
            Identity::Runner => "ntwk-runner",
            Identity::Coordinator => "ntwk-coordinator",
        }
    }
}

/// What to run
pub struct Options {
    /// the app's files: packs' bytes in `home/bytes`, which every app with this home shares, and its node's
    /// store in `home/node`
    pub home: PathBuf,
    /// your keys ([`ntwk_host::default_keys`])
    pub keys: PathBuf,
    /// where the core syncs. On port 0 (any free one) no other core can be told where it is, so it
    /// isn't listed: it connects to the ones that are ([`UNLISTED`])
    pub sync: String,
    /// where the cores on this machine list themselves (none: not listed, and finding no one)
    pub peers_dir: Option<PathBuf>,
    /// who it writes as, if not as you
    pub identity: Option<Identity>,
}

impl Options {
    /// Your keys, listed in [`default_peers_dir`]
    pub fn new(home: impl Into<PathBuf>, sync: String) -> Self {
        Options { home: home.into(), keys: ntwk_host::default_keys(), sync, peers_dir: Some(default_peers_dir()), identity: None }
    }
}

/// Where a core syncs that others needn't find: any free port, unlisted. For an app that's gone
/// again soon, as every core keeps trying the addresses it has found
pub const UNLISTED: &str = "127.0.0.1:0";

/// How often an unlisted core looks for others
const LOOK: Duration = Duration::from_secs(1);

/// How long nothing new must arrive for [`App::caught_up`], and the longest it waits for that
const QUIET: Duration = Duration::from_millis(500);
const PATIENCE: Duration = Duration::from_secs(5);

/// How many homes [`App::run_spare`] tries
const SPARES: u32 = 1000;

/// A node's folder is one app's at a time: its node reads its store once, at start, and then only adds to
/// it. None: another app has it. The lock goes with the file, however the process ends
fn lock(home: &Path) -> Result<Option<File>, String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let path = home.join("lock");
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// The addresses listed in a peers folder
fn listed(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok()).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

/// Tell the root of every core listed in `dir`: it connects to the ones new to it
async fn meet(root: &ActorHandle, dir: &Path) {
    for address in listed(dir) {
        let _ = runtime::call(root, "ntwk:packs/peers.add-peer", vec![s(&address)]).await;
    }
}

/// A task that ends with its owner
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The app, running. Dropping it takes it out of the peers folder
pub struct App {
    runtime: runtime::Runtime,
    root: ActorHandle,
    key: String,
    identity: Option<Identity>,
    sync: String,
    _discovery: ntwk_syncer::Discovery,
    _looking: Option<Task>,
    _lock: File,
}

impl App {
    pub async fn run(opts: Options) -> Result<App, String> {
        match lock(&opts.home)? {
            Some(l) => App::run_locked(&opts, &opts.home, l, true).await,
            None => Err(format!("{} is in use by another pack-registry", opts.home.display())),
        }
    }

    /// Run beside the app that has this home, if one does: with a node of its own, the first that no other
    /// app is using of `spare/1`, `spare/2`, ... in it. Its store is kept for whoever is next. What its
    /// actors log isn't shown
    pub async fn run_spare(opts: Options) -> Result<App, String> {
        for n in 1..=SPARES {
            let spare = opts.home.join("spare").join(n.to_string());
            if let Some(l) = lock(&spare)? {
                return App::run_locked(&opts, &spare, l, false).await;
            }
        }
        Err(format!("every node in {} is in use", opts.home.join("spare").display()))
    }

    /// `own` is in the home, or is it: what this app shares with no other
    async fn run_locked(opts: &Options, own: &Path, lock: File, logs: bool) -> Result<App, String> {
        if opts.identity == Some(Identity::Runner) {
            // asking for a key makes it, and a new one would be no runner's
            let key = opts.keys.join("ntwk-runner.key");
            if !key.exists() {
                return Err(format!("no runner's key here: a runner makes one, {}", key.display()));
            }
        }
        let also = opts.identity.map(Identity::key_name);
        let full = |p: &Path| std::fs::canonicalize(p).map_err(|e| format!("{}: {e}", p.display()));
        let (home, own) = (full(&opts.home)?, full(own)?);
        let listen = vec![opts.sync.clone()];
        let runtime = runtime::start(&home, &opts.keys, listen.clone(), logs)?;
        let root = runtime.spawn_root(&home, listen, also).await?;
        let folder = |p: PathBuf| s(&p.to_string_lossy());
        let setup = vec![folder(own.join("node")), folder(home.join("bytes")), s(&opts.sync), s(also.unwrap_or("")), s(ntwk_host::NODE_MANIFEST)];
        runtime::call(&root, "ntwk:packs/app.setup", setup).await?;
        let unlisted = opts.sync.ends_with(":0");
        let list_in = if unlisted { None } else { opts.peers_dir.clone() };
        let discovery = ntwk_syncer::discover(root.clone(), "ntwk:packs/peers", opts.sync.clone(), list_in)?;
        let looking = match opts.peers_dir.clone().filter(|_| unlisted) {
            Some(dir) => {
                // once now, so whoever is up is connected to by the time this answers
                meet(&root, &dir).await;
                let root = root.clone();
                Some(Task(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(LOOK).await;
                        meet(&root, &dir).await;
                    }
                })))
            }
            None => None,
        };
        let mut app = App { runtime, root, key: String::new(), identity: opts.identity, sync: opts.sync.clone(), _discovery: discovery, _looking: looking, _lock: lock };
        app.key = text(app.call("me", vec![]).await?);
        Ok(app)
    }

    /// The core the root is running now
    pub async fn core(&self) -> Result<(TheaterId, ActorHandle), String> {
        let id = text(runtime::call(&self.root, "ntwk:packs/app.core", vec![]).await?);
        let id = TheaterId::parse(&id).map_err(|e| e.to_string())?;
        Ok((id, self.runtime.handle(id).await?))
    }

    async fn call(&self, f: &str, args: Vec<Value>) -> Result<Value, String> {
        let (_, core) = self.core().await?;
        ntwk_host::call(&core, &format!("ntwk:packs/core.{f}"), args).await
    }

    /// The runtime, for a test that reaches into it
    pub fn runtime(&self) -> &runtime::Runtime {
        &self.runtime
    }

    /// My key: who I write as (unless as another [`Identity`]), and how my nodes know each other
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Where it syncs
    pub fn listen(&self) -> &str {
        &self.sync
    }

    pub async fn ntwks(&self) -> Result<Vec<Packs>, String> {
        let v = self.call("ntwks", vec![]).await?;
        let publishers = |p: &Value| items(field(p, "publishers")).iter().map(|x| Publisher { pack: string(field(x, "pack")), key: string(field(x, "key")) }).collect();
        Ok(items(Some(&v))
            .iter()
            .map(|p| Packs {
                id: string(field(p, "id")),
                name: string(field(p, "name")),
                author: string(field(p, "author")),
                publishers: publishers(p),
                quorum: u32_of(field(p, "quorum")),
                members: items(field(p, "members")).iter().map(|m| string(Some(m))).collect(),
                accepting: items(field(p, "accepting")).iter().map(|o| string(Some(o))).collect(),
                accepts: u32_of(field(p, "accepts")),
                events: u32_of(field(p, "events")),
                here: is(field(p, "here")),
            })
            .collect())
    }

    /// A packs ntwk's releases, by pack and then in order
    pub async fn releases(&self, ntwk: &str) -> Result<Vec<Release>, String> {
        let v = self.call("releases", vec![s(ntwk)]).await?;
        Ok(items(Some(&v)).iter().map(release).collect())
    }

    /// Its tags that stand, by pack and tag: first the final one, if there is one
    pub async fn tags(&self, ntwk: &str) -> Result<Vec<Tag>, String> {
        let v = self.call("tags", vec![s(ntwk)]).await?;
        Ok(items(Some(&v))
            .iter()
            .map(|t| Tag {
                id: string(field(t, "id")),
                ntwk: string(field(t, "ntwk")),
                author: string(field(t, "author")),
                pack: string(field(t, "pack")),
                tag: string(field(t, "tag")),
                release: string(field(t, "release")),
                version: string(field(t, "version")),
                hash: string(field(t, "hash")),
                is_final: is(field(t, "final")),
            })
            .collect())
    }

    /// The events of a packs ntwk this node holds, or of a member's accepting one ([`Packs::accepting`]), whether they
    /// count or not: at most `limit` of those after a position (0: from the start), which the last page's `last` is
    pub async fn events(&self, ntwk: &str, after: u64, limit: u32) -> Result<Page, String> {
        let v = self.call("events", vec![s(ntwk), Value::U64(after), Value::U32(limit)]).await?;
        let events = items(field(&v, "events")).iter().map(|e| Event {
            id: string(field(e, "id")),
            author: string(field(e, "author")),
            kind: string(field(e, "kind")),
            time: u64_of(field(e, "time")),
            parents: items(field(e, "parents")).iter().map(|p| string(Some(p))).collect(),
            says: string(field(e, "says")),
        });
        Ok(Page { events: events.collect(), last: u64_of(field(&v, "last")), more: is(field(&v, "more")) })
    }

    /// Start a packs ntwk: answers its id. Its tags are final once `quorum` of the `members` accept them, nodes by
    /// their keys (0: the least that's more than half). With none it can't have tags
    pub async fn start(&self, name: &str, members: &[String], quorum: u32) -> Result<String, String> {
        let members = members.iter().map(|m| s(m)).collect();
        self.call("start", vec![s(name), list(ValueType::String, members), Value::U32(quorum), self.writes_with()]).await.map(text)
    }

    /// Have a tag of a pack name this version, from now on. Answers the event's id: it's final once enough
    /// members have accepted it
    pub async fn tag(&self, ntwk: &str, pack: &str, tag: &str, version: &str) -> Result<String, String> {
        self.call("tag", vec![s(ntwk), s(pack), s(tag), s(version), self.writes_with()]).await.map(text)
    }

    /// As a packs ntwk's creator, let a key release a pack, or no longer (`may`)
    pub async fn publisher(&self, ntwk: &str, pack: &str, key: &str, may: bool) -> Result<String, String> {
        self.call(if may { "publisher" } else { "remove" }, vec![s(ntwk), s(pack), s(key), self.writes_with()]).await.map(text)
    }

    /// Keep a pack's bytes here, for whoever asks for them. Answers the hash of each piece
    pub async fn keep(&self, data: &[u8]) -> Result<Vec<String>, String> {
        let mut pieces = Vec::new();
        for piece in data.chunks(PIECE) {
            pieces.push(text(self.call("keep", vec![Value::Bytes(piece.to_vec())]).await?));
        }
        Ok(pieces)
    }

    /// Release a pack: keep its bytes here, and write the event. Answers its id. Without a `description` it has the
    /// one of the pack's last release, and with "" none
    #[allow(clippy::too_many_arguments)]
    pub async fn publish(&self, ntwk: &str, pack: &str, version: &str, kind: &str, data: &[u8], manifest: &str, description: Option<&str>) -> Result<String, String> {
        let pieces = self.keep(data).await?.iter().map(|p| s(p)).collect();
        let description = Value::Option { inner_type: ValueType::String, value: description.map(|d| Box::new(s(d))) };
        self.call("release", vec![s(ntwk), s(pack), s(version), s(kind), list(ValueType::String, pieces), s(manifest), description, self.writes_with()]).await.map(text)
    }

    /// Sync a packs ntwk from whoever has it
    pub async fn follow(&self, ntwk: &str) -> Result<(), String> {
        self.call("follow", vec![s(ntwk)]).await.map(|_| ())
    }

    /// Ask for what's missing of a pack (`pack:<name>@<version>`, `pack:<name>:<tag>` or `pack:sha256:<hex>`), and
    /// answer how far it is: ask again until it has the release. `ntwk` is "" for the one there is
    pub async fn fetch(&self, ntwk: &str, name: &str) -> Result<Fetched, String> {
        let v = self.call("fetch", vec![s(ntwk), s(name)]).await?;
        let got = match field(&v, "release") {
            Some(Value::Option { value: Some(r), .. }) => Some(release(r)),
            _ => None,
        };
        Ok(Fetched { have: u32_of(field(&v, "have")), pieces: u32_of(field(&v, "pieces")), release: got })
    }

    /// A release's bytes, once it's fetched
    pub async fn bytes(&self, r: &Release) -> Result<Vec<u8>, String> {
        let mut data = Vec::new();
        for p in &r.pieces {
            data.extend_from_slice(&self.call("piece", vec![s(p)]).await?.as_bytes().ok_or("a piece that isn't bytes")?);
        }
        if sha256(&data) != r.hash {
            return Err(format!("the bytes kept here aren't sha256:{}", r.hash));
        }
        Ok(data)
    }

    /// The name of the key it writes with: "" for yours
    fn writes_with(&self) -> Value {
        s(self.identity.map_or("", Identity::key_name))
    }

    /// The key it writes with: mine, or its identity's
    pub async fn author(&self) -> Result<String, String> {
        self.call("key", vec![self.writes_with()]).await.map(text)
    }

    /// The key of the node that stays up in this home, which it's named by as a member. Its folder has the key's
    /// name; it has none until it has run
    pub async fn node_key(&self, home: &Path) -> Result<String, String> {
        let path = home.join("node/key");
        let name = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}: no node has stayed up in this home yet, as `pack-registry keep` or a keeper has it", path.display()))?;
        self.call("key", vec![s(name.trim())]).await.map(text)
    }

    /// Whether another node holds this event of a packs ntwk: one with this key, or any if none. It's
    /// asked each time, and answers in its own: ask again until it's true
    pub async fn reached(&self, ntwk: &str, event: &str, key: Option<&str>) -> Result<bool, String> {
        Ok(is(Some(&self.call("reached", vec![s(ntwk), s(event), s(key.unwrap_or(""))]).await?)))
    }

    /// The cores this one is connected to
    pub async fn connected(&self) -> Result<Vec<Peer>, String> {
        let v = runtime::call(&self.root, "ntwk:packs/peers.connected", vec![]).await?;
        Ok(items(Some(&v)).iter().map(|p| Peer { key: string(field(p, "key")), ntwks: items(field(p, "ntwks")).iter().map(|x| string(Some(x))).collect() }).collect())
    }

    /// Whether this app has caught up with the others it's connected to (none, if it's connected to
    /// none): each has shown its key, every packs ntwk synced with it has arrived, and then nothing more
    /// has for a while ([`QUIET`]). The protocol doesn't say when one is in step, so quiet is the
    /// best sign there is. Gives up on that after [`PATIENCE`], but not on a core that has yet to
    /// show its key when there's no other: that may be the only one there is
    pub async fn caught_up(&self) -> Result<Option<bool>, String> {
        let start = tokio::time::Instant::now();
        let (mut last, mut since) = (None, start);
        loop {
            let peers = self.connected().await?;
            if peers.is_empty() {
                return Ok(None);
            }
            let met: Vec<Peer> = peers.iter().filter(|p| !p.key.is_empty()).cloned().collect();
            let ntwks = self.ntwks().await?;
            let here = |id: &String| ntwks.iter().any(|p| p.here && p.id == *id);
            let whole = met.len() == peers.len() && met.iter().all(|p| p.ntwks.iter().all(here));
            let any = !met.is_empty();
            let now = Some((met, ntwks));
            if now != last {
                (last, since) = (now, tokio::time::Instant::now());
            }
            if whole && since.elapsed() >= QUIET {
                return Ok(Some(true));
            }
            if any && start.elapsed() >= PATIENCE {
                return Ok(Some(false));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn add_peer(&self, address: &str) -> Result<(), String> {
        runtime::call(&self.root, "ntwk:packs/peers.add-peer", vec![s(address)]).await.map(|_| ())
    }

    pub async fn status(&self) -> Result<String, String> {
        runtime::call(&self.root, "ntwk:packs/peers.status", vec![]).await.map(text)
    }
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn list(elem_type: ValueType, items: Vec<Value>) -> Value {
    Value::List { elem_type, items }
}

fn text(v: Value) -> String {
    match v {
        Value::String(x) => x,
        other => format!("{other:?}"),
    }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

fn string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn is(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

fn u32_of(v: Option<&Value>) -> u32 {
    match v {
        Some(Value::U32(n)) => *n,
        _ => 0,
    }
}

fn u64_of(v: Option<&Value>) -> u64 {
    match v {
        Some(Value::U64(n)) => *n,
        _ => 0,
    }
}

fn release(r: &Value) -> Release {
    Release {
        id: string(field(r, "id")),
        ntwk: string(field(r, "ntwk")),
        author: string(field(r, "author")),
        pack: string(field(r, "pack")),
        version: string(field(r, "version")),
        kind: string(field(r, "kind")),
        hash: string(field(r, "hash")),
        pieces: items(field(r, "pieces")).iter().map(|p| string(Some(p))).collect(),
        manifest: string(field(r, "manifest")),
        description: string(field(r, "description")),
        time: u64_of(field(r, "time")),
        clashes: is(field(r, "clashes")),
    }
}
