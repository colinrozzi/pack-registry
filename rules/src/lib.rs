//! A packs ntwk's rules, as a packr package: see rules.pact for the events, which of them count, and what a
//! pack's name means.
//!
//! It keeps every event this node holds, by packs ntwk. ntwk-causal hands it each once its parents have been,
//! so it judges each once, by the accepted events it descends from (`Packs::deliver`). It learns of events
//! from the node's watch only (the packs core passes each notification to `noted`), so an event this node
//! writes counts when the node has stored it, like any other. What it accepts it has ntwk-accepting write, as a
//! ntwk of this node's own.
//!
//! Ids, keys and hashes are bare hex in here, as in all this exports. They're named with their algorithm
//! in bodies, and by the node.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "rules.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Vec<u8>) -> Result<String, String>;
#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;
#[import(module = "theater:simple/timer", name = "now")]
fn clock() -> u64;
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "ntwk:client/node", name = "use")]
fn node_use(node: String) -> Result<(), String>;
#[import(module = "ntwk:client/node", name = "key")]
fn node_key(name: String) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "admit")]
fn node_admit(file: Vec<u8>) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "files")]
fn node_files(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "events")]
fn node_events(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "watch")]
fn node_watch(watcher: String, sms: Value, since: Value) -> Result<String, String>;
#[import(module = "ntwk:client/identity", name = "vouch")]
fn node_vouch(person: String) -> Result<Vec<u8>, String>;
#[import(module = "ntwk:client/identity", name = "node-key")]
fn identity_key() -> Value;
#[import(module = "ntwk:accepting/output", name = "accept")]
fn write_accepts(input: String, rules: String, events: Value) -> Result<String, String>;
#[import(module = "ntwk:accepting/output", name = "id")]
fn output(input: String, rules: String) -> Result<String, String>;
#[import(module = "ntwk:quorum/rule", name = "named")]
fn quorum_named(body: Vec<u8>) -> Value;
#[import(module = "ntwk:quorum/rule", name = "outputs")]
fn quorum_outputs(input: String, rules: String) -> Value;
#[import(module = "ntwk:accepting/output", name = "accepted")]
fn accepted_before(input: String, rules: String) -> Value;
#[import(module = "ntwk:quorum/rule", name = "final")]
fn quorum_final(input: String, rules: String) -> Value;
#[import(module = "ntwk:quorum/rule", name = "write")]
fn quorum_write(input: String, rules: String) -> Result<String, String>;
#[import(module = "ntwk:client/events", name = "read")]
fn read_event(text: Vec<u8>) -> Value;
#[import(module = "ntwk:client/events", name = "notification")]
fn notification(message: Vec<u8>) -> Value;
#[import(module = "ntwk:causal/delivery", name = "take")]
fn causal_take(ntwk: String, events: Value) -> Value;

/// The key I write with unless told another of mine, and my nodes prove themselves with
const KEY: &str = "ntwk-me";
/// These rules, as their output names them. **What counts changed? Then so must this number:** the output of
/// the old rules stays what it was, and the new ones write another
const RULES: &str = "packs 2";
/// The longest name or version, in bytes
const MAX_NAME: usize = 64;
/// The longest description, in bytes
const MAX_DESCRIPTION: usize = 200;
/// How much the events of a page say, in all, before it ends: an event can be 1 MiB
const PAGE: usize = 1 << 20;
/// What ids and hashes, and keys, are named with, outside of here
const ID: &str = "sha256:";
const ED25519: &str = "ed25519:";

// ── state ───────────────────────────────────────────────────────────────────

/// A set of accepted events of a packs ntwk, by the order this node accepted them in: a bit each. That
/// order is this node's own, so nothing but these sets may depend on it
#[derive(Clone, Default)]
struct Past(Vec<u64>);

impl Past {
    fn insert(&mut self, n: usize) {
        if self.0.len() <= n / 64 {
            self.0.resize(n / 64 + 1, 0);
        }
        self.0[n / 64] |= 1 << (n % 64);
    }

    fn has(&self, n: usize) -> bool {
        self.0.get(n / 64).is_some_and(|w| w >> (n % 64) & 1 == 1)
    }

    fn add(&mut self, other: &Past) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        self.0.iter_mut().zip(&other.0).for_each(|(a, b)| *a |= b);
    }
}

/// What an event says, if it's one of these
enum Says {
    /// and who has to agree on its tags, if it can have any
    Packs { name: String, quorum: Option<Members> },
    /// this key may release this pack, or no longer
    May { pack: String, key: String, may: bool },
    Release(Release),
    /// what this tag of a pack means from now on: a release, by its event
    Tag { pack: String, tag: String, release: String },
    Nothing,
}

/// The nodes that have to agree, by their keys, and how many of them
#[derive(Clone)]
struct Members {
    threshold: u32,
    keys: Vec<String>,
}

#[derive(PartialEq)]
struct Release {
    pack: String,
    version: String,
    kind: String,
    hash: String,
    pieces: Vec<String>,
    manifest: String,
    /// "" if it doesn't say
    description: String,
}

impl Release {
    /// Whether it's the same thing as another of its version. Which pieces its bytes are in isn't part of
    /// that: they follow from the hash, or they're wrong. Nor is how it's described
    fn same(&self, other: &Release) -> bool {
        (&self.kind, &self.hash, &self.manifest) == (&other.kind, &other.hash, &other.manifest)
    }
}

struct Ev {
    id: String,
    /// the ntwk it's in
    ntwk: String,
    author: String,
    /// when its author says it was written, in ms since 1970, or 0. It orders nothing
    time: u64,
    says: Says,
    parents: Vec<String>,
    /// once delivered: the accepted events it follows, its parents or, for one that doesn't count,
    /// what that follows. If it's accepted, its accept's parents are it and these ones' accepts
    follows: BTreeSet<String>,
    /// once accepted: where it is in the order, and the accepted events up to it, itself among them
    accepted: Option<(u32, Past)>,
    /// whether this node's output accepts it: if it counts, unless it's a tag, and this node took a rival
    passed: bool,
    /// as `follows`, but the ones that this node's output accepts: what its accept follows
    after: BTreeSet<String>,
}

/// A packs ntwk, and what these rules accept of it
struct Packs {
    id: String,
    /// every event of it this node holds, delivered or not: what syncs
    ids: BTreeSet<String>,
    events: BTreeMap<String, Ev>,
    /// the accepted ones, as they were accepted here
    accepted: Vec<String>,
    /// the accepted events nothing accepted follows
    heads: BTreeSet<String>,
    /// by pack and key: the accepted events that say whether it may release it
    may: BTreeMap<(String, String), Vec<usize>>,
    /// by pack and version: its accepted releases
    releases: BTreeMap<(String, String), Vec<usize>>,
    /// the pieces those name
    pieces: BTreeSet<String>,
    /// by pack and tag: its tags that count
    tags: BTreeMap<(String, String), Vec<usize>>,
    /// by pack and tag: the ones this node accepted, now or before it started. Each descends from the one before
    took: BTreeMap<(String, String), BTreeSet<String>>,
    /// what this node accepted before it started is in `took`. Not known (yet): it accepts no tag
    remembers: bool,
    /// a tag came, and that couldn't be read: this node writes no more of this output until it's started again
    abstains: bool,
    /// its members' accepting ntwks, once its genesis is here and names them
    outputs: Vec<String>,
    /// the events that enough members accepted
    finals: BTreeSet<String>,
    /// followed, or another node of mine has it: wanted before it's here
    wanted: bool,
}

impl Packs {
    fn new(id: &str) -> Self {
        Packs {
            id: id.to_string(),
            ids: BTreeSet::new(),
            events: BTreeMap::new(),
            accepted: Vec::new(),
            heads: BTreeSet::new(),
            may: BTreeMap::new(),
            releases: BTreeMap::new(),
            pieces: BTreeSet::new(),
            tags: BTreeMap::new(),
            took: BTreeMap::new(),
            remembers: false,
            abstains: false,
            outputs: Vec::new(),
            finals: BTreeSet::new(),
            wanted: false,
        }
    }

    /// Its genesis's author and name, once here, if it's a packs ntwk's
    fn genesis(&self) -> Option<(&str, &str)> {
        match self.events.get(&self.id) {
            Some(Ev { author, says: Says::Packs { name, .. }, accepted: Some(_), .. }) => Some((author, name)),
            _ => None,
        }
    }

    /// Who has to agree on its tags, if its genesis is here and names them
    fn members(&self) -> Option<&Members> {
        match self.events.get(&self.id) {
            Some(Ev { says: Says::Packs { quorum, .. }, accepted: Some(_), .. }) => quorum.as_ref(),
            _ => None,
        }
    }

    fn here(&self) -> bool {
        self.genesis().is_some()
    }

    /// The nth accepted event, and what led up to it
    fn nth(&self, n: usize) -> (&Ev, u32, &Past) {
        let e = &self.events[&self.accepted[n]];
        let (depth, past) = e.accepted.as_ref().expect("an accepted event");
        (e, *depth, past)
    }

    fn release(&self, n: usize) -> &Release {
        match &self.nth(n).0.says {
            Says::Release(r) => r,
            _ => unreachable!("not a release"),
        }
    }

    /// Whether someone who had seen this lets a key release a pack
    fn may(&self, pack: &str, key: &str, seen: &Past) -> bool {
        if self.genesis().is_some_and(|(creator, _)| creator == key) {
            return true;
        }
        let said: Vec<usize> = self.may.get(&(pack.to_string(), key.to_string())).into_iter().flatten().copied().filter(|n| seen.has(*n)).collect();
        // the ones none of the others follows
        let last: Vec<bool> = said
            .iter()
            .filter(|n| !said.iter().any(|m| m != *n && self.nth(*m).2.has(**n)))
            .map(|n| matches!(self.nth(*n).0.says, Says::May { may: true, .. }))
            .collect();
        !last.is_empty() && last.iter().all(|may| *may)
    }

    /// A release of this version that someone had seen
    fn released(&self, pack: &str, version: &str, seen: &Past) -> Option<usize> {
        self.releases.get(&(pack.to_string(), version.to_string())).into_iter().flatten().copied().find(|n| seen.has(*n))
    }

    /// The release a tag names, if it's one of its pack's that someone had seen
    fn tagged(&self, pack: &str, release: &str, seen: &Past) -> Option<usize> {
        self.releases.iter().filter(|((p, _), _)| p == pack).flat_map(|(_, ns)| ns).copied().find(|n| self.accepted[*n] == release && seen.has(*n))
    }

    /// What the last release of a pack, in the order they're listed, says it is
    fn described(&self, pack: &str) -> String {
        let of = self.releases.iter().filter(|((p, _), _)| p == pack).flat_map(|(_, ns)| ns).copied();
        of.max_by_key(|n| (self.nth(*n).1, &self.accepted[*n])).map(|n| self.release(n).description.clone()).unwrap_or_default()
    }

    /// Whether this node accepts an event that counts, given what that follows. A tag has to descend from every
    /// one this node accepted for that name: that's from the last, as they're a line. One it accepted before
    /// it started may not have been delivered yet, and then nothing here descends from it
    fn takes(&self, id: &str, says: &Says, seen: &Past) -> bool {
        let Says::Tag { pack, tag, .. } = says else { return true };
        let name = (pack.clone(), tag.clone());
        let Some(took) = self.took.get(&name).filter(|_| self.remembers) else { return self.remembers };
        let ns = self.tags.get(&name).map(|ns| ns.as_slice()).unwrap_or(&[]);
        took.contains(id) || took.iter().all(|t| ns.iter().any(|n| self.accepted[*n] == *t && seen.has(*n)))
    }

    /// Of these, the ones none of the others follows
    fn last(&self, ns: &[usize]) -> Vec<usize> {
        let mut last: Vec<usize> = ns.iter().filter(|n| !ns.iter().any(|m| m != *n && self.nth(*m).2.has(**n))).copied().collect();
        last.sort_by_key(|n| (self.nth(*n).1, &self.accepted[*n]));
        last
    }

    /// What a tag means now: its last final one (there's one, unless a member accepted rivals); and the ones after
    /// or beside that, which aren't final and that nothing follows
    fn standing(&self, name: &(String, String)) -> (Vec<usize>, Vec<usize>) {
        let ns = self.tags.get(name).map(|ns| ns.as_slice()).unwrap_or(&[]);
        let is_final = |n: &usize| self.finals.contains(&self.accepted[*n]);
        let finals: Vec<usize> = ns.iter().filter(|n| is_final(n)).copied().collect();
        (self.last(&finals), self.last(ns).into_iter().filter(|n| !is_final(n)).collect())
    }

    /// All that's accepted: what an event written now would have seen
    fn all(&self) -> Past {
        let mut all = Past::default();
        (0..self.accepted.len()).for_each(|n| all.insert(n));
        all
    }

    /// Whether an event counts, by what its author had seen
    fn judge(&self, e: &Ev, seen: &Past) -> bool {
        // the node has checked its signature, so it has an author: but nothing below is to rest on that
        if !is_hex(&e.author) {
            return false;
        }
        match &e.says {
            Says::Packs { .. } => e.id == self.id,
            Says::May { .. } => self.genesis().is_some_and(|(creator, _)| creator == e.author),
            Says::Release(r) => self.here() && self.may(&r.pack, &e.author, seen) && self.released(&r.pack, &r.version, seen).is_none(),
            Says::Tag { pack, release, .. } => self.members().is_some() && self.may(pack, &e.author, seen) && self.tagged(pack, release, seen).is_some(),
            Says::Nothing => false,
        }
    }

    /// Judge an event whose parents have all been: ntwk-causal's order. It's judged by what it follows,
    /// so once is enough
    fn deliver(&mut self, id: &str) {
        let Some(e) = self.events.get(id) else { return };
        let (mut follows, mut after) = (BTreeSet::new(), BTreeSet::new());
        for p in e.parents.iter().filter_map(|p| self.events.get(p)) {
            match p.accepted {
                Some(_) => follows.extend([p.id.clone()]),
                None => follows.extend(p.follows.iter().cloned()),
            }
            if p.passed {
                after.insert(p.id.clone());
            } else {
                after.extend(p.after.iter().cloned());
            }
        }
        let (mut depth, mut past) = (0, Past::default());
        for (d, p) in follows.iter().filter_map(|f| self.events[f].accepted.as_ref()) {
            depth = depth.max(d + 1);
            past.add(p);
        }
        let counts = self.judge(e, &past);
        let passed = counts && self.takes(id, &e.says, &past);
        let accepted = counts.then(|| {
            let n = self.accepted.len();
            past.insert(n);
            match &e.says {
                Says::May { pack, key, .. } => self.may.entry((pack.clone(), key.clone())).or_default().push(n),
                Says::Release(r) => {
                    self.releases.entry((r.pack.clone(), r.version.clone())).or_default().push(n);
                    self.pieces.extend(r.pieces.iter().cloned());
                }
                Says::Tag { pack, tag, .. } => {
                    let name = (pack.clone(), tag.clone());
                    if passed {
                        self.took.entry(name.clone()).or_default().insert(id.to_string());
                    }
                    self.tags.entry(name).or_default().push(n);
                }
                _ => {}
            }
            for f in &follows {
                self.heads.remove(f);
            }
            self.heads.insert(id.to_string());
            self.accepted.push(id.to_string());
            (depth, past)
        });
        let e = self.events.get_mut(id).unwrap();
        e.accepted = accepted;
        e.follows = follows;
        e.passed = passed;
        e.after = after;
    }

    /// The releases of a pack's version, in order, and whether they're of different things
    fn version(&self, ns: &[usize]) -> (Vec<usize>, bool) {
        let mut ns = ns.to_vec();
        ns.sort_by_key(|n| (self.nth(*n).1, &self.accepted[*n]));
        let clashes = ns.iter().any(|n| !self.release(*n).same(self.release(ns[0])));
        (ns, clashes)
    }
}

struct State {
    /// the node, an actor
    store: String,
    /// my key: my nodes know each other by it, whoever signs
    me: String,
    /// this node's own, by which a packs ntwk names it a member
    node: String,
    /// what peers have offered that isn't synced here, until it's asked for
    offered: Vec<String>,
    /// by id. One whose genesis isn't here yet too: its events may be stored before it, and wait
    ntwks: BTreeMap<String, Packs>,
    /// this node has its key, to sign what counts with
    produces: bool,
    /// each ntwk the node told of, and the one these rules write of it: what they'd accept, if it's one of
    /// packs
    outputs: BTreeMap<String, String>,
    /// the consensus ntwks this node writes
    consensus: BTreeSet<String>,
    /// each accepting ntwk that's a member's of a packs ntwk here, and that one. They sync wherever it does
    members: BTreeMap<String, String>,
    /// events of mine asked about, and whether a peer has shown it holds them
    asked: BTreeMap<String, bool>,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn list(t: &str, items: Vec<Value>) -> Value {
    Value::List { elem_type: ValueType::Record(t.to_string()), items }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::List { items, .. } => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn texts(v: Option<&Value>) -> Vec<String> {
    v.map(|l| items(l).iter().map(|x| text(Some(x))).collect()).unwrap_or_default()
}

fn as_bytes(v: Option<&Value>) -> Vec<u8> {
    v.map(|l| items(l).iter().filter_map(|x| if let Value::U8(b) = x { Some(*b) } else { None }).collect()).unwrap_or_default()
}

/// The ok of a result value
fn ok(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(text(Some(&e))),
        other => Err(format!("{:?}", other)),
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

fn is_hex(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An id or a key without its algorithm's name, or "" if it isn't one of that
fn bare<'a>(algorithm: &str, x: &'a str) -> &'a str {
    x.strip_prefix(algorithm).filter(|h| is_hex(h)).unwrap_or("")
}

/// Ids as the node has them
fn named(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    ids.into_iter().map(|id| format!("{}{}", ID, id)).collect()
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    if h.len() % 2 != 0 {
        return None;
    }
    let n = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    h.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

fn set_up() -> Result<(), String> {
    if STATE.is_set() {
        Ok(())
    } else {
        Err("packs rules: not set up".to_string())
    }
}

/// Whether this can name a pack, a version or a tag: a name of one is `pack:<name>@<version>` or `pack:<name>:<tag>`
fn is_name(x: &str) -> bool {
    !x.is_empty() && x.len() <= MAX_NAME && x.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
}

/// Whether this can be a packs ntwk's name: one line
fn is_title(x: &str) -> bool {
    is_line(x, MAX_NAME)
}

fn is_line(x: &str, most: usize) -> bool {
    !x.trim().is_empty() && x.len() <= most && !x.contains(char::is_control)
}

/// What a line of an event's body says, the first with this name, or "". It's all lines up to a blank one
fn said<'a>(body: &'a str, name: &str) -> &'a str {
    let head = body.split_once("\n\n").map_or(body, |(head, _)| head);
    head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or("")
}

/// When an event's author says it was written, or 0
fn time(body: &str) -> u64 {
    said(body, "time").parse().unwrap_or(0)
}

/// An event as ntwk-client read it, as these rules see it
fn read(e: &Value) -> Ev {
    let body = as_bytes(field(e, "body"));
    let body = core::str::from_utf8(&body).unwrap_or("");
    Ev {
        id: bare(ID, &text(field(e, "id"))).to_string(),
        ntwk: bare(ID, &text(field(e, "sm"))).to_string(),
        author: bare(ED25519, &text(field(e, "author"))).to_string(),
        time: time(body),
        says: says(body).unwrap_or(Says::Nothing),
        parents: texts(field(e, "parents")).iter().map(|p| bare(ID, p).to_string()).collect(),
        follows: BTreeSet::new(),
        accepted: None,
        passed: false,
        after: BTreeSet::new(),
    }
}

fn says(body: &str) -> Option<Says> {
    let (head, rest) = body.split_once("\n\n").unwrap_or((body, ""));
    let get = |name: &str| said(body, name);
    let hex = |algorithm: &str, x: &str| Some(bare(algorithm, x).to_string()).filter(|h| !h.is_empty());
    let name = |x: &str| is_name(x).then(|| x.to_string());
    Some(match get("kind") {
        // one that names members who couldn't be a quorum isn't one
        "packs" => Says::Packs { name: Some(get("name")).filter(|n| is_title(n))?.to_string(), quorum: quorum(body).ok()? },
        // pack:sha256:... is a hash
        "tag" => Says::Tag { pack: name(get("pack")).filter(|p| p != "sha256")?, tag: name(get("tag"))?, release: hex(ID, get("release"))? },
        kind @ ("publisher" | "remove") => Says::May { pack: name(get("pack"))?, key: hex(ED25519, get("key"))?, may: kind == "publisher" },
        "release" => {
            let pieces: Option<Vec<String>> = head.lines().filter_map(|l| l.strip_prefix("piece ")).map(|p| hex(ID, p)).collect();
            // one that can't be isn't said
            let description = Some(get("description")).filter(|d| is_line(d, MAX_DESCRIPTION)).unwrap_or("");
            let kind = Some(get("type")).filter(|t| *t == "actor" || (*t == "module" && rest.is_empty()))?.to_string();
            Says::Release(Release { pack: name(get("pack"))?, version: name(get("version"))?, kind, hash: hex(ID, get("hash"))?, pieces: pieces.filter(|p| !p.is_empty())?, manifest: rest.to_string(), description: description.to_string() })
        }
        _ => return None,
    })
}

/// The members a genesis's body names, if any
fn quorum(body: &str) -> Result<Option<Members>, String> {
    let named = ok(quorum_named(body.as_bytes().to_vec()))?;
    let Value::Option { value: Some(q), .. } = named else { return Ok(None) };
    let threshold = if let Some(Value::U32(k)) = field(&q, "threshold") { *k } else { 0 };
    Ok(Some(Members { threshold, keys: texts(field(&q, "members")).iter().map(|k| bare(ED25519, k).to_string()).collect() }))
}

fn tag_value(p: &Packs, n: usize) -> Value {
    let e = p.nth(n).0;
    let Says::Tag { pack, tag, release } = &e.says else { unreachable!("not a tag") };
    let Some(Ev { says: Says::Release(r), .. }) = p.events.get(release) else { unreachable!("a tag of no release") };
    rec(
        "tag",
        vec![
            ("id", s(&e.id)),
            ("ntwk", s(&p.id)),
            ("author", s(&e.author)),
            ("pack", s(pack)),
            ("tag", s(tag)),
            ("release", s(release)),
            ("version", s(&r.version)),
            ("hash", s(&r.hash)),
            ("final", Value::Bool(p.finals.contains(&e.id))),
        ],
    )
}

fn release_value(p: &Packs, n: usize, clashes: bool) -> Value {
    let (e, r) = (p.nth(n).0, p.release(n));
    rec(
        "release",
        vec![
            ("id", s(&e.id)),
            ("ntwk", s(&p.id)),
            ("author", s(&e.author)),
            ("pack", s(&r.pack)),
            ("version", s(&r.version)),
            ("kind", s(&r.kind)),
            ("hash", s(&r.hash)),
            ("pieces", strings(&r.pieces)),
            ("manifest", s(&r.manifest)),
            ("description", s(&r.description)),
            ("time", Value::U64(e.time)),
            ("clashes", Value::Bool(clashes)),
        ],
    )
}

fn packs_value(st: &State, p: &Packs) -> Value {
    let all = p.all();
    let (author, name) = p.genesis().unwrap_or_default();
    let publishers = p
        .may
        .keys()
        .filter(|(pack, key)| key != author && p.may(pack, key, &all))
        .map(|(pack, key)| rec("publisher", vec![("pack", s(pack)), ("key", s(key))]))
        .collect();
    let accepts: usize = p.outputs.iter().filter_map(|o| st.ntwks.get(o)).map(|o| o.ids.len()).sum();
    rec(
        "packs",
        vec![
            ("id", s(&p.id)),
            ("name", s(name)),
            ("author", s(author)),
            ("publishers", list("publisher", publishers)),
            ("quorum", Value::U32(p.members().map_or(0, |m| m.threshold))),
            ("members", strings(p.members().map_or(&[], |m| &m.keys))),
            ("accepting", strings(&p.outputs)),
            ("events", Value::U32(p.accepted.len() as u32)),
            ("accepts", Value::U32(accepts as u32)),
            ("here", Value::Bool(p.here())),
        ],
    )
}

/// The name of the key to sign with
fn signer(name: &str) -> &str {
    if name.is_empty() {
        KEY
    } else {
        name
    }
}

/// Who writes with one of my keys, by its name
fn public(key: &str) -> Result<String, String> {
    node_key(signer(key).to_string()).map(|k| bare(ED25519, &k).to_string())
}

/// Write an event of a packs ntwk, or, with none, the genesis of a new one: its body, with the time after its
/// first line. Answers its id
fn publish(key: &str, ntwk: Option<&str>, parents: Vec<String>, body: String) -> Result<String, String> {
    let (kind, rest) = body.split_once('\n').unwrap_or((&body, ""));
    let body = format!("{}\ntime {}\n{}", kind, clock(), rest);
    let sm = Value::Option { inner_type: ValueType::String, value: ntwk.map(|c| Box::new(Value::String(format!("{}{}", ID, c)))) };
    node_publish(signer(key).to_string(), sm, named(parents), body.into_bytes()).map(|id| bare(ID, &id).to_string())
}

/// A packs ntwk's heads, to be a new event's parents, if `may` has nothing against it: given the ntwk, who
/// writes, and all that's accepted. A new event follows all of it, so it's judged by the ntwk as it is now
fn heads(ntwk: &str, key: &str, may: impl FnOnce(&Packs, &str, &Past) -> Result<(), String>) -> Result<Vec<String>, String> {
    set_up()?;
    let who = public(key)?;
    STATE.with(|st| {
        let p = st.ntwks.get(ntwk).filter(|p| p.here()).ok_or("no such packs ntwk, or it hasn't arrived yet")?;
        may(p, &who, &p.all()).map(|_| p.heads.iter().cloned().collect())
    })
}

/// Say whether a key may release a pack, as the packs ntwk's creator
fn say_may(ntwk: &str, pack: &str, key: &str, may: bool, key_name: &str) -> Result<String, String> {
    if !is_hex(key) {
        return Err(format!("a key is 64 hex, not {}", key));
    }
    if !is_name(pack) {
        return Err(misnamed("pack", pack));
    }
    let parents = heads(ntwk, key_name, |p, who, _| {
        let (creator, name) = p.genesis().unwrap_or_default();
        if creator == who {
            Ok(())
        } else {
            Err(format!("only {}'s creator says who may release its packs: that's {}, and this is {}", name, creator, who))
        }
    })?;
    publish(key_name, Some(ntwk), parents, format!("kind {}\npack {}\nkey {}{}\n", if may { "publisher" } else { "remove" }, pack, ED25519, key))
}

fn misnamed(what: &str, name: &str) -> String {
    format!("a {} is named with 1 to {} letters, digits and . _ - +: not {:?}", what, MAX_NAME, name)
}

// ── ntwk:packs/rules ────────────────────────────────────────────────────────

#[export(name = "ntwk:packs/rules.setup")]
fn setup(node: String, watcher: String) -> Value {
    string((|| {
        let store = node.clone();
        node_use(node)?;
        let me = bare(ED25519, &node_key(KEY.to_string())?).to_string();
        // This node is mine, whoever signs: so what it writes of its own is my node's word. One whose key
        // isn't here is still a store, for me to read and write; what counts is written once the key is back
        let produces = match node_vouch(KEY.to_string()) {
            Ok(_) => true,
            Err(e) => {
                log(format!("packs-rules: not writing what counts: {}", e));
                false
            }
        };
        // none, if its key is gone: then no packs ntwk names it
        let node = ok(identity_key()).map(|k| bare(ED25519, &text(field(&k, "key"))).to_string()).unwrap_or_default();
        STATE.set(State { store, me: me.clone(), node, offered: Vec::new(), ntwks: BTreeMap::new(), produces, outputs: BTreeMap::new(), consensus: BTreeSet::new(), members: BTreeMap::new(), asked: BTreeMap::new() });
        // every event from the first, and the ones still to come
        let every = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node_watch(watcher, every, since)?;
        Ok(me)
    })())
}

fn my_key() -> String {
    if STATE.is_set() {
        STATE.with(|st| st.me.clone())
    } else {
        String::new()
    }
}

#[export(name = "ntwk:packs/rules.me")]
fn me() -> String {
    my_key()
}

#[export(name = "ntwk:packs/rules.key")]
fn key(name: String) -> Value {
    string(set_up().and_then(|_| public(&name)))
}

#[export(name = "ntwk:packs/rules.ntwks")]
fn ntwks() -> Value {
    let items = if STATE.is_set() { STATE.with(|st| st.ntwks.values().filter(|p| (p.here() || p.wanted) && !st.members.contains_key(&p.id)).map(|p| packs_value(st, p)).collect()) } else { Vec::new() };
    list("packs", items)
}

fn releases_type() -> ValueType {
    ValueType::List(Box::new(ValueType::Record("release".to_string())))
}

#[export(name = "ntwk:packs/rules.releases")]
fn releases(ntwk: String) -> Value {
    let r = set_up().map(|_| {
        STATE.with(|st| {
            // none: not arrived (yet)
            let Some(p) = st.ntwks.get(&ntwk) else { return list("release", Vec::new()) };
            let mut all: Vec<(&String, u32, usize, bool)> = Vec::new();
            for ((pack, _), ns) in &p.releases {
                let (ns, clashes) = p.version(ns);
                all.extend(ns.iter().map(|n| (pack, p.nth(*n).1, *n, clashes)));
            }
            all.sort_by_key(|(pack, depth, n, _)| (*pack, *depth, &p.accepted[*n]));
            list("release", all.into_iter().map(|(_, _, n, clashes)| release_value(p, n, clashes)).collect())
        })
    });
    answer(r, releases_type())
}

#[export(name = "ntwk:packs/rules.tags")]
fn tags(ntwk: String) -> Value {
    let r = set_up().map(|_| {
        STATE.with(|st| {
            let Some(p) = st.ntwks.get(&ntwk) else { return list("tag", Vec::new()) };
            let all = p.tags.keys().map(|name| p.standing(name)).flat_map(|(is, open)| is.into_iter().chain(open));
            list("tag", all.map(|n| tag_value(p, n)).collect())
        })
    });
    answer(r, ValueType::List(Box::new(ValueType::Record("tag".to_string()))))
}

/// What a pack's name means: the bytes with this hash, the release of this version, or the one this tag names
enum Named<'a> {
    Hash(&'a str),
    Version(&'a str, &'a str),
    Tag(&'a str, &'a str),
}

fn pack_name(name: &str) -> Option<Named<'_>> {
    let x = name.strip_prefix("pack:")?;
    if x.starts_with(ID) {
        return Some(bare(ID, x)).filter(|h| !h.is_empty()).map(Named::Hash);
    }
    let (pack, which) = x.split_once(['@', ':'])?;
    let named = if x[pack.len()..].starts_with('@') { Named::Version(pack, which) } else { Named::Tag(pack, which) };
    (is_name(pack) && is_name(which)).then_some(named)
}

#[export(name = "ntwk:packs/rules.find")]
fn find(ntwk: String, name: String) -> Value {
    let r = (|| {
        set_up()?;
        let what = pack_name(&name).ok_or_else(|| format!("a pack is pack:<name>@<version>, pack:<name>:<tag> or pack:sha256:<64 hex>, not {}", name))?;
        STATE.with(|st| {
            let of: Vec<&Packs> = st.ntwks.values().filter(|p| p.here() && (ntwk.is_empty() || p.id == ntwk)).collect();
            // the one it's in, as a name means nothing without
            let one = || match of.as_slice() {
                [p] => Ok(*p),
                [] => Err("no packs ntwk is here".to_string()),
                _ => Err(format!("{} could be in more than one packs ntwk: say which, of {}", name, of.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", "))),
            };
            let found: Vec<Value> = match what {
                Named::Hash(hash) => of.iter().flat_map(|p| p.releases.values().flatten().filter(|n| p.release(**n).hash == hash).map(|n| release_value(p, *n, false))).collect(),
                Named::Version(pack, version) => {
                    let p = one()?;
                    let (ns, clashes) = p.releases.get(&(pack.to_string(), version.to_string())).map(|ns| p.version(ns)).unwrap_or_default();
                    if clashes {
                        let each: Vec<String> = ns.iter().map(|n| (p.nth(*n).0, p.release(*n))).map(|(e, r)| format!("  pack:{}{} ({}) by {}, release {}", ID, r.hash, r.kind, e.author, e.id)).collect();
                        return Err(format!("{} was released as different things at once, so it's none of them. Name one by its hash:\n{}", name, each.join("\n")));
                    }
                    ns.iter().map(|n| release_value(p, *n, false)).collect()
                }
                Named::Tag(pack, tag) => {
                    let p = one()?;
                    let (is, open) = p.standing(&(pack.to_string(), tag.to_string()));
                    let said = |ns: &[usize]| ns.iter().map(|n| p.nth(*n).0).map(|e| format!("  tag {} by {}", e.id, e.author)).collect::<Vec<_>>().join("\n");
                    match (is.as_slice(), p.members()) {
                        ([n], _) => {
                            let Says::Tag { release, .. } = &p.nth(*n).0.says else { unreachable!("not a tag") };
                            p.tagged(pack, release, p.nth(*n).2).map(|r| release_value(p, r, false)).into_iter().collect()
                        }
                        ([], Some(m)) if !open.is_empty() => {
                            return Err(format!("{} isn't final: no tag of it has been accepted by {} of the {} members, that this node knows of. There's\n{}", name, m.threshold, m.keys.len(), said(&open)))
                        }
                        ([], _) => return Err(format!("no tag here is {}", name)),
                        _ => return Err(format!("{} is final as more than one thing, so a member accepted rivals. A tag that follows them settles it:\n{}", name, said(&is))),
                    }
                }
            };
            if found.is_empty() {
                return Err(format!("no release here is {}", name));
            }
            Ok(list("release", found))
        })
    })();
    answer(r, releases_type())
}

/// A page of what the node holds of a ntwk: its own list, and what each event says
fn page(ntwk: &str, after: u64, limit: u32) -> Result<Value, String> {
    set_up()?;
    if !is_hex(ntwk) {
        return Err(format!("a ntwk's id is 64 hex, not {}", ntwk));
    }
    let store = STATE.with(|st| st.store.clone());
    let some = |n: u64| Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(n))) };
    let args = Value::Tuple(vec![s(&format!("{}{}", ID, ntwk)), some(after), Value::U32(limit)]);
    let listed = match rpc_call(store, "ntwk:core/ntwk-node.list".to_string(), args, Value::Option { inner_type: ValueType::U64, value: None }) {
        Value::Result { value: Ok(v), .. } => *v,
        other => return Err(format!("listing {}: {:?}", ntwk, other)),
    };
    let entries = field(&listed, "entries").map(items).ok_or("listing: no entries")?;
    let mut more = matches!(field(&listed, "more"), Some(Value::Bool(true)));
    let (mut events, mut last, mut size) = (Vec::new(), after, 0);
    for e in entries {
        // one at a time, as each can be large
        let got = ok(node_events(vec![text(field(e, "core").and_then(|c| field(c, "id")))]))?;
        let (Some(ev), Some(Value::U64(pos))) = (items(&got).first(), field(e, "pos")) else { return Err("listing: an event that isn't here".to_string()) };
        let body = as_bytes(field(ev, "body"));
        if !events.is_empty() && size + body.len() > PAGE {
            more = true;
            break;
        }
        size += body.len();
        let says = String::from_utf8_lossy(&body);
        let bare_all: Vec<String> = texts(field(ev, "parents")).iter().map(|p| bare(ID, p).to_string()).collect();
        events.push(rec(
            "entry",
            vec![
                ("id", s(bare(ID, &text(field(ev, "id"))))),
                ("author", s(bare(ED25519, &text(field(ev, "author"))))),
                ("kind", s(said(&says, "kind"))),
                ("time", Value::U64(time(&says))),
                ("parents", strings(&bare_all)),
                ("says", s(&says)),
            ],
        ));
        last = *pos;
    }
    Ok(rec("page", vec![("events", list("entry", events)), ("last", Value::U64(last)), ("more", Value::Bool(more))]))
}

#[export(name = "ntwk:packs/rules.events")]
fn events(ntwk: String, after: u64, limit: u32) -> Value {
    answer(page(&ntwk, after, limit), ValueType::Record("page".to_string()))
}

#[export(name = "ntwk:packs/rules.naming")]
fn naming(piece: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| st.ntwks.values().filter(|p| p.pieces.contains(&piece)).map(|p| p.id.clone()).collect())
}

#[export(name = "ntwk:packs/rules.start")]
fn start(name: String, members: Vec<String>, threshold: u32, key: String) -> Value {
    string((|| {
        set_up()?;
        let name = name.trim();
        if !is_title(name) {
            return Err(format!("a packs ntwk's name is one line, at most {} bytes", MAX_NAME));
        }
        let mut body = format!("kind packs\nname {}\nnonce {:016x}\n", name, random_u64());
        if threshold > 0 || !members.is_empty() {
            // unsaid: just more than half
            body.push_str(&format!("quorum {}\n", if threshold > 0 { threshold as usize } else { members.len() / 2 + 1 }));
            members.iter().for_each(|m| body.push_str(&format!("member {}{}\n", ED25519, m)));
            quorum(&body)?;
        }
        publish(&key, None, Vec::new(), body)
    })())
}

#[export(name = "ntwk:packs/rules.publisher")]
fn publisher(ntwk: String, pack: String, key: String, key_name: String) -> Value {
    string(say_may(&ntwk, &pack, &key, true, &key_name))
}

#[export(name = "ntwk:packs/rules.remove")]
fn remove(ntwk: String, pack: String, key: String, key_name: String) -> Value {
    string(say_may(&ntwk, &pack, &key, false, &key_name))
}

#[export(name = "ntwk:packs/rules.release")]
#[allow(clippy::too_many_arguments)]
fn release(ntwk: String, pack: String, version: String, kind: String, hash: String, pieces: Vec<String>, manifest: String, description: Value, key: String) -> Value {
    string((|| {
        for (what, name) in [("pack", &pack), ("version", &version)] {
            if !is_name(name) {
                return Err(misnamed(what, name));
            }
        }
        if kind == "module" && !manifest.is_empty() {
            return Err("a module has no manifest: it runs with its session's grants".to_string());
        }
        let told = match description {
            Value::Option { value: Some(d), .. } => Some(text(Some(&d)).trim().to_string()),
            _ => None,
        };
        if told.as_ref().is_some_and(|d| !d.is_empty() && !is_line(d, MAX_DESCRIPTION)) {
            return Err(format!("a description is one line, at most {} bytes", MAX_DESCRIPTION));
        }
        let head = format!("kind release\npack {}\nversion {}\n", pack, version);
        let mut body = format!("type {}\nhash {}{}\n", kind, ID, hash);
        for p in &pieces {
            body.push_str(&format!("piece {}{}\n", ID, p));
        }
        if !manifest.is_empty() {
            body.push('\n');
            body.push_str(&manifest);
        }
        if !matches!(says(&format!("{}{}", head, body)), Some(Says::Release(_))) {
            return Err("a release is of a module or an actor, by its hash and its pieces' (64 hex)".to_string());
        }
        let mut description = String::new();
        let parents = heads(&ntwk, &key, |p, who, all| {
            let name = p.genesis().map_or("", |(_, name)| name);
            description = told.unwrap_or_else(|| p.described(&pack));
            if !p.may(&pack, who, all) {
                return Err(format!("{} may not release {} in {}: its creator lets it with `pack-registry publisher {} {}`", who, pack, name, pack, who));
            }
            match p.released(&pack, &version, all) {
                Some(n) => Err(format!("{}@{} is released already, and a version is released once: it's pack:{}{}", pack, version, ID, p.release(n).hash)),
                None => Ok(()),
            }
        })?;
        if !description.is_empty() {
            description = format!("description {}\n", description);
        }
        publish(&key, Some(&ntwk), parents, format!("{}{}{}", head, description, body))
    })())
}

#[export(name = "ntwk:packs/rules.tag")]
fn tag(ntwk: String, pack: String, tag: String, version: String, key: String) -> Value {
    string((|| {
        for (what, name) in [("pack", &pack), ("tag", &tag), ("version", &version)] {
            if !is_name(name) {
                return Err(misnamed(what, name));
            }
        }
        if pack == "sha256" {
            return Err("a pack named sha256 has no tags: pack:sha256:... is a hash".to_string());
        }
        let mut release = String::new();
        let parents = heads(&ntwk, &key, |p, who, all| {
            let name = p.genesis().map_or("", |(_, name)| name);
            if p.members().is_none() {
                return Err(format!("{} names no member nodes, so no tag in it could be final. They're named when a packs ntwk is started: `pack-registry new <name> --member <node's key>...`", name));
            }
            if !p.may(&pack, who, all) {
                return Err(format!("{} may not tag {} in {}: its creator lets it with `pack-registry publisher {} {}`", who, pack, name, pack, who));
            }
            let (ns, clashes) = p.releases.get(&(pack.clone(), version.clone())).map(|ns| p.version(ns)).ok_or_else(|| format!("no release here is pack:{}@{}", pack, version))?;
            if clashes {
                return Err(format!("{}@{} was released as different things at once: release another version, and tag that", pack, version));
            }
            release = p.accepted[ns[0]].clone();
            Ok(())
        })?;
        publish(&key, Some(&ntwk), parents, format!("kind tag\npack {}\ntag {}\nrelease {}{}\n", pack, tag, ID, release))
    })())
}

#[export(name = "ntwk:packs/rules.follow")]
fn follow(ntwk: String) -> Value {
    let r = set_up().and_then(|_| {
        if !is_hex(&ntwk) {
            return Err(format!("a packs ntwk's id is 64 hex, not {}", ntwk));
        }
        want(&ntwk);
        Ok(Value::Tuple(vec![]))
    });
    answer(r, ValueType::Tuple(vec![]))
}

fn want(ntwk: &str) {
    STATE.with_mut(|st| st.ntwks.entry(ntwk.to_string()).or_insert_with(|| Packs::new(ntwk)).wanted = true);
}

#[export(name = "ntwk:packs/rules.offered")]
fn offered() -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with_mut(|st| core::mem::take(&mut st.offered))
}

#[export(name = "ntwk:packs/rules.syncs")]
fn syncs(ntwk: String) -> bool {
    STATE.is_set() && STATE.with(|st| synced(st).contains(&ntwk))
}

#[export(name = "ntwk:packs/rules.genesis")]
fn genesis(ntwk: String) -> Value {
    let here = STATE.is_set() && STATE.with(|st| synced(st).contains(&ntwk) && st.ntwks.get(&ntwk).is_some_and(|p| p.ids.contains(&ntwk)));
    let files = if here { ok(node_files(named([ntwk]))).ok() } else { None };
    // after its signature
    let text = files.as_ref().and_then(|f| items(f).first()).and_then(|f| as_bytes(field(f, "file")).get(64..).map(|t| t.to_vec()));
    let bytes = |t: Vec<u8>| Box::new(Value::List { elem_type: ValueType::U8, items: t.into_iter().map(Value::U8).collect() });
    Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: text.map(bytes) }
}

#[export(name = "ntwk:packs/rules.join")]
fn join(genesis: Vec<u8>) -> bool {
    let Some(e) = ok(read_event(genesis)).ok().filter(|_| STATE.is_set()).map(|e| read(&e)) else { return false };
    let named = matches!(&e.says, Says::Packs { quorum: Some(m), .. } if e.id == e.ntwk && STATE.with(|st| m.keys.contains(&st.node)));
    if named {
        want(&e.id);
    }
    named
}

#[export(name = "ntwk:packs/rules.held")]
fn held(id: String) -> bool {
    STATE.is_set() && STATE.with_mut(|st| *st.asked.entry(id).or_insert(false))
}

/// An event as ntwk-causal takes it. It waits for every parent: see rules.pact
fn given(e: &Ev) -> Value {
    let all = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    rec("given", vec![("id", s(&e.id)), ("ntwk", s(&e.ntwk)), ("parents", strings(&e.parents)), ("waits-for", all)])
}

/// Of the events the node told of, the ids of the ones to read; and apart from them the accepts these rules wrote,
/// as their ntwk and id: there may be as many as events, and they needn't be read. The node tells of what an output
/// is of first, as it was there first
fn read_of(stored: &[Value]) -> (Vec<String>, Vec<(String, String)>) {
    if !STATE.with(|st| st.produces) {
        return (stored.iter().map(|e| text(field(e, "id"))).collect(), Vec::new());
    }
    let (mut ids, mut accepts) = (Vec::new(), Vec::new());
    for e in stored {
        let ntwk = text(field(e, "sm"));
        let (known, own, consensus) = STATE.with(|st| (st.outputs.contains_key(&ntwk), st.outputs.values().any(|o| *o == ntwk), st.consensus.contains(&ntwk)));
        if consensus {
            continue;
        }
        if own {
            accepts.push((bare(ID, &ntwk).to_string(), bare(ID, &text(field(e, "id"))).to_string()));
            continue;
        }
        if !known {
            match output(ntwk.clone(), RULES.to_string()) {
                Ok(o) => {
                    STATE.with_mut(|st| st.outputs.insert(ntwk, o));
                }
                Err(e) => log(format!("packs-rules: {}", e)),
            }
        }
        ids.push(text(field(e, "id")));
    }
    (ids, accepts)
}

/// Read which tags of a packs ntwk this node accepted before it started: which of two rivals it took, only its
/// store still says. Before the first tag is delivered, as the next choice rests on it
fn remember(ntwk: &str) -> Result<(), String> {
    let mut took: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    if STATE.with(|st| st.produces) {
        for ids in texts(Some(&ok(accepted_before(format!("{}{}", ID, ntwk), RULES.to_string()))?)).chunks(256) {
            for e in items(&ok(node_events(ids.to_vec()))?).iter().map(read) {
                if let Says::Tag { pack, tag, .. } = e.says {
                    took.entry((pack, tag)).or_default().insert(e.id);
                }
            }
        }
    }
    STATE.with_mut(|st| {
        if let Some(p) = st.ntwks.get_mut(ntwk) {
            (p.took, p.remembers) = (took, true);
        }
    });
    Ok(())
}

/// Note what more of a packs ntwk is final, and write it. For one whose members are known
fn settle(ntwk: &str) {
    let input = format!("{}{}", ID, ntwk);
    let why = |e: String| log(format!("packs-rules: what's final of {}: {}", &ntwk[..12], e));
    match ok(quorum_final(input.clone(), RULES.to_string())) {
        Ok(new) => STATE.with_mut(|st| {
            if let Some(p) = st.ntwks.get_mut(ntwk) {
                p.finals.extend(texts(Some(&new)).iter().map(|id| bare(ID, id).to_string()));
            }
        }),
        Err(e) => return why(e),
    }
    if STATE.with(|st| st.produces) {
        match quorum_write(input, RULES.to_string()) {
            Ok(id) => {
                STATE.with_mut(|st| st.consensus.insert(id));
            }
            Err(e) => why(e),
        }
    }
}

#[export(name = "ntwk:packs/rules.noted")]
fn noted(msg: Vec<u8>) -> Value {
    let answer = |events: Vec<Value>, policy: bool| rec("noted", vec![("events", list("stored-event", events)), ("policy", Value::Bool(policy))]);
    let none = || answer(Vec::new(), false);
    if !STATE.is_set() {
        return none();
    }
    let Value::Option { value: Some(n), .. } = notification(msg) else { return none() };
    let (ids, own) = read_of(items(field(&n, "stored").unwrap_or(&Value::Bool(false))));
    if ids.is_empty() && own.is_empty() {
        return none();
    }
    let got = match ok(node_events(ids)) {
        Ok(got) => got,
        Err(e) => {
            log(format!("packs-rules: reading what the node stored: {}", e));
            return none();
        }
    };
    let (mut stored, mut policy) = (Vec::new(), false);
    let mut of: BTreeMap<String, Vec<Ev>> = BTreeMap::new();
    for ev in items(&got).iter().map(read) {
        stored.push(rec("stored-event", vec![("id", s(&ev.id)), ("scopes", strings(&[ev.ntwk.clone()]))]));
        of.entry(ev.ntwk.clone()).or_default().push(ev);
    }
    // whose packs ntwk's members said more
    let mut heard: BTreeSet<String> = BTreeSet::new();
    for (ntwk, evs) in of {
        if let Some(packs) = STATE.with(|st| st.members.get(&ntwk).cloned()) {
            // a member's accepts: for the quorum rule to read, and here only to sync
            STATE.with_mut(|st| st.ntwks.entry(ntwk.clone()).or_insert_with(|| Packs::new(&ntwk)).ids.extend(evs.into_iter().map(|e| e.id)));
            heard.insert(packs);
            continue;
        }
        let tags = evs.iter().any(|e| matches!(e.says, Says::Tag { .. }));
        if tags && !STATE.with(|st| st.ntwks.get(&ntwk).is_some_and(|p| p.remembers || p.abstains)) {
            STATE.with_mut(|st| {
                st.ntwks.entry(ntwk.clone()).or_insert_with(|| Packs::new(&ntwk));
            });
            if let Err(e) = remember(&ntwk) {
                log(format!("packs-rules: accepting nothing more of {}, as what this node accepted before can't be read: {}", &ntwk[..12], e));
                STATE.with_mut(|st| st.ntwks.get_mut(&ntwk).unwrap().abstains = true);
            }
        }
        let new = causal_take(ntwk.clone(), list("given", evs.iter().map(given).collect()));
        let accepts = STATE.with_mut(|st| {
            let p = st.ntwks.entry(ntwk.clone()).or_insert_with(|| Packs::new(&ntwk));
            let before = p.here();
            for ev in evs {
                p.ids.insert(ev.id.clone());
                p.events.entry(ev.id.clone()).or_insert(ev);
            }
            let mut accepts = Vec::new();
            for place in items(&new) {
                let id = text(field(place, "id"));
                p.deliver(&id);
                if let Some(e) = p.events.get(&id).filter(|e| e.passed) {
                    accepts.push(rec("accepted", vec![("event", s(&format!("{}{}", ID, id))), ("follows", strings(&named(e.after.iter().cloned())))]));
                }
            }
            policy |= before != p.here();
            accepts
        });
        let input = format!("{}{}", ID, ntwk);
        if STATE.with(|st| st.ntwks[&ntwk].members().is_some() && st.ntwks[&ntwk].outputs.is_empty()) {
            // its members' accepts sync with it from now on
            match ok(quorum_outputs(input.clone(), RULES.to_string())) {
                Ok(all) => STATE.with_mut(|st| {
                    let all: Vec<String> = texts(Some(&all)).iter().map(|o| bare(ID, o).to_string()).collect();
                    st.members.extend(all.iter().map(|o| (o.clone(), ntwk.clone())));
                    st.ntwks.get_mut(&ntwk).unwrap().outputs = all;
                }),
                Err(e) => log(format!("packs-rules: the members of {}: {}", &ntwk[..12], e)),
            }
            // some may have come before it
            heard.insert(ntwk.clone());
            policy = true;
        }
        if !accepts.is_empty() && STATE.with(|st| st.produces && !st.ntwks[&ntwk].abstains) {
            // what the node couldn't take goes with the next ones, or at the next start
            if let Err(e) = write_accepts(input, RULES.to_string(), list("accepted", accepts)) {
                log(format!("packs-rules: writing what counts of {}: {}", &ntwk[..12], e));
            }
        }
    }
    for (ntwk, id) in own {
        let packs = STATE.with_mut(|st| {
            st.ntwks.entry(ntwk.clone()).or_insert_with(|| Packs::new(&ntwk)).ids.insert(id.clone());
            st.members.get(&ntwk).cloned()
        });
        // this node is a member: its word goes to the others
        if let Some(packs) = packs {
            stored.push(rec("stored-event", vec![("id", s(&id)), ("scopes", strings(&[ntwk]))]));
            heard.insert(packs);
        }
    }
    heard.iter().for_each(|ntwk| settle(ntwk));
    answer(stored, policy)
}

// ── ntwk:sync/app: a packs ntwk syncs with whoever has it, and with it its members' accepting ntwks ──

#[export(name = "ntwk:sync/app.key")]
fn app_key() -> String {
    my_key()
}

#[export(name = "ntwk:sync/app.sign")]
fn app_sign(data: Vec<u8>) -> Result<Vec<u8>, String> {
    let sig = key_sign(KEY.to_string(), data)?;
    unhex(&sig).filter(|b| b.len() == 64).ok_or_else(|| "sign: not 64 bytes".to_string())
}

#[export(name = "ntwk:sync/app.nonce")]
fn app_nonce() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

#[export(name = "ntwk:sync/app.knows")]
fn app_knows(_key: String) -> bool {
    STATE.is_set()
}

/// What this node syncs, with anyone: the packs ntwks here or followed, and their members' accepting ntwks
fn synced(st: &State) -> BTreeSet<&String> {
    st.ntwks.values().filter(|p| p.here() || p.wanted).flat_map(|p| p.outputs.iter().chain([&p.id])).collect()
}

#[export(name = "ntwk:sync/app.offer")]
fn app_offer(_key: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| synced(st).into_iter().cloned().collect())
}

#[export(name = "ntwk:sync/app.take-up")]
fn app_take_up(key: String, scope: String) -> bool {
    // another node of mine has a packs ntwk: so do I. Or it's a member's accepts, and the genesis that says so is
    // on its way
    let mine = is_hex(&scope) && !key.is_empty() && key == my_key();
    if mine {
        want(&scope);
    } else if is_hex(&scope) && STATE.is_set() {
        // someone else's may name this node: the packs core asks them what it is
        STATE.with_mut(|st| st.offered.push(scope));
    }
    mine
}

fn under<'a>(ids: &'a BTreeSet<String>, prefix: &str) -> Vec<&'a String> {
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).collect()
}

#[export(name = "ntwk:sync/app.ids")]
fn app_ids(scope: String, prefix: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with_mut(|st| {
        // listing one event by its whole id: what a peer that holds it said so for (see held)
        if let Some(held) = st.asked.get_mut(&prefix) {
            *held = true;
        }
    });
    STATE.with(|st| st.ntwks.get(&scope).map(|c| under(&c.ids, &prefix).into_iter().cloned().collect()).unwrap_or_default())
}

/// The sum mod 2^256 of ids, as 64 hex
fn sum(ids: &[&String]) -> String {
    let mut acc = [0u64; 4];
    for id in ids {
        let mut carry = 0u128;
        for limb in (0..4).rev() {
            let part = id.get(limb * 16..limb * 16 + 16).and_then(|p| u64::from_str_radix(p, 16).ok()).unwrap_or(0);
            let t = acc[limb] as u128 + part as u128 + carry;
            acc[limb] = t as u64;
            carry = t >> 64;
        }
    }
    acc.iter().map(|l| format!("{:016x}", l)).collect()
}

#[export(name = "ntwk:sync/app.fingerprints")]
fn app_fingerprints(scope: String, prefixes: Vec<String>) -> Value {
    let empty = BTreeSet::new();
    let items = if !STATE.is_set() {
        Vec::new()
    } else {
        STATE.with(|st| {
            let ids = st.ntwks.get(&scope).map(|c| &c.ids).unwrap_or(&empty);
            prefixes
                .iter()
                .map(|p| {
                    let these = under(ids, p);
                    rec("fingerprint", vec![("sum", s(&sum(&these))), ("count", Value::U64(these.len() as u64))])
                })
                .collect()
        })
    };
    list("fingerprint", items)
}

#[export(name = "ntwk:sync/app.in-scopes")]
fn app_in_scopes(scopes: Vec<String>, ids: Vec<String>) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| ids.into_iter().filter(|i| scopes.iter().any(|sc| st.ntwks.get(sc).map_or(false, |c| c.ids.contains(i)))).collect())
}

#[export(name = "ntwk:sync/app.scopes-of")]
fn app_scopes_of(t: Vec<u8>) -> Vec<String> {
    match ok(read_event(t)) {
        Ok(e) => vec![read(&e).ntwk],
        Err(_) => Vec::new(),
    }
}

#[export(name = "ntwk:sync/app.get")]
fn app_get(ids: Vec<String>) -> Value {
    let mut files = ok(node_files(named(ids))).unwrap_or_else(|_| list("event-file", Vec::new()));
    // named as the protocol asked for them
    if let Value::List { items, .. } = &mut files {
        for (n, v) in items.iter_mut().filter_map(|f| if let Value::Record { fields, .. } = f { Some(fields) } else { None }).flatten() {
            if n == "id" {
                *v = s(bare(ID, &text(Some(v))));
            }
        }
    }
    files
}

#[export(name = "ntwk:sync/app.admit")]
fn app_admit(file: Vec<u8>) -> Result<String, String> {
    node_admit(file).map(|id| bare(ID, &id).to_string())
}
