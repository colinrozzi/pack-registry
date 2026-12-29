//! What a node's accepting ntwks say (ntwk's accepting/README.md), read from its store as any reader could:
//! with no word from the app.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ntwk_accepting::{accepted, accepting_of};
use ntwk_event::{id_of, parse, vouched};
use ntwk_quorum::{quorum_rules, settled};

/// The rules, as their output names them
pub const RULES: &str = "packs 2";

/// A packs ntwk's accepting ntwk
#[derive(Debug, Clone, PartialEq)]
pub struct Accepts {
    /// its genesis's id, and every accept's
    pub ids: BTreeSet<String>,
    /// the node's key
    pub producer: String,
    /// the events accepted, and for each the events that its accept's parents accept. None for the genesis's,
    /// whose accept follows the output's genesis
    pub graph: BTreeMap<String, BTreeSet<String>>,
}

/// The ids in a store, as its log has them
pub fn stored(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("node/log")).unwrap_or_default().lines().map(|l| l.split(' ').next().unwrap().to_string()).collect()
}

/// The consensus accepts this home's node wrote of a packs ntwk: each event, and its accept's parents
pub fn consensus(home: &Path, packs: &str) -> BTreeMap<String, BTreeSet<String>> {
    let files: Vec<Vec<u8>> = stored(home).iter().map(|id| std::fs::read(home.join("node/events").join(id)).unwrap()).collect();
    let events: Vec<_> = files.iter().map(|f| parse(&f[64..]).unwrap()).collect();
    let of: Vec<_> = events.iter().filter(|e| accepting_of(e) == Some((packs.to_string(), quorum_rules(RULES)))).map(|e| e.id.clone()).collect();
    assert!(of.len() <= 1, "one consensus ntwk of {packs}");
    let mut by_event = BTreeMap::new();
    for e in events.iter().filter(|e| e.ntwk.is_some() && e.ntwk.as_ref() == of.first()) {
        assert!(by_event.insert(settled(e).expect("a consensus accept"), e.parents.iter().cloned().collect()).is_none(), "final once");
    }
    by_event
}

/// What this home's node accepts of a packs ntwk
pub fn accepts(home: &Path, packs: &str) -> Accepts {
    let files: Vec<Vec<u8>> = stored(home).iter().map(|id| std::fs::read(home.join("node/events").join(id)).unwrap()).collect();
    let events: Vec<_> = files.iter().map(|f| parse(&f[64..]).unwrap()).collect();
    // whose node it is, is said: a store has no other node's vouch
    let mine: BTreeSet<String> = events.iter().filter_map(vouched).collect();
    let of: Vec<_> = events.iter().filter(|e| mine.contains(&e.author) && accepting_of(e) == Some((packs.to_string(), RULES.to_string()))).collect();
    assert_eq!(of.len(), 1, "one accepting ntwk of {packs}");
    let genesis = of[0];

    let mine: Vec<_> = events.iter().filter(|e| e.ntwk.as_ref() == Some(&genesis.id)).collect();
    let by_accept: BTreeMap<&str, String> = mine.iter().map(|e| (e.id.as_str(), accepted(e).expect("an accept"))).collect();
    let mut graph = BTreeMap::new();
    for e in &mine {
        assert_eq!(e.author, genesis.author);
        let event = &by_accept[e.id.as_str()];
        let follows: BTreeSet<String> = e.parents.iter().filter(|p| *p != event && **p != genesis.id).map(|p| by_accept[p.as_str()].clone()).collect();
        assert_eq!(e.parents.contains(&genesis.id), follows.is_empty(), "it follows the output's genesis, or accepts");
        assert!(graph.insert(event.clone(), follows).is_none(), "accepted once");
    }
    let ids = mine.iter().map(|e| e.id.clone()).chain([genesis.id.clone()]).collect();
    Accepts { ids, producer: genesis.author.clone(), graph }
}

/// What the parents of an event's accept should accept, by the input alone: its parents or, for one that
/// isn't in `counted`, that one's nearest ancestors that are
pub fn nearest(home: &Path, event: &str, counted: &BTreeSet<&String>) -> BTreeSet<String> {
    let file = std::fs::read(home.join("node/events").join(event)).unwrap();
    assert_eq!(id_of(&file[64..]), event);
    let parents = parse(&file[64..]).unwrap().parents;
    parents.into_iter().flat_map(|p| if counted.contains(&p) { BTreeSet::from([p]) } else { nearest(home, &p, counted) }).collect()
}
