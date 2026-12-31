//! The packs core's entry: see core.pact. It holds none of a packs ntwk's state (packs-rules does); it owns
//! the files, what's being sought, and the order things happen in:
//!
//! - a watch notification goes to the rules; if the sync policy changed (a packs ntwk arrived) the protocol
//!   refreshes; the new events are pushed.
//! - bytes from a peer are taken apart into frames. The ones about pieces are answered here, once the
//!   peer has proved its key; the rest go to ntwk-peers, which has the connections and has the
//!   protocol answer.
//! - a peer offers a ntwk that isn't here: it's asked for the genesis, and if that names this node a member, it's
//!   followed from then on.
//! - it's told of a store: a connection to that is its own, and ntwk-peers never hears of it. The store is asked first for a
//!   piece, and what's released here is put in it.
//!
//! The protocol calls into the rules (ntwk:sync/app) while it runs: nothing here holds state
//! across a call into another package.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use packs_bytes::{ask, bytes, is_hash, put, sha256, Do, Frame, Frames, Hash, Offered, Seeking, PIECE};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "core.pact");

/// How far a peer may ask on for a piece this node wants: to its own peers. A command's node knows only
/// this machine's, which know the others
const HOPS: u32 = 1;
/// How many ticks the store has to say it keeps what was put in it, until it's put again
const PUT_AGAIN: u32 = 30;

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "self")]
fn self_id() -> String;

#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;

#[import(module = "theater:simple/filesystem", name = "read-file")]
fn fs_read(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "write-file-durable")]
fn fs_write(path: String, content: Vec<u8>) -> Value;

#[import(module = "theater:simple/tcp", name = "connect-async")]
fn tcp_connect_async(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "set-active")]
fn tcp_set_active(conn: String, mode: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "send")]
fn tcp_send(conn: String, data: Vec<u8>) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

#[import(module = "ntwk:packs/rules", name = "setup")]
fn rules_setup(node: String, watcher: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "me")]
fn rules_me() -> String;
#[import(module = "ntwk:packs/rules", name = "key")]
fn rules_key(name: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "ntwks")]
fn rules_ntwks() -> Value;
#[import(module = "ntwk:packs/rules", name = "releases")]
fn rules_releases(ntwk: String) -> Value;
#[import(module = "ntwk:packs/rules", name = "tags")]
fn rules_tags(ntwk: String) -> Value;
#[import(module = "ntwk:packs/rules", name = "find")]
fn rules_find(ntwk: String, name: String) -> Value;
#[import(module = "ntwk:packs/rules", name = "events")]
fn rules_events(ntwk: String, after: u64, limit: u32) -> Value;
#[import(module = "ntwk:packs/rules", name = "naming")]
fn rules_naming(piece: String) -> Vec<String>;
#[import(module = "ntwk:packs/rules", name = "start")]
fn rules_start(name: String, members: Vec<String>, quorum: u32, key_name: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "publisher")]
fn rules_publisher(ntwk: String, pack: String, key: String, key_name: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "remove")]
fn rules_remove(ntwk: String, pack: String, key: String, key_name: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "release")]
#[allow(clippy::too_many_arguments)]
fn rules_release(ntwk: String, pack: String, version: String, kind: String, hash: String, pieces: Vec<String>, manifest: String, description: Value, key_name: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "tag")]
fn rules_tag(ntwk: String, pack: String, tag: String, version: String, key_name: String) -> Result<String, String>;
#[import(module = "ntwk:packs/rules", name = "follow")]
fn rules_follow(ntwk: String) -> Result<(), String>;
#[import(module = "ntwk:packs/rules", name = "offered")]
fn rules_offered() -> Vec<String>;
#[import(module = "ntwk:packs/rules", name = "syncs")]
fn rules_syncs(ntwk: String) -> bool;
#[import(module = "ntwk:packs/rules", name = "genesis")]
fn rules_genesis(ntwk: String) -> Value;
#[import(module = "ntwk:packs/rules", name = "join")]
fn rules_join(genesis: Vec<u8>) -> bool;
#[import(module = "ntwk:packs/rules", name = "held")]
fn rules_held(id: String) -> bool;
#[import(module = "ntwk:packs/rules", name = "noted")]
fn rules_noted(message: Vec<u8>) -> Value;

#[import(module = "ntwk:peers/connections", name = "setup")]
fn peers_setup(listen: String) -> Result<(), String>;
#[import(module = "ntwk:peers/connections", name = "add-peer")]
fn peers_add(address: String) -> bool;
#[import(module = "ntwk:peers/connections", name = "tick")]
fn peers_tick() -> bool;
#[import(module = "ntwk:peers/connections", name = "peers")]
fn peers_all() -> Value;
#[import(module = "ntwk:peers/connections", name = "accepted")]
fn peers_accepted(conn: String) -> Value;
#[import(module = "ntwk:peers/connections", name = "connected")]
fn peers_connected(conn: String, outcome: Value) -> Value;
#[import(module = "ntwk:peers/connections", name = "received")]
fn peers_received(conn: String, data: Vec<u8>) -> Value;
#[import(module = "ntwk:peers/connections", name = "closed")]
fn peers_closed(conn: String) -> bool;
#[import(module = "ntwk:peers/connections", name = "stored")]
fn peers_stored(events: Value) -> Value;
#[import(module = "ntwk:peers/connections", name = "refresh")]
fn peers_refresh() -> Value;
#[import(module = "ntwk:peers/connections", name = "send")]
fn peers_send(conn: String, data: Vec<u8>) -> Value;
#[import(module = "ntwk:peers/connections", name = "drop")]
fn peers_drop(conn: String, why: String) -> Value;

/// This machine's node of a store ntwk
#[derive(Default)]
struct Store {
    /// "": it was told of none
    address: String,
    /// the connection to it, and whether that's there yet
    conn: Option<String>,
    up: bool,
    /// what was put, by its hash: in how many ticks to do so again, if it hasn't said it's kept
    put: BTreeMap<String, u32>,
    /// what it keeps, by its hash: and what can't be put, which isn't tried again
    kept: BTreeSet<String>,
    cannot: BTreeSet<String>,
}

struct State {
    store: Store,
    /// what's come on each connection, and isn't a frame yet
    frames: BTreeMap<String, Frames>,
    seeking: Seeking,
    offered: Offered,
    /// the pieces read or written since this started, so known to be here and right
    kept: BTreeSet<String>,
    /// releases whose pieces are all here: whether they make its hash
    whole: BTreeMap<String, bool>,
    /// a piece came and couldn't be kept: the next fetch says so
    trouble: Option<String>,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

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

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn string(r: Result<String, String>) -> Value {
    answer(r.map(Value::String), ValueType::String)
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("packs-core: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn listed(v: Value, t: &str) -> Value {
    answer(Ok(v), ValueType::List(Box::new(ValueType::Record(t.to_string()))))
}

fn u8s(v: Option<&Value>) -> Vec<u8> {
    items(v).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect()
}

fn ready() -> Result<(), String> {
    if STATE.is_set() {
        Ok(())
    } else {
        Err("packs core: not set up".to_string())
    }
}

/// The peers that have proved their key: their connections, and the packs ntwks syncing on each
fn proved() -> BTreeMap<String, Vec<String>> {
    items(Some(&peers_all()))
        .iter()
        .filter(|p| matches!(field(p, "key"), Some(Value::Option { value: Some(_), .. })))
        .map(|p| (text(field(p, "conn")), items(field(p, "scopes")).iter().map(|x| text(Some(x))).collect()))
        .collect()
}

/// Of a peer's scopes, the packs ntwks: the others are their members' accepts
fn packs_of(peer: &Value, known: &BTreeSet<String>) -> Vec<Value> {
    items(field(peer, "scopes")).iter().filter(|x| known.contains(&text(Some(x)))).cloned().collect()
}

fn known() -> BTreeSet<String> {
    items(Some(&rules_ntwks())).iter().map(|p| text(field(p, "id"))).collect()
}

// ── connections, which are ntwk-peers' ─────────────────────────────────────

fn send(conn: &str, data: Vec<u8>) {
    if is_store(conn) {
        return to_store(conn, data);
    }
    did(&peers_send(conn.to_string(), data));
}

// ── the store ───────────────────────────────────────────────────────────────

/// The connection to the store, if there is one
fn store_conn() -> Option<String> {
    STATE.with(|st| st.store.conn.clone().filter(|_| st.store.up))
}

fn is_store(conn: &str) -> bool {
    STATE.is_set() && STATE.with(|st| st.store.conn.as_deref() == Some(conn))
}

fn to_store(conn: &str, data: Vec<u8>) {
    if let Err(e) = tcp_send(conn.to_string(), data) {
        let _ = tcp_close(conn.to_string());
        store_gone(&e);
    }
}

/// No connection to it now: the next tick makes another. What it kept is put again then, as it may have lost it
fn store_gone(why: &str) {
    let (conn, address, was_up) = STATE.with_mut(|st| {
        st.store.put.clear();
        st.store.kept.clear();
        (st.store.conn.take(), st.store.address.clone(), core::mem::take(&mut st.store.up))
    });
    if was_up {
        log(format!("packs-core: the store at {} is gone: {}", address, why));
    }
    if let Some(conn) = conn {
        forget(&conn);
    }
}

/// Connect to the store, if this isn't, and put one more release in it. Reading a pack takes a while, so no more at once
fn tend_store() {
    let (address, conn) = STATE.with(|st| (st.store.address.clone(), st.store.conn.clone()));
    if address.is_empty() {
        return;
    }
    if conn.is_none() {
        // one that isn't up is tried again, and needn't be said each time
        if let Ok(id) = tcp_connect_async(address) {
            STATE.with_mut(|st| st.store.conn = Some(id));
        }
        return;
    }
    let Some(conn) = store_conn() else { return };
    STATE.with_mut(|st| {
        st.store.put.retain(|_, ticks| {
            *ticks -= 1;
            *ticks > 0
        })
    });
    for r in released() {
        let hash = text(field(&r, "hash"));
        if STATE.with(|st| st.store.kept.contains(&hash) || st.store.put.contains_key(&hash) || st.store.cannot.contains(&hash)) {
            continue;
        }
        let pieces: Vec<String> = items(field(&r, "pieces")).iter().map(|p| text(Some(p))).collect();
        if !pieces.iter().all(|p| has_piece(p)) {
            continue;
        }
        match size_of(&hash, &pieces) {
            Ok(size) => {
                STATE.with_mut(|st| st.store.put.insert(hash.clone(), PUT_AGAIN));
                return to_store(&conn, put(&hash, size, &pieces));
            }
            Err(e) => {
                log(format!("packs-core: not putting {} in the store: {}", hash, e));
                STATE.with_mut(|st| st.store.cannot.insert(hash));
            }
        }
    }
}

/// Every release there is here
fn released() -> Vec<Value> {
    let ntwks = rules_ntwks();
    let mut all = Vec::new();
    for p in items(Some(&ntwks)) {
        if let Value::Result { value: Ok(v), .. } = rules_releases(text(field(p, "id"))) {
            all.extend_from_slice(items(Some(&v)));
        }
    }
    all
}

/// How many bytes a pack is, if its pieces, which are here, are what a store keeps: each but the last as long as one can be,
/// and all of them making its hash
fn size_of(hash: &str, pieces: &[String]) -> Result<u64, String> {
    let (mut h, mut size) = (Hash::default(), 0);
    for (n, p) in pieces.iter().enumerate() {
        let data = read_piece(p).ok_or_else(|| format!("piece {} is gone", p))?;
        if data.is_empty() || data.len() < PIECE && n + 1 < pieces.len() {
            return Err("its pieces aren't 64 KiB each".to_string());
        }
        size += data.len() as u64;
        h.add(&data);
    }
    if h.hex() != hash {
        return Err("its pieces don't make its hash".to_string());
    }
    Ok(size)
}

/// What the store said
fn from_store(conn: &str, data: &[u8]) {
    let frames = STATE.with_mut(|st| st.frames.get_mut(conn).map(|f| f.take(data)).unwrap_or_default());
    for f in frames {
        match f {
            // a piece of what was put, or of any release. It never has this node seek: the store does that itself
            Frame::Ask { hash, .. } => {
                let data = if rules_naming(hash.clone()).is_empty() { None } else { read_piece(&hash) };
                to_store(conn, bytes(&hash, &data.unwrap_or_default()));
            }
            Frame::Bytes { hash, data } => {
                let todo = STATE.with_mut(|st| st.seeking.answered(conn, &hash, data));
                do_all(todo);
                seek();
            }
            Frame::Kept { hash } => STATE.with_mut(|st| {
                st.store.put.remove(&hash);
                st.store.kept.insert(hash);
            }),
            // it speaks to every connection as to a node of its own ntwk, which this isn't
            Frame::Other(_) => {}
        }
    }
}

/// What ntwk-peers did: nothing more is sought from, or sent to, a connection it dropped
fn did(done: &Value) {
    for conn in items(field(done, "dropped")) {
        forget(&text(Some(conn)));
    }
}

fn forget(conn: &str) {
    STATE.with_mut(|st| {
        st.frames.remove(conn);
        st.seeking.closed(conn);
        st.offered.closed(conn);
    });
}

// ── bytes ───────────────────────────────────────────────────────────────────

fn write_piece(hash: &str, data: Vec<u8>) -> Result<(), String> {
    if let Value::Result { value: Err(e), .. } = fs_write(hash.to_string(), data) {
        return Err(format!("keeping {}: {:?}", hash, e));
    }
    STATE.with_mut(|st| st.kept.insert(hash.to_string()));
    Ok(())
}

/// A piece from this node's folder. One that isn't what its name says isn't here
fn read_piece(hash: &str) -> Option<Vec<u8>> {
    let data = match fs_read(hash.to_string()) {
        Value::Result { value: Ok(v), .. } => Some(u8s(Some(&v))),
        _ => None,
    };
    let right = data.filter(|d| sha256(d) == hash);
    STATE.with_mut(|st| if right.is_some() { st.kept.insert(hash.to_string()) } else { st.kept.remove(hash) });
    right
}

fn has_piece(hash: &str) -> bool {
    STATE.with(|st| st.kept.contains(hash)) || read_piece(hash).is_some()
}

/// Ask for what's wanted, and answer those whose question has come to nothing. The store is asked first: it's on this machine
fn seek() {
    let (proved, store) = (proved(), store_conn());
    // looked up before: the rules aren't to be called while this holds its state
    let wanted: BTreeMap<String, Vec<String>> = STATE
        .with(|st| st.seeking.wanted())
        .into_iter()
        .map(|hash| {
            let of = rules_naming(hash.clone());
            let peers = proved.iter().filter(|(_, ntwks)| ntwks.iter().any(|n| of.contains(n))).map(|(conn, _)| conn.clone());
            (hash, store.iter().cloned().chain(peers).collect())
        })
        .collect();
    let todo = STATE.with_mut(|st| st.seeking.next(|hash| wanted.get(hash).cloned().unwrap_or_default()));
    do_all(todo);
}

fn do_all(todo: Vec<Do>) {
    for x in todo {
        match x {
            // the store may always ask its own peers: it never asks this node on another's behalf, so that ends
            Do::Ask { conn, hash, hops } => {
                let hops = if is_store(&conn) { HOPS } else { hops };
                send(&conn, ask(&hash, hops))
            }
            Do::Keep { hash, data } => {
                if let Err(e) = write_piece(&hash, data) {
                    log(format!("packs-core: {}", e));
                    STATE.with_mut(|st| st.trouble = Some(e));
                }
            }
            Do::Answer { conn, hash, found } => {
                let data = if found { read_piece(&hash) } else { None };
                send(&conn, bytes(&hash, &data.unwrap_or_default()));
            }
            Do::Wrong { conn, hash } => log(format!("packs-core: {} sent something that isn't {}", conn, hash)),
        }
    }
}

/// Ask peers what the ntwks are that they offer and this node hasn't got
fn ask_what() {
    for conn in STATE.with(|st| st.offered.free()) {
        while let Some(ntwk) = STATE.with_mut(|st| st.offered.next(&conn)) {
            if !rules_syncs(ntwk.clone()) {
                STATE.with_mut(|st| st.offered.asking(&conn, ntwk.clone()));
                send(&conn, ask(&ntwk, 0));
                break;
            }
        }
    }
}

/// Follow a packs ntwk from now on: offer it to whoever's connected, and reach any peer that isn't yet
fn followed() {
    did(&peers_refresh());
    peers_tick();
}

/// A peer asked for a piece, or for the genesis of a ntwk this node offers. It's told only of pieces that a
/// release in a packs ntwk it syncs names
fn asked(conn: &str, ntwks: &[String], hash: &str, hops: u32) {
    if !rules_naming(hash.to_string()).iter().any(|n| ntwks.contains(n)) {
        let genesis = match rules_genesis(hash.to_string()) {
            Value::Option { value: Some(text), .. } => u8s(Some(&text)),
            _ => Vec::new(),
        };
        // sent at once, so no longer than a piece: one that is has to be followed by hand
        return send(conn, bytes(hash, if genesis.len() <= PIECE { &genesis } else { &[] }));
    }
    match read_piece(hash) {
        Some(data) => send(conn, bytes(hash, &data)),
        None if hops == 0 => send(conn, bytes(hash, &[])),
        None => {
            // no further than this node would ask for itself
            STATE.with_mut(|st| st.seeking.want_for(conn, hash, hops.min(HOPS) - 1));
            seek();
        }
    }
}

/// Whether a release's pieces, which are all here, make its hash
fn whole(id: &str, hash: &str, pieces: &[String]) -> Result<bool, String> {
    if let Some(known) = STATE.with(|st| st.whole.get(id).copied()) {
        return Ok(known);
    }
    let is = hash_of(pieces)? == hash;
    STATE.with_mut(|st| st.whole.insert(id.to_string(), is));
    Ok(is)
}

fn hash_of(pieces: &[String]) -> Result<String, String> {
    let mut h = Hash::default();
    for p in pieces {
        h.add(&read_piece(p).ok_or_else(|| format!("piece {} isn't kept here", p))?);
    }
    Ok(h.hex())
}

fn fetch_pack(ntwk: String, name: String) -> Result<Value, String> {
    ready()?;
    let found = match rules_find(ntwk, name.clone()) {
        Value::Result { value: Ok(v), .. } => *v,
        Value::Result { value: Err(e), .. } => return Err(text(Some(&e))),
        other => return Err(format!("{:?}", other)),
    };
    if let Some(e) = STATE.with_mut(|st| st.trouble.take()) {
        return Err(e);
    }
    let progress = |have: usize, of: usize, release: Option<&Value>| {
        let release = Value::Option { inner_type: ValueType::Record("release".to_string()), value: release.map(|r| Box::new(r.clone())) };
        Value::Record { type_name: "fetched".to_string(), fields: vec![("have".to_string(), Value::U32(have as u32)), ("pieces".to_string(), Value::U32(of as u32)), ("release".to_string(), release)] }
    };
    let mut why = String::new();
    // any one will do: they're of the same bytes, unless one's publisher said pieces that aren't
    for r in items(Some(&found)) {
        let pieces: Vec<String> = items(field(r, "pieces")).iter().map(|p| text(Some(p))).collect();
        let lacks: Vec<&String> = pieces.iter().filter(|p| !has_piece(p)).collect();
        if lacks.is_empty() {
            if whole(&text(field(r, "id")), &text(field(r, "hash")), &pieces)? {
                return Ok(progress(pieces.len(), pieces.len(), Some(r)));
            }
            why = format!("the pieces that release {} names don't make its hash: its publisher got them wrong", text(field(r, "id")));
            continue;
        }
        // how many it's known by now that no one has
        let nowhere = || STATE.with_mut(|st| lacks.iter().filter(|p| st.seeking.nowhere(p)).count());
        if nowhere() == 0 {
            STATE.with_mut(|st| lacks.iter().for_each(|p| st.seeking.want(p, HOPS)));
            seek();
            if nowhere() == 0 {
                return Ok(progress(pieces.len() - lacks.len(), pieces.len(), None));
            }
        }
        why = format!("no node that's up has all of {}: {} of its {} pieces are here", name, pieces.len() - lacks.len(), pieces.len());
    }
    Err(why)
}

// ── ntwk:packs/core ─────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:packs/core.me")]
fn me() -> Value {
    string(ready().map(|_| rules_me()))
}

#[export(name = "ntwk:packs/core.key")]
fn key(name: String) -> Value {
    string(ready().and_then(|_| rules_key(name)))
}

fn listed_err(e: String, t: &str) -> Value {
    answer(Err(e), ValueType::List(Box::new(ValueType::Record(t.to_string()))))
}

#[export(name = "ntwk:packs/core.ntwks")]
fn ntwks() -> Value {
    match ready() {
        Ok(()) => listed(rules_ntwks(), "packs"),
        Err(e) => listed_err(e, "packs"),
    }
}

#[export(name = "ntwk:packs/core.releases")]
fn releases(ntwk: String) -> Value {
    match ready() {
        Ok(()) => rules_releases(ntwk),
        Err(e) => listed_err(e, "release"),
    }
}

#[export(name = "ntwk:packs/core.tags")]
fn tags(ntwk: String) -> Value {
    match ready() {
        Ok(()) => rules_tags(ntwk),
        Err(e) => listed_err(e, "tag"),
    }
}

#[export(name = "ntwk:packs/core.events")]
fn events(ntwk: String, after: u64, limit: u32) -> Value {
    match ready() {
        Ok(()) => rules_events(ntwk, after, limit),
        Err(e) => answer(Err(e), ValueType::Record("page".to_string())),
    }
}

#[export(name = "ntwk:packs/core.fetch")]
fn fetch(ntwk: String, name: String) -> Value {
    answer(fetch_pack(ntwk, name), ValueType::Record("fetched".to_string()))
}

#[export(name = "ntwk:packs/core.piece")]
fn piece(hash: String) -> Value {
    let r = ready().and_then(|_| {
        let data = Some(&hash).filter(|h| is_hash(h)).and_then(|h| read_piece(h)).ok_or_else(|| format!("no piece {} is kept here", hash))?;
        Ok(Value::List { elem_type: ValueType::U8, items: data.into_iter().map(Value::U8).collect() })
    });
    answer(r, ValueType::List(Box::new(ValueType::U8)))
}

#[export(name = "ntwk:packs/core.keep")]
fn keep(data: Vec<u8>) -> Value {
    string(ready().and_then(|_| {
        if data.is_empty() || data.len() > PIECE {
            return Err(format!("a piece is 1 to {} bytes, not {}", PIECE, data.len()));
        }
        let hash = sha256(&data);
        if !has_piece(&hash) {
            write_piece(&hash, data)?;
        }
        Ok(hash)
    }))
}

#[export(name = "ntwk:packs/core.release")]
#[allow(clippy::too_many_arguments)]
fn release(ntwk: String, pack: String, version: String, kind: String, pieces: Vec<String>, manifest: String, description: Value, key_name: String) -> Value {
    string(ready().and_then(|_| {
        if let Some(bad) = pieces.iter().find(|p| !is_hash(p)) {
            return Err(format!("a piece goes by its hash, 64 hex, not {}", bad));
        }
        rules_release(ntwk, pack, version, kind, hash_of(&pieces)?, pieces, manifest, description, key_name)
    }))
}

#[export(name = "ntwk:packs/core.start")]
fn start(name: String, members: Vec<String>, quorum: u32, key_name: String) -> Value {
    string(ready().and_then(|_| rules_start(name, members, quorum, key_name)))
}

#[export(name = "ntwk:packs/core.tag")]
fn tag(ntwk: String, pack: String, tag: String, version: String, key_name: String) -> Value {
    string(ready().and_then(|_| rules_tag(ntwk, pack, tag, version, key_name)))
}

#[export(name = "ntwk:packs/core.publisher")]
fn publisher(ntwk: String, pack: String, key: String, key_name: String) -> Value {
    string(ready().and_then(|_| rules_publisher(ntwk, pack, key, key_name)))
}

#[export(name = "ntwk:packs/core.remove")]
fn remove(ntwk: String, pack: String, key: String, key_name: String) -> Value {
    string(ready().and_then(|_| rules_remove(ntwk, pack, key, key_name)))
}

#[export(name = "ntwk:packs/core.follow")]
fn follow(ntwk: String) -> Value {
    let r = ready().and_then(|_| rules_follow(ntwk));
    if r.is_ok() {
        followed();
    }
    unit(r)
}

/// Whether a peer holds an event of a packs ntwk (one with this key, or any if it's ""). The protocol
/// has no word for it, but it can be asked: a peer told of a range that differs from its own answers
/// with the ids it has there. So each is told that under the event's whole id there's nothing. One
/// that hasn't got it agrees, and says nothing; one that has it says so, for the rules to note. Ask
/// again until it's true
#[export(name = "ntwk:packs/core.reached")]
fn reached(ntwk: String, id: String, key: String) -> Value {
    let r = ready().map(|_| {
        if rules_held(id.clone()) {
            return true;
        }
        let ask = format!("range {} {} {} 0", ntwk, id, "0".repeat(64));
        for p in items(Some(&peers_all())) {
            let theirs = match field(p, "key") {
                Some(Value::Option { value: Some(k), .. }) => text(Some(k)),
                _ => continue,
            };
            let active = items(field(p, "scopes")).iter().any(|sc| text(Some(sc)) == ntwk);
            if active && (key.is_empty() || key == theirs) {
                send(&text(field(p, "conn")), format!("{}\n{}", ask.len(), ask).into_bytes());
            }
        }
        false
    });
    answer(r.map(Value::Bool), ValueType::Bool)
}

// ── ntwk:packs/peers ─────────────────────────────────────────────────────────

#[export(name = "ntwk:packs/peers.setup")]
fn setup(node: String, listen: String) -> Value {
    string((|| {
        STATE.set(State { store: Store::default(), frames: BTreeMap::new(), seeking: Seeking::default(), offered: Offered::default(), kept: BTreeSet::new(), whole: BTreeMap::new(), trouble: None });
        register()?;
        let me = rules_setup(node, self_id())?;
        peers_setup(listen.clone())?;
        log(format!("packs-core: {} syncing on {}", &me[..8], listen));
        Ok(me)
    })())
}

#[export(name = "ntwk:packs/peers.store")]
fn store(address: String) -> Value {
    unit(ready().map(|_| {
        STATE.with_mut(|st| st.store.address = address);
        tend_store();
    }))
}

#[export(name = "ntwk:packs/peers.add-peer")]
fn add_peer(address: String) -> Value {
    if ready().is_ok() {
        peers_add(address);
    }
    unit(Ok(()))
}

#[export(name = "ntwk:packs/peers.tick")]
fn tick() -> Value {
    if ready().is_ok() {
        peers_tick();
        STATE.with_mut(|st| {
            st.seeking.tick();
            st.offered.tick();
        });
        seek();
        ask_what();
        tend_store();
    }
    unit(Ok(()))
}

#[export(name = "ntwk:packs/peers.connected")]
fn connected() -> Value {
    let peers = match ready() {
        Ok(()) => peers_all(),
        Err(e) => return listed_err(e, "connected"),
    };
    let known = known();
    let all = items(Some(&peers))
        .iter()
        .map(|p| Value::Record {
            type_name: "connected".to_string(),
            fields: vec![
                (
                    "key".to_string(),
                    Value::String(match field(p, "key") {
                        Some(Value::Option { value: Some(k), .. }) => text(Some(k)),
                        _ => String::new(),
                    }),
                ),
                ("ntwks".to_string(), Value::List { elem_type: ValueType::String, items: packs_of(p, &known) }),
            ],
        })
        .collect();
    listed(Value::List { elem_type: ValueType::Record("connected".to_string()), items: all }, "connected")
}

#[export(name = "ntwk:packs/peers.status")]
fn status() -> Value {
    string(ready().map(|_| {
        let mut out = format!("key {}\n", rules_me());
        for p in items(Some(&rules_ntwks())) {
            let events = if let Some(Value::U32(n)) = field(p, "events") { *n } else { 0 };
            let here = matches!(field(p, "here"), Some(Value::Bool(true)));
            out.push_str(&format!("packs {} {} ({} events{})\n", &text(field(p, "id"))[..16], text(field(p, "name")), events, if here { "" } else { ", not here yet" }));
        }
        let known = known();
        for p in items(Some(&peers_all())) {
            let who = match field(p, "key") {
                Some(Value::Option { value: Some(k), .. }) => text(Some(k))[..8].to_string(),
                _ => "connecting".to_string(),
            };
            let dir = if matches!(field(p, "initiator"), Some(Value::Bool(true))) { "to" } else { "from" };
            out.push_str(&format!("peer {} {} syncing {} packs ntwks\n", dir, who, packs_of(p, &known).len()));
        }
        STATE.with(|st| {
            if !st.store.address.is_empty() {
                out.push_str(&format!("store {} {}, keeps {} packs of this node's\n", st.store.address, if st.store.up { "connected" } else { "not connected" }, st.store.kept.len()));
            }
        });
        out
    }))
}

// ── Theater's callbacks ─────────────────────────────────────────────────────

/// A connection from here on, if `open` says so: its frames are taken apart as they come
fn opened(conn: String, open: impl FnOnce(String) -> Value) -> Value {
    STATE.with_mut(|st| st.frames.insert(conn.clone(), Frames::default()));
    unit(match open(conn.clone()) {
        Value::Result { value: Ok(done), .. } => {
            did(&done);
            Ok(())
        }
        Value::Result { value: Err(e), .. } => {
            forget(&conn);
            Err(text(Some(&e)))
        }
        _ => Ok(()),
    })
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    opened(conn, peers_accepted)
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    peers_drop(conn, "handed over, and this actor takes none".to_string());
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-connect")]
fn on_connect(conn: String, outcome: Value) -> Value {
    if is_store(&conn) {
        let up = matches!(outcome, Value::Result { value: Ok(_), .. });
        match if up { tcp_set_active(conn.clone(), "active".to_string()) } else { Err("it isn't there".to_string()) } {
            Ok(()) => STATE.with_mut(|st| {
                st.frames.insert(conn, Frames::default());
                st.store.up = true;
            }),
            Err(e) => store_gone(&e),
        }
        return unit(Ok(()));
    }
    if matches!(outcome, Value::Result { value: Ok(_), .. }) {
        return opened(conn, |conn| peers_connected(conn, outcome));
    }
    // there's no connection, and nothing to keep for one
    peers_connected(conn, outcome);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Vec<u8>) -> Value {
    if is_store(&conn) {
        from_store(&conn, &data);
        return unit(Ok(()));
    }
    let frames = STATE.with_mut(|st| st.frames.get_mut(&conn).map(|f| f.take(&data)).unwrap_or_default());
    for f in frames {
        // whose it is, as of this frame: the last may have proved it. The protocol refuses all but the
        // handshake of one that hasn't
        let ntwks = if matches!(f, Frame::Other(_)) { None } else { proved().remove(&conn) };
        match (f, ntwks) {
            (Frame::Ask { hash, hops }, Some(ntwks)) => asked(&conn, &ntwks, &hash, hops),
            (Frame::Bytes { hash, data }, Some(_)) => {
                if let Some(genesis) = STATE.with_mut(|st| st.offered.answered(&conn, &hash, &data)) {
                    if genesis && rules_join(data) {
                        log(format!("packs-core: following {}, which names this node a member", hash));
                        followed();
                    }
                    ask_what();
                    continue;
                }
                let todo = STATE.with_mut(|st| st.seeking.answered(&conn, &hash, data));
                do_all(todo);
                seek();
            }
            (Frame::Ask { hash, hops }, None) => did(&peers_received(conn.clone(), ask(&hash, hops))),
            (Frame::Bytes { hash, data }, None) => did(&peers_received(conn.clone(), bytes(&hash, &data))),
            // a store's word, and a peer is none
            (Frame::Kept { .. }, _) => {}
            (Frame::Other(raw), _) => {
                did(&peers_received(conn.clone(), raw));
                let new = rules_offered();
                if !new.is_empty() && STATE.with(|st| st.frames.contains_key(&conn)) {
                    STATE.with_mut(|st| st.offered.offered(&conn, new));
                    ask_what();
                }
            }
        }
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    if is_store(&conn) {
        store_gone("it hung up");
        seek();
        return unit(Ok(()));
    }
    peers_closed(conn.clone());
    forget(&conn);
    seek();
    unit(Ok(()))
}


/// The node's watch: the rules place what arrived, then it's synced
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Vec<u8>) -> Value {
    if ready().is_err() {
        return unit(Ok(()));
    }
    let noted = rules_noted(message);
    if matches!(field(&noted, "policy"), Some(Value::Bool(true))) {
        did(&peers_refresh());
    }
    if let Some(events) = field(&noted, "events") {
        if !items(Some(events)).is_empty() {
            did(&peers_stored(events.clone()));
        }
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Vec<u8>) -> Value {
    answer(Ok(Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }), ValueType::Option(Box::new(ValueType::List(Box::new(ValueType::U8)))))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Vec<u8>) -> Value {
    let refuse = Value::Record {
        type_name: "channel-accept".to_string(),
        fields: vec![
            ("accepted".to_string(), Value::Bool(false)),
            ("message".to_string(), Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }),
        ],
    };
    answer(Ok(refuse), ValueType::Record("channel-accept".to_string()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-message")]
fn handle_channel_message(_id: String, _message: Vec<u8>) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-close")]
fn handle_channel_close(_id: String) -> Value {
    unit(Ok(()))
}
