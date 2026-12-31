//! What the gateway may ask the packs core: see reads.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "reads.pact");

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

/// The core's id
static CORE: StateCell<String> = StateCell::new();

fn ask(f: &str, args: Vec<String>) -> Value {
    let core = if CORE.is_set() { CORE.with(|c| c.clone()) } else { String::new() };
    let args = Value::Tuple(args.into_iter().map(Value::String).collect());
    rpc_call(core, format!("ntwk:packs/core.{}", f), args, Value::Option { inner_type: ValueType::U64, value: None })
}

#[export(name = "ntwk:packs/reads.setup")]
fn setup(core: String) -> Value {
    CORE.set(core);
    Value::Result { ok_type: ValueType::Tuple(vec![]), err_type: ValueType::String, value: Ok(Box::new(Value::Tuple(vec![]))) }
}

#[export(name = "ntwk:packs/reads.ntwks")]
fn ntwks() -> Value {
    ask("ntwks", vec![])
}

#[export(name = "ntwk:packs/reads.releases")]
fn releases(ntwk: String) -> Value {
    ask("releases", vec![ntwk])
}

#[export(name = "ntwk:packs/reads.tags")]
fn tags(ntwk: String) -> Value {
    ask("tags", vec![ntwk])
}

#[export(name = "ntwk:packs/reads.fetch")]
fn fetch(ntwk: String, name: String) -> Value {
    ask("fetch", vec![ntwk, name])
}

#[export(name = "ntwk:packs/reads.piece")]
fn piece(hash: String) -> Value {
    ask("piece", vec![hash])
}
