//! pack-registry's root actor: see app.pact.
//!
//! Its children are spawned from manifests with the blanks filled in: the core's lives beside it
//! (`core/`), the node's is ntwk-host's, given through setup. Each asks for a share of what this
//! actor was granted, and Theater refuses a child that asks for more. What each runs is a built-in
//! package of its host's, by the manifest's name, or the bytes given through setup-from.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "app.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "panic")]
fn die(reason: String) -> Result<(), String>;

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "spawn")]
fn rt_spawn(manifest: String, init_state: Value, wasm: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "stop-actor")]
fn rt_stop(id: String) -> Value;

#[import(module = "theater:simple/lifecycle", name = "monitor")]
fn monitor(subject: String) -> Result<(), String>;

const CORE_MANIFEST: &str = include_str!("../../core/manifest.toml");
const GATEWAY_MANIFEST: &str = include_str!("../../gateway/manifest.toml");


/// The most times a child is started again before this gives up on it
const MAX_RESTARTS: u32 = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Node,
    Core,
    Gateway,
}

/// The children's wasms, for as long as this runs: a child that ends is started again from them
struct Wasms {
    node: Vec<u8>,
    core: Vec<u8>,
}

struct State {
    /// none: its host has them built in, by the names in the manifests
    wasms: Option<Wasms>,
    /// what the node runs with: ntwk's node/manifest.toml
    node_manifest: String,
    /// the folder of its node's store, and the one its core keeps packs' bytes in
    store: String,
    bytes: String,
    sync: String,
    /// the name of another of your keys its core may sign with, or ""
    key: String,
    /// where the gateway serves, or "": there's none
    serve: String,
    /// where this machine's node of a store ntwk syncs, or "": there's none
    store_ntwk: String,
    node: String,
    core: String,
    gateway: String,
    /// children this actor stopped itself: their end isn't a failure
    stopping: Vec<String>,
    restarts: u32,
    gateway_restarts: u32,
}

static STATE: StateCell<State> = StateCell::new();

// ── small things ────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("packs-app: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

/// A variant error arrives over rpc as its debug text: this makes it `case: detail` again
fn readable(m: &str) -> String {
    let m = m.replace('\\', "");
    let Some(at) = m.find("case_name: \"") else { return m };
    let rest = &m[at + 12..];
    let case = &rest[..rest.find('"').unwrap_or(rest.len())];
    match rest.find("String(\"") {
        Some(p) => {
            let d = &rest[p + 8..];
            format!("{}: {}", case, &d[..d.find("\")").unwrap_or(d.len())])
        }
        None => case.to_string(),
    }
}

fn call(actor: &str, f: &str, args: Vec<Value>) -> Result<Value, String> {
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(actor.to_string(), f.to_string(), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::String(m) => readable(&m),
            other => readable(&format!("{:?}", other)),
        }),
        other => Err(format!("{}: {:?}", f, other)),
    }
}

fn get(f: impl FnOnce(&State) -> String) -> String {
    STATE.with(|st| f(st))
}

// ── children ────────────────────────────────────────────────────────────────

/// Spawn a child from its manifest, and watch it
fn spawn(kind: Kind, manifest: String) -> Result<String, String> {
    let init_state = Value::Option { inner_type: ValueType::U64, value: None };
    let bytes = STATE.with(|st| {
        let wasm = st.wasms.as_ref().and_then(|w| match kind {
            Kind::Node => Some(&w.node),
            Kind::Core => Some(&w.core),
            Kind::Gateway => None,
        });
        wasm.map(|w| Box::new(Value::List { elem_type: ValueType::U8, items: w.iter().map(|b| Value::U8(*b)).collect() }))
    });
    let wasm = Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: bytes };
    let id = match rt_spawn(format!("inline:{}", manifest), init_state, wasm) {
        Value::Result { value: Ok(v), .. } => match *v {
            Value::String(id) => id,
            other => return Err(format!("spawn: {:?}", other)),
        },
        Value::Result { value: Err(e), .. } => return Err(format!("spawn: {}", readable(&format!("{:?}", e)))),
        other => return Err(format!("spawn: {:?}", other)),
    };
    monitor(id.clone())?;
    Ok(id)
}

fn start_node() -> Result<(), String> {
    let (manifest, store) = STATE.with(|st| (st.node_manifest.clone(), st.store.clone()));
    let id = spawn(Kind::Node, manifest.replace("{store}", &store))?;
    STATE.with_mut(|st| st.node = id);
    Ok(())
}

fn start_core() -> Result<String, String> {
    let (node, sync, bytes, also) = STATE.with(|st| (st.node.clone(), st.sync.clone(), st.bytes.clone(), st.key.clone()));
    // its node's has a name only once the node has made it
    let mut keys = "\"ntwk-me\", \"ntwk-node-*\"".to_string();
    if !also.is_empty() {
        keys.push_str(&format!(", \"{}\"", also));
    }
    let id = spawn(Kind::Core, CORE_MANIFEST.replace("{listen}", &sync).replace("{bytes}", &bytes).replace("{keys}", &keys))?;
    STATE.with_mut(|st| st.core = id.clone());
    let key = call(&id, "ntwk:packs/peers.setup", vec![s(&node), s(&sync)])?;
    let store_ntwk = get(|st| st.store_ntwk.clone());
    if !store_ntwk.is_empty() {
        call(&id, "ntwk:packs/peers.store", vec![s(&store_ntwk)])?;
    }
    Ok(match key {
        Value::String(k) => k,
        other => format!("{:?}", other),
    })
}

/// Serve what the core has to whoever asks, if there's an address to do it on
fn start_gateway() -> Result<(), String> {
    let (core, serve) = STATE.with(|st| (st.core.clone(), st.serve.clone()));
    if serve.is_empty() {
        return Ok(());
    }
    let id = spawn(Kind::Gateway, GATEWAY_MANIFEST.replace("{listen}", &serve))?;
    STATE.with_mut(|st| st.gateway = id.clone());
    call(&id, "ntwk:packs/gateway.setup", vec![s(&core), s(&serve)]).map(|_| ())
}

/// Stop a child this actor is about to replace
fn stop(id: &str) {
    if id.is_empty() {
        return;
    }
    STATE.with_mut(|st| st.stopping.push(id.to_string()));
    let _ = rt_stop(id.to_string());
}

/// A child ended: start it again, and what depends on it
fn restart(kind: Kind) -> Result<(), String> {
    if kind == Kind::Gateway {
        return restart_gateway();
    }
    let n = STATE.with_mut(|st| {
        st.restarts += 1;
        st.restarts
    });
    if n > MAX_RESTARTS {
        return Err(format!("{:?} ended, and it's been restarted {} times: not again", kind, MAX_RESTARTS));
    }
    log(format!("packs-app: the {:?} ended; starting it again", kind));
    stop(&get(|st| st.gateway.clone()));
    if kind == Kind::Node {
        stop(&get(|st| st.core.clone()));
        start_node()?;
    }
    STATE.with_mut(|st| {
        st.core.clear();
        st.gateway.clear();
    });
    start_core()?;
    start_gateway()
}

/// The gateway answers anyone, so what ends it may be a stranger's doing: that's never a reason for the node and the
/// core to go down. It has a count of its own, and after that the app goes on without it
fn restart_gateway() -> Result<(), String> {
    let n = STATE.with_mut(|st| {
        st.gateway.clear();
        st.gateway_restarts += 1;
        st.gateway_restarts
    });
    if n > MAX_RESTARTS {
        log(format!("packs-app: the gateway ended, and it's been restarted {} times: there's none until the app is started again", MAX_RESTARTS));
    } else {
        log("packs-app: the gateway ended; starting it again".to_string());
        if let Err(e) = start_gateway() {
            log(format!("packs-app: there's no gateway until the app is started again: {}", e));
        }
    }
    Ok(())
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:packs/app.setup")]
fn setup(store: String, bytes: String, sync: String, key: String, node_manifest: String) -> Value {
    set_up(store, bytes, sync, key, node_manifest, String::new(), String::new(), None)
}

#[export(name = "ntwk:packs/app.setup-with-gateway")]
fn setup_with_gateway(store: String, bytes: String, sync: String, key: String, node_manifest: String, serve: String) -> Value {
    set_up(store, bytes, sync, key, node_manifest, serve, String::new(), None)
}

#[export(name = "ntwk:packs/app.setup-with-store")]
fn setup_with_store(store: String, bytes: String, sync: String, key: String, node_manifest: String, serve: String, store_ntwk: String) -> Value {
    set_up(store, bytes, sync, key, node_manifest, serve, store_ntwk, None)
}

#[export(name = "ntwk:packs/app.setup-from")]
fn setup_from(store: String, bytes: String, sync: String, key: String, node_manifest: String, node_wasm: Vec<u8>, core_wasm: Vec<u8>) -> Value {
    set_up(store, bytes, sync, key, node_manifest, String::new(), String::new(), Some(Wasms { node: node_wasm, core: core_wasm }))
}

#[allow(clippy::too_many_arguments)]
fn set_up(store: String, bytes: String, sync: String, key: String, node_manifest: String, serve: String, store_ntwk: String, wasms: Option<Wasms>) -> Value {
    let r = (|| {
        STATE.set(State { wasms, node_manifest, store, bytes, sync, key, serve, store_ntwk, node: String::new(), core: String::new(), gateway: String::new(), stopping: Vec::new(), restarts: 0, gateway_restarts: 0 });
        start_node()?;
        start_core()?;
        start_gateway()?;
        Ok(Value::String(get(|st| st.core.clone())))
    })();
    answer(r, ValueType::String)
}

#[export(name = "ntwk:packs/app.core")]
fn core() -> Value {
    let r = if STATE.is_set() { Ok(get(|st| st.core.clone())).and_then(|c| if c.is_empty() { Err("no core running".to_string()) } else { Ok(Value::String(c)) }) } else { Err("not set up".to_string()) };
    answer(r, ValueType::String)
}

fn to_core(f: &str, args: Vec<Value>) -> Result<Value, String> {
    if !STATE.is_set() {
        return Err("not set up".to_string());
    }
    call(&get(|st| st.core.clone()), &format!("ntwk:packs/peers.{}", f), args)
}

#[export(name = "ntwk:packs/peers.add-peer")]
fn add_peer(address: String) -> Value {
    unit(to_core("add-peer", vec![s(&address)]).map(|_| ()))
}

#[export(name = "ntwk:packs/peers.tick")]
fn tick() -> Value {
    unit(to_core("tick", vec![]).map(|_| ()))
}

#[export(name = "ntwk:packs/peers.connected")]
fn connected() -> Value {
    let r = to_core("connected", vec![]);
    answer(r, ValueType::List(Box::new(ValueType::Record("connected".to_string()))))
}

#[export(name = "ntwk:packs/peers.status")]
fn status() -> Value {
    let r = to_core("status", vec![]);
    answer(r, ValueType::String)
}

#[export(name = "theater:simple/lifecycle-handlers.handle-actor-event")]
fn handle_actor_event(subject: String, event_type: String, _data: Vec<u8>) -> Value {
    if !STATE.is_set() {
        return unit(Ok(()));
    }
    let (expected, kind) = STATE.with_mut(|st| {
        let expected = match st.stopping.iter().position(|x| *x == subject) {
            Some(i) => {
                st.stopping.remove(i);
                true
            }
            None => false,
        };
        let kind = if subject == st.node {
            Some(Kind::Node)
        } else if subject == st.core {
            Some(Kind::Core)
        } else if subject == st.gateway {
            Some(Kind::Gateway)
        } else {
            None
        };
        (expected, kind)
    });
    match kind {
        Some(kind) if !expected => {
            log(format!("packs-app: {} ({:?}): {}", &subject[..8.min(subject.len())], kind, event_type));
            let r = restart(kind);
            if let Err(e) = &r {
                // an app without one of its actors isn't up, so it shouldn't look like it
                let _ = die(e.clone());
            }
            unit(r)
        }
        _ => unit(Ok(())),
    }
}
