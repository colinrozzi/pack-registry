//! A packs ntwk's rules, as a packr package: see rules.pact for the events, which of them count, and what a
//! pack's name means.
//!
//! It keeps every event this node holds, by packs ntwk. ntwk-causal hands it each once its parents have been,
//! so it judges each once, by the accepted events it descends from (`Packs::deliver`). It learns of events
//! from the node's watch only (the packs core passes each notification to `noted`), so an event this node
//! writes counts when the node has stored it, like any other. What it accepts it has ntwk-client write, as a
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
#[import(module = "ntwk:client/accepting", name = "accept")]
fn write_accepts(input: String, rules: String, events: Value) -> Result<String, String>;
#[import(module = "ntwk:client/accepting", name = "output")]
fn output(input: String, rules: String) -> Result<String, String>;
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
const RULES: &str = "packs 1";
/// The longest name or version, in bytes
const MAX_NAME: usize = 64;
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
    Packs { name: String },
    /// this key may release this pack, or no longer
    May { pack: String, key: String, may: bool },
    Release(Release),
    Nothing,
}

#[derive(PartialEq)]
struct Release {
    pack: String,
    version: String,
    kind: String,
    hash: String,
    pieces: Vec<String>,
    manifest: String,
}

impl Release {
    /// Whether it's the same thing as another of its version. Which pieces its bytes are in isn't part of
    /// that: they follow from the hash, or they're wrong
    fn same(&self, other: &Release) -> bool {
        (&self.kind, &self.hash, &self.manifest) == (&other.kind, &other.hash, &other.manifest)
    }
}

struct Ev {
    id: String,
    /// the ntwk it's in
    ntwk: String,
    author: String,
    says: Says,
    parents: Vec<String>,
    /// once delivered: the accepted events it follows, its parents or, for one that doesn't count,
    /// what that follows. If it's accepted, its accept's parents are it and these ones' accepts
    follows: BTreeSet<String>,
    /// once accepted: where it is in the order, and the accepted events up to it, itself among them
    accepted: Option<(u32, Past)>,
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
            wanted: false,
        }
    }

    /// Its genesis's author and name, once here, if it's a packs ntwk's
    fn genesis(&self) -> Option<(&str, &str)> {
        match self.events.get(&self.id) {
            Some(Ev { author, says: Says::Packs { name }, accepted: Some(_), .. }) => Some((author, name)),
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
            Says::Nothing => false,
        }
    }

    /// Judge an event whose parents have all been: ntwk-causal's order. It's judged by what it follows,
    /// so once is enough
    fn deliver(&mut self, id: &str) {
        let Some(e) = self.events.get(id) else { return };
        let mut follows = BTreeSet::new();
        for p in e.parents.iter().filter_map(|p| self.events.get(p)) {
            match p.accepted {
                Some(_) => follows.extend([p.id.clone()]),
                None => follows.extend(p.follows.iter().cloned()),
            }
        }
        let (mut depth, mut past) = (0, Past::default());
        for (d, p) in follows.iter().filter_map(|f| self.events[f].accepted.as_ref()) {
            depth = depth.max(d + 1);
            past.add(p);
        }
        let accepted = self.judge(e, &past).then(|| {
            let n = self.accepted.len();
            past.insert(n);
            match &e.says {
                Says::May { pack, key, .. } => self.may.entry((pack.clone(), key.clone())).or_default().push(n),
                Says::Release(r) => {
                    self.releases.entry((r.pack.clone(), r.version.clone())).or_default().push(n);
                    self.pieces.extend(r.pieces.iter().cloned());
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
    /// my key: my nodes know each other by it, whoever signs
    me: String,
    /// by id. One whose genesis isn't here yet too: its events may be stored before it, and wait
    ntwks: BTreeMap<String, Packs>,
    /// this node has its key, to sign what counts with
    produces: bool,
    /// each ntwk the node told of, and the one these rules write of it: what they'd accept, if it's one of
    /// packs
    outputs: BTreeMap<String, String>,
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

/// Whether this can name a pack or a version: a name of one is `pack:<name>@<version>`
fn is_name(x: &str) -> bool {
    !x.is_empty() && x.len() <= MAX_NAME && x.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
}

/// Whether this can be a packs ntwk's name: one line
fn is_title(x: &str) -> bool {
    !x.trim().is_empty() && x.len() <= MAX_NAME && !x.contains(char::is_control)
}

/// An event as ntwk-client read it, as these rules see it
fn read(e: &Value) -> Ev {
    let body = as_bytes(field(e, "body"));
    Ev {
        id: bare(ID, &text(field(e, "id"))).to_string(),
        ntwk: bare(ID, &text(field(e, "sm"))).to_string(),
        author: bare(ED25519, &text(field(e, "author"))).to_string(),
        says: core::str::from_utf8(&body).ok().and_then(says).unwrap_or(Says::Nothing),
        parents: texts(field(e, "parents")).iter().map(|p| bare(ID, p).to_string()).collect(),
        follows: BTreeSet::new(),
        accepted: None,
    }
}

fn says(body: &str) -> Option<Says> {
    let (head, rest) = body.split_once("\n\n").unwrap_or((body, ""));
    // the first line that says it
    let get = |name: &str| head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or("");
    let hex = |algorithm: &str, x: &str| Some(bare(algorithm, x).to_string()).filter(|h| !h.is_empty());
    let name = |x: &str| is_name(x).then(|| x.to_string());
    Some(match get("kind") {
        "packs" => Says::Packs { name: Some(get("name")).filter(|n| is_title(n))?.to_string() },
        kind @ ("publisher" | "remove") => Says::May { pack: name(get("pack"))?, key: hex(ED25519, get("key"))?, may: kind == "publisher" },
        "release" => {
            let pieces: Option<Vec<String>> = head.lines().filter_map(|l| l.strip_prefix("piece ")).map(|p| hex(ID, p)).collect();
            let kind = Some(get("type")).filter(|t| *t == "actor" || (*t == "module" && rest.is_empty()))?.to_string();
            Says::Release(Release { pack: name(get("pack"))?, version: name(get("version"))?, kind, hash: hex(ID, get("hash"))?, pieces: pieces.filter(|p| !p.is_empty())?, manifest: rest.to_string() })
        }
        _ => return None,
    })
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
            ("clashes", Value::Bool(clashes)),
        ],
    )
}

fn packs_value(p: &Packs) -> Value {
    let all = p.all();
    let (author, name) = p.genesis().unwrap_or_default();
    let publishers = p
        .may
        .keys()
        .filter(|(pack, key)| key != author && p.may(pack, key, &all))
        .map(|(pack, key)| rec("publisher", vec![("pack", s(pack)), ("key", s(key))]))
        .collect();
    rec(
        "packs",
        vec![
            ("id", s(&p.id)),
            ("name", s(name)),
            ("author", s(author)),
            ("publishers", list("publisher", publishers)),
            ("events", Value::U32(p.accepted.len() as u32)),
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

/// Write an event of a packs ntwk, or, with none, the genesis of a new one. Answers its id
fn publish(key: &str, ntwk: Option<&str>, parents: Vec<String>, body: String) -> Result<String, String> {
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
        STATE.set(State { me: me.clone(), ntwks: BTreeMap::new(), produces, outputs: BTreeMap::new(), asked: BTreeMap::new() });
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
    let items = if STATE.is_set() { STATE.with(|st| st.ntwks.values().filter(|p| p.here() || p.wanted).map(packs_value).collect()) } else { Vec::new() };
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

/// What a pack's name means: the bytes with this hash, or the release of this version
enum Named<'a> {
    Hash(&'a str),
    Version(&'a str, &'a str),
}

fn pack_name(name: &str) -> Option<Named<'_>> {
    let x = name.strip_prefix("pack:")?;
    match x.split_once('@') {
        Some((pack, version)) => (is_name(pack) && is_name(version)).then_some(Named::Version(pack, version)),
        None => Some(bare(ID, x)).filter(|h| !h.is_empty()).map(Named::Hash),
    }
}

#[export(name = "ntwk:packs/rules.find")]
fn find(ntwk: String, name: String) -> Value {
    let r = (|| {
        set_up()?;
        let what = pack_name(&name).ok_or_else(|| format!("a pack is pack:<name>@<version> or pack:sha256:<64 hex>, not {}", name))?;
        STATE.with(|st| {
            let of: Vec<&Packs> = st.ntwks.values().filter(|p| p.here() && (ntwk.is_empty() || p.id == ntwk)).collect();
            let found: Vec<Value> = match what {
                Named::Hash(hash) => of.iter().flat_map(|p| p.releases.values().flatten().filter(|n| p.release(**n).hash == hash).map(|n| release_value(p, *n, false))).collect(),
                Named::Version(pack, version) => {
                    let p = match of.as_slice() {
                        [p] => p,
                        [] => return Err("no packs ntwk is here".to_string()),
                        _ => return Err(format!("{} could be in more than one packs ntwk: say which, of {}", name, of.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", "))),
                    };
                    let (ns, clashes) = p.releases.get(&(pack.to_string(), version.to_string())).map(|ns| p.version(ns)).unwrap_or_default();
                    if clashes {
                        let each: Vec<String> = ns.iter().map(|n| (p.nth(*n).0, p.release(*n))).map(|(e, r)| format!("  pack:{}{} ({}) by {}, release {}", ID, r.hash, r.kind, e.author, e.id)).collect();
                        return Err(format!("{} was released as different things at once, so it's none of them. Name one by its hash:\n{}", name, each.join("\n")));
                    }
                    ns.iter().map(|n| release_value(p, *n, false)).collect()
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

#[export(name = "ntwk:packs/rules.naming")]
fn naming(piece: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| st.ntwks.values().filter(|p| p.pieces.contains(&piece)).map(|p| p.id.clone()).collect())
}

#[export(name = "ntwk:packs/rules.start")]
fn start(name: String, key: String) -> Value {
    string((|| {
        set_up()?;
        let name = name.trim();
        if !is_title(name) {
            return Err(format!("a packs ntwk's name is one line, at most {} bytes", MAX_NAME));
        }
        publish(&key, None, Vec::new(), format!("kind packs\nname {}\nnonce {:016x}\n", name, random_u64()))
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
fn release(ntwk: String, pack: String, version: String, kind: String, hash: String, pieces: Vec<String>, manifest: String, key: String) -> Value {
    string((|| {
        for (what, name) in [("pack", &pack), ("version", &version)] {
            if !is_name(name) {
                return Err(misnamed(what, name));
            }
        }
        if kind == "module" && !manifest.is_empty() {
            return Err("a module has no manifest: it runs with its session's grants".to_string());
        }
        let mut body = format!("kind release\npack {}\nversion {}\ntype {}\nhash {}{}\n", pack, version, kind, ID, hash);
        for p in &pieces {
            body.push_str(&format!("piece {}{}\n", ID, p));
        }
        if !manifest.is_empty() {
            body.push('\n');
            body.push_str(&manifest);
        }
        if !matches!(says(&body), Some(Says::Release(_))) {
            return Err("a release is of a module or an actor, by its hash and its pieces' (64 hex)".to_string());
        }
        let parents = heads(&ntwk, &key, |p, who, all| {
            let name = p.genesis().map_or("", |(_, name)| name);
            if !p.may(&pack, who, all) {
                return Err(format!("{} may not release {} in {}: its creator lets it with `pack-registry publisher {} {}`", who, pack, name, pack, who));
            }
            match p.released(&pack, &version, all) {
                Some(n) => Err(format!("{}@{} is released already, and a version is released once: it's pack:{}{}", pack, version, ID, p.release(n).hash)),
                None => Ok(()),
            }
        })?;
        publish(&key, Some(&ntwk), parents, body)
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

#[export(name = "ntwk:packs/rules.held")]
fn held(id: String) -> bool {
    STATE.is_set() && STATE.with_mut(|st| *st.asked.entry(id).or_insert(false))
}

/// An event as ntwk-causal takes it. It waits for every parent: see rules.pact
fn given(e: &Ev) -> Value {
    let all = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    rec("given", vec![("id", s(&e.id)), ("ntwk", s(&e.ntwk)), ("parents", strings(&e.parents)), ("waits-for", all)])
}

/// Of the events the node told of, the ids of all but the accepts these rules wrote: there may be as many as
/// events, and they needn't be read. The node tells of what an output is of first, as it was there first
fn read_of(stored: &[Value]) -> Vec<String> {
    if !STATE.with(|st| st.produces) {
        return stored.iter().map(|e| text(field(e, "id"))).collect();
    }
    let mut ids = Vec::new();
    for e in stored {
        let ntwk = text(field(e, "sm"));
        let (known, own) = STATE.with(|st| (st.outputs.contains_key(&ntwk), st.outputs.values().any(|o| *o == ntwk)));
        if own {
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
    ids
}

#[export(name = "ntwk:packs/rules.noted")]
fn noted(msg: Vec<u8>) -> Value {
    let answer = |events: Vec<Value>, policy: bool| rec("noted", vec![("events", list("stored-event", events)), ("policy", Value::Bool(policy))]);
    let none = || answer(Vec::new(), false);
    if !STATE.is_set() {
        return none();
    }
    let Value::Option { value: Some(n), .. } = notification(msg) else { return none() };
    let ids = read_of(items(field(&n, "stored").unwrap_or(&Value::Bool(false))));
    if ids.is_empty() {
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
    for (ntwk, evs) in of {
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
                if let Some(e) = p.events.get(&id).filter(|e| e.accepted.is_some()) {
                    accepts.push(rec("accepted", vec![("event", s(&format!("{}{}", ID, id))), ("follows", strings(&named(e.follows.iter().cloned())))]));
                }
            }
            policy |= before != p.here();
            accepts
        });
        if !accepts.is_empty() && STATE.with(|st| st.produces) {
            // what the node couldn't take goes with the next ones, or at the next start
            if let Err(e) = write_accepts(format!("{}{}", ID, ntwk), RULES.to_string(), list("accepted", accepts)) {
                log(format!("packs-rules: writing what counts of {}: {}", &ntwk[..12], e));
            }
        }
    }
    answer(stored, policy)
}

// ── ntwk:sync/app: a packs ntwk syncs with whoever has it ───────────────────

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

#[export(name = "ntwk:sync/app.offer")]
fn app_offer(_key: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| st.ntwks.values().filter(|p| p.here() || p.wanted).map(|p| p.id.clone()).collect())
}

#[export(name = "ntwk:sync/app.take-up")]
fn app_take_up(key: String, scope: String) -> bool {
    // another node of mine has a packs ntwk: so do I
    let mine = is_hex(&scope) && !key.is_empty() && key == my_key();
    if mine {
        want(&scope);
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
