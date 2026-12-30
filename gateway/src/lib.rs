//! The gateway's entry: see gateway.pact.
//!
//! A connection is read until its request is whole. What's then to be sent goes a part at a time, at most a piece of a
//! pack, and every connection has a turn before the next part of any: a large pack holds up no one. One
//! that isn't reading does, once the sockets are full, but for no longer than a send may take.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "gateway.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);

#[import(module = "theater:simple/tcp", name = "listen")]
fn tcp_listen(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "activate")]
fn tcp_activate(conn: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-active")]
fn tcp_set_active(conn: String, mode: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-write-timeout")]
fn tcp_set_write_timeout(ms: u64) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "send")]
fn tcp_send(conn: String, data: Vec<u8>) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

#[import(module = "theater:simple/timer", name = "set-interval")]
fn set_interval(name: String, ms: u64) -> Result<String, String>;
#[import(module = "theater:simple/timer", name = "clear-interval")]
fn clear_interval(name: String) -> Result<(), String>;

#[import(module = "ntwk:packs/reads", name = "setup")]
fn reads_setup(core: String) -> Result<(), String>;
#[import(module = "ntwk:packs/reads", name = "ntwks")]
fn reads_ntwks() -> Value;
#[import(module = "ntwk:packs/reads", name = "releases")]
fn reads_releases(ntwk: String) -> Value;
#[import(module = "ntwk:packs/reads", name = "tags")]
fn reads_tags(ntwk: String) -> Value;
#[import(module = "ntwk:packs/reads", name = "fetch")]
fn reads_fetch(ntwk: String, name: String) -> Value;
#[import(module = "ntwk:packs/reads", name = "piece")]
fn reads_piece(hash: String) -> Value;

/// The longest request, all its headers in it
const MAX_REQUEST: usize = 8 * 1024;

/// The most sent at once: as much as a piece of a pack
const PART: usize = 64 * 1024;

/// How long a send may take. Meanwhile every other connection waits
const SEND_MS: u64 = 5_000;

/// The timer, which runs while there's something to send or to wait for: how often each connection has a turn, and
/// in how many of those the core is asked again how far a fetch is
const TIMER: &str = "turns";
const TURN_MS: u64 = 5;
const ASK_EVERY: u32 = 20;

/// A pack that's asked for
#[derive(Clone)]
struct Wanted {
    /// the packs ntwk's id, or "" for any
    ntwk: String,
    /// pack:...
    name: String,
    head: bool,
    /// HTTP/1.1: sent in chunks, as its length isn't known, so one that breaks off shows
    chunked: bool,
}

enum Part {
    Text(Vec<u8>),
    /// a piece of a pack, by its hash, and whether it goes as a chunk
    Piece(String, bool),
}

enum Conn {
    /// what's come of its request
    Reading(Vec<u8>),
    Fetching(Wanted),
    Sending(VecDeque<Part>),
}

struct State {
    conns: BTreeMap<String, Conn>,
    timer: bool,
    turn: u32,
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

fn text<'a>(v: &'a Value, name: &str) -> &'a str {
    match field(v, name) {
        Some(Value::String(x)) => x,
        _ => "",
    }
}

fn is(v: &Value, name: &str) -> bool {
    matches!(field(v, name), Some(Value::Bool(true)))
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("packs-gateway: {}", e));
    }
    let (ok_type, err_type) = (ValueType::Tuple(vec![]), ValueType::String);
    let value = r.map(|_| Box::new(Value::Tuple(vec![]))).map_err(|e| Box::new(Value::String(e)));
    Value::Result { ok_type, err_type, value }
}

/// What the core answered, if it did
fn ok(v: Value) -> Option<Value> {
    match v {
        Value::Result { value: Ok(v), .. } => Some(*v),
        _ => None,
    }
}

// ── the index ───────────────────────────────────────────────────────────────

fn quoted(x: &str) -> String {
    let mut out = String::from("\"");
    for c in x.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A time in ms since 1970, as `pack-registry ls --json` says it, or null if it's none
fn when(ms: u64) -> String {
    let (days, ms) = (ms / 86_400_000, ms % 86_400_000);
    // to the year 9999
    if (days == 0 && ms == 0) || days >= 2_932_897 {
        return "null".to_string();
    }
    // days to a date, in years that start in March, 400 of which are 146097 days
    let z = days + 719_468;
    let (era, day) = (z / 146_097, z % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let m = (5 * day + 2) / 153;
    let (d, month) = (day - (153 * m + 2) / 5 + 1, if m < 10 { m + 3 } else { m - 9 });
    let year = era * 400 + year + u64::from(month <= 2);
    format!("\"{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z\"", year, month, d, ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn version(r: &Value) -> String {
    let time = if let Some(Value::U64(t)) = field(r, "time") { *t } else { 0 };
    format!(
        "{{\"version\":{},\"kind\":{},\"sha256\":{},\"time\":{},\"description\":{},\"clashes\":{}}}",
        quoted(text(r, "version")),
        quoted(text(r, "kind")),
        quoted(text(r, "hash")),
        when(time),
        quoted(text(r, "description")),
        is(r, "clashes")
    )
}

fn tag(t: &Value) -> String {
    format!("{{\"tag\":{},\"version\":{},\"sha256\":{},\"final\":{}}}", quoted(text(t, "tag")), quoted(text(t, "version")), quoted(text(t, "hash")), is(t, "final"))
}

fn index() -> Option<String> {
    let mut ntwks = Vec::new();
    for n in here()? {
        let id = text(&n, "id");
        let (releases, tags) = (ok(reads_releases(id.to_string()))?, ok(reads_tags(id.to_string()))?);
        // they come by pack, each pack's in order
        let mut packs: Vec<(&str, Vec<String>)> = Vec::new();
        for r in items(Some(&releases)) {
            let pack = text(r, "pack");
            if packs.last().is_none_or(|(p, _)| *p != pack) {
                packs.push((pack, Vec::new()));
            }
            packs.last_mut()?.1.push(version(r));
        }
        let packs: Vec<String> = packs
            .iter()
            .map(|(pack, versions)| {
                let tags: Vec<String> = items(Some(&tags)).iter().filter(|t| text(t, "pack") == *pack).map(tag).collect();
                format!("{{\"name\":{},\"versions\":[{}],\"tags\":[{}]}}", quoted(pack), versions.join(","), tags.join(","))
            })
            .collect();
        ntwks.push(format!("{{\"id\":{},\"name\":{},\"packs\":[{}]}}", quoted(id), quoted(text(&n, "name")), packs.join(",")));
    }
    Some(format!("{{\"ntwks\":[{}]}}\n", ntwks.join(",")))
}

/// The packs ntwks that are here
fn here() -> Option<Vec<Value>> {
    let all = ok(reads_ntwks())?;
    Some(items(Some(&all)).iter().filter(|n| is(n, "here")).cloned().collect())
}

// ── requests ────────────────────────────────────────────────────────────────

fn answer(status: &str, headers: &str, body: Vec<u8>, head: bool) -> Conn {
    let mut parts = VecDeque::from([Part::Text(format!("HTTP/1.1 {}\r\n{}Content-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n", status, headers, body.len()).into_bytes())]);
    if !head {
        parts.extend(body.chunks(PART).map(|c| Part::Text(c.to_vec())));
    }
    Conn::Sending(parts)
}

fn refuse(status: &str, why: &str, head: bool) -> Conn {
    let allow = if status.starts_with("405") { "Allow: GET, HEAD\r\n" } else { "" };
    answer(status, &format!("Content-Type: text/plain; charset=utf-8\r\n{}", allow), format!("{}\n", why).into_bytes(), head)
}

fn not_here(head: bool) -> Conn {
    refuse("404 Not Found", "nothing here goes by that. A tag does once it's final. What there is: /index.json", head)
}

fn starting(head: bool) -> Conn {
    refuse("503 Service Unavailable", "the registry is starting: try again", head)
}

/// With each %XX as the byte it means
fn decoded(x: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut it = x.bytes();
    while let Some(b) = it.next() {
        out.push(if b == b'%' {
            let mut digit = || (it.next()? as char).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}

/// What to do about a whole request
fn requested(request: &[u8]) -> Conn {
    let line = request.split(|b| *b == b'\r').next().and_then(|l| core::str::from_utf8(l).ok()).unwrap_or("");
    let words: Vec<&str> = line.split(' ').collect();
    let (method, target, chunked) = match words[..] {
        [method, target, "HTTP/1.1"] => (method, target, true),
        [method, target, "HTTP/1.0"] => (method, target, false),
        _ => return refuse("400 Bad Request", "not a request of HTTP/1.1", false),
    };
    let head = method == "HEAD";
    if !head && method != "GET" {
        return refuse("405 Method Not Allowed", "this only reads: packs are released through a node", false);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path == "/index.json" {
        return match index() {
            Some(json) => answer("200 OK", "Content-Type: application/json\r\n", json.into_bytes(), head),
            None => starting(head),
        };
    }
    let Some(name) = path.strip_prefix("/pack/").and_then(decoded) else { return not_here(head) };
    let of = match query.split('&').find_map(|q| q.strip_prefix("in=")).map(decoded) {
        Some(None) => return not_here(head),
        Some(of) => of,
        None => None,
    };
    let Some(mut ntwks) = here() else { return starting(head) };
    if let Some(of) = &of {
        ntwks.retain(|n| text(n, "id") == of || text(n, "name") == of);
    }
    let ntwk = match ntwks.as_slice() {
        [] => return not_here(head),
        [n] => text(n, "id").to_string(),
        // bytes are the same whoever released them
        _ if name.starts_with("sha256:") => String::new(),
        _ => {
            let ids: Vec<String> = ntwks.iter().map(|n| format!("  ?in={}", text(n, "id"))).collect();
            return refuse("400 Bad Request", &format!("that could be in more than one packs ntwk: say which\n{}", ids.join("\n")), head);
        }
    };
    fetching(Wanted { ntwk, name: format!("pack:{}", name), head, chunked }).unwrap_or_else(Conn::Fetching)
}

/// Ask for a pack's bytes: the answer, or, while they're still coming, what's wanted
fn fetching(w: Wanted) -> Result<Conn, Wanted> {
    let Some(fetched) = ok(reads_fetch(w.ntwk.clone(), w.name.clone())) else {
        return Ok(match released(&w) {
            Some(false) => not_here(w.head),
            Some(true) => refuse("503 Service Unavailable", "it's released, but no node that's up has all of its bytes: try again later", w.head),
            None => starting(w.head),
        });
    };
    let Some(Value::Option { value: Some(release), .. }) = field(&fetched, "release") else { return Err(w) };
    // its pieces are of any size, so how long it is isn't known
    let coding = if w.chunked { "Transfer-Encoding: chunked\r\n" } else { "" };
    let headers = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n{}X-Sha256: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n", coding, text(release, "hash"));
    let mut parts = VecDeque::from([Part::Text(headers.into_bytes())]);
    if !w.head {
        parts.extend(items(field(release, "pieces")).iter().filter_map(|p| if let Value::String(p) = p { Some(Part::Piece(p.clone(), w.chunked)) } else { None }));
        if w.chunked {
            parts.push_back(Part::Text(b"0\r\n\r\n".to_vec()));
        }
    }
    Ok(Conn::Sending(parts))
}

/// Whether something goes by this name here, though it can't be had. None: the core doesn't say
fn released(w: &Wanted) -> Option<bool> {
    for n in here()? {
        let id = text(&n, "id");
        if !w.ntwk.is_empty() && w.ntwk != id {
            continue;
        }
        let (releases, tags) = (ok(reads_releases(id.to_string()))?, ok(reads_tags(id.to_string()))?);
        let is_named = |r: &Value| format!("pack:sha256:{}", text(r, "hash")) == w.name || (!is(r, "clashes") && format!("pack:{}@{}", text(r, "pack"), text(r, "version")) == w.name);
        if items(Some(&releases)).iter().any(is_named) || items(Some(&tags)).iter().any(|t| is(t, "final") && format!("pack:{}:{}", text(t, "pack"), text(t, "tag")) == w.name) {
            return Some(true);
        }
    }
    Some(false)
}

// ── connections ─────────────────────────────────────────────────────────────

fn drop_conn(conn: &str, why: &str) {
    log(format!("packs-gateway: dropping {}: {}", conn, why));
    let _ = tcp_close(conn.to_string());
}

/// A connection's turn: what's left to do on it, if anything. No state is held here, as this calls others
fn turn(id: &str, conn: Conn, ask: bool) -> Option<Conn> {
    let mut parts = match conn {
        Conn::Reading(_) => return Some(conn),
        Conn::Fetching(w) if !ask => return Some(Conn::Fetching(w)),
        Conn::Fetching(w) => match fetching(w) {
            Ok(Conn::Sending(parts)) => parts,
            Ok(other) => return Some(other),
            Err(w) => return Some(Conn::Fetching(w)),
        },
        Conn::Sending(parts) => parts,
    };
    let data = match parts.pop_front() {
        Some(Part::Text(data)) => data,
        Some(Part::Piece(hash, chunked)) => {
            let Some(Value::List { items, .. }) = ok(reads_piece(hash.clone())) else {
                // what was sent can't be taken back: it breaks off
                drop_conn(id, &format!("piece {} can't be read", hash));
                return None;
            };
            let mut data = if chunked { format!("{:x}\r\n", items.len()).into_bytes() } else { Vec::new() };
            data.extend(items.iter().filter_map(|b| if let Value::U8(b) = b { Some(*b) } else { None }));
            if chunked {
                data.extend(b"\r\n");
            }
            data
        }
        None => Vec::new(),
    };
    if !data.is_empty() {
        if let Err(e) = tcp_send(id.to_string(), data) {
            drop_conn(id, &e);
            return None;
        }
    }
    if parts.is_empty() {
        let _ = tcp_close(id.to_string());
        return None;
    }
    Some(Conn::Sending(parts))
}

fn give_turn(id: &str, ask: bool) {
    let Some(conn) = STATE.with_mut(|st| st.conns.remove(id)) else { return };
    if let Some(conn) = turn(id, conn, ask) {
        STATE.with_mut(|st| st.conns.insert(id.to_string(), conn));
    }
}

/// Have the timer run while a connection has something to wait for
fn keep_time() -> Result<(), String> {
    let (runs, wanted) = STATE.with(|st| (st.timer, st.conns.values().any(|c| !matches!(c, Conn::Reading(_)))));
    if runs == wanted {
        return Ok(());
    }
    if wanted {
        set_interval(TIMER.to_string(), TURN_MS)?;
    } else {
        clear_interval(TIMER.to_string())?;
    }
    STATE.with_mut(|st| st.timer = wanted);
    Ok(())
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:packs/gateway.setup")]
fn setup(core: String, listen: String) -> Value {
    unit((|| {
        STATE.set(State { conns: BTreeMap::new(), timer: false, turn: 0 });
        reads_setup(core)?;
        tcp_set_write_timeout(SEND_MS)?;
        tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e))?;
        log(format!("packs-gateway: serving on {}", listen));
        Ok(())
    })())
}

#[export(name = "theater:simple/timer.handle-tick")]
fn handle_tick(_name: String) -> Value {
    let (ids, ask) = STATE.with_mut(|st| {
        st.turn = st.turn.wrapping_add(1);
        (st.conns.keys().cloned().collect::<Vec<_>>(), st.turn % ASK_EVERY == 0)
    });
    for id in ids {
        give_turn(&id, ask);
    }
    unit(keep_time())
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    if let Err(e) = tcp_activate(conn.clone()) {
        return unit(Err(e));
    }
    STATE.with_mut(|st| st.conns.insert(conn.clone(), Conn::Reading(Vec::new())));
    unit(tcp_set_active(conn, "active".to_string()))
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    let _ = tcp_close(conn);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Vec<u8>) -> Value {
    // its request so far, once that's whole or too long. What comes after a request is left
    let request = STATE.with_mut(|st| match st.conns.get_mut(&conn) {
        Some(Conn::Reading(request)) => {
            request.extend(data);
            let end = request.windows(4).position(|w| w == b"\r\n\r\n");
            (end.is_some() || request.len() > MAX_REQUEST).then(|| (core::mem::take(request), end))
        }
        _ => None,
    });
    if let Some((request, end)) = request {
        let next = match end {
            Some(end) if end <= MAX_REQUEST => requested(&request[..end]),
            _ => refuse("431 Request Header Fields Too Large", "a request is at most 8 KiB", false),
        };
        STATE.with_mut(|st| st.conns.insert(conn.clone(), next));
        give_turn(&conn, false);
        return unit(keep_time());
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    STATE.with_mut(|st| st.conns.remove(&conn));
    unit(keep_time())
}
