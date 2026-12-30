// A packs ntwk's rules: what its events say, which of them count, what a pack's name means, and who it
// syncs with. A package: the packs core links it with ntwk-sync (to which it gives ntwk:sync/app),
// ntwk-causal (which hands it events after their parents), ntwk-client (its node), and ntwk-accepting and
// ntwk-quorum (which write what this node accepts, and what's final).
//
// A packs ntwk's genesis says what it is, and its creator says who may release each pack. These rules are
// a state machine over it: they take the ntwk any signed event can arrive in, and accept the ones that
// count. The bodies (a <key> is `ed25519:` and 64 hex, a <hash> `sha256:` and 64 hex):
//
//   kind packs\nname <name>\nnonce <n>\n         the genesis. It may name member nodes, for its tags:
//     [quorum <k>\nmember <key>\n...]
//   kind publisher\npack <pack>\nkey <key>\n     the creator: this key may release this pack
//   kind remove\npack <pack>\nkey <key>\n        the creator: it no longer may
//   kind release\npack <pack>\nversion <version>\n[description <line>\n]type <module|actor>\nhash <hash>\n
//     piece <hash>\n...\n[\n<manifest>]          the creator, or a publisher of that pack
//   kind tag\npack <pack>\ntag <tag>\nrelease <hash>\n
//                                               the same: this tag means this release (its event's id)
//
// Each says, too, when its author wrote it: `time <ms>\n`, in ms since 1970, after its kind. That and a release's
// description are told to callers, and decide nothing: an event without them, or with one that makes no sense,
// counts as it would have.
//
// - A description is one line on what the pack is, at most 200 bytes. Each release says its own: one written without
//   a word on it repeats that of the pack's last release.
// - A pack's name, a version and a tag are 1 to 64 of the letters, the digits and `._-+`, so a pack is named by
//   `pack:<name>@<version>` or `pack:<name>:<tag>`. A version is a name too: nothing compares two. A pack named
//   sha256 has no tags, as `pack:sha256:...` is a hash.
// - `hash` is that of all its bytes, and each `piece` that of the next 64 KiB of them (bytes/). An event is
//   at most 1 MiB, which has room for the pieces of a pack of 800 MB.
// - After the blank line, for an actor, is its Theater manifest without its name, version and package.
//   A module has none.
//
// What counts is judged by what its author had seen, the events it descends from, and nothing else. So every
// node judges it alike, whenever it arrives, and once: nothing that comes later changes it.
//
// - A key is a publisher of a pack if its author had seen a `publisher` that says so, and no `remove` but
//   ones a `publisher` it had seen follows. One of each at the same moment is a remove.
// - A version is released once: a release doesn't count if its author had seen one of that pack and version.
//   Two made without seeing each other both do. If they're of different things, the version is an error,
//   which lists them.
//
// - A tag counts if its author had seen the release it names, and that's of the same pack; in a packs ntwk whose
//   genesis names members.
//
// Two tags of one name can't both be what it means, so of those that count a node accepts one only if it descends
// from the one it accepts now for that name, or it has none (ntwk's docs/proposals/QUORUM.md). Which of two rivals
// that is follows from what came first, so it's this node's word: its output has it, and that's read before
// this node chooses again. A tag is final once the quorum of the members has accepted it, and a name means
// its last final one. Only the outputs differ in this: a rival counts, on every node, so what's written next
// follows all of them, and a tag that does settles it.
//
// What's accepted is a graph as well, the input's without the rest: an accepted event follows its parents,
// or, for one that doesn't count, that one's nearest ancestors that do. The order is this graph's, by depth,
// then id. A new event's parents are this graph's heads, so it descends from all its author has seen that
// counts. It's written, too, as a ntwk of this node's own (ntwk's accepting/README.md). The members' sync wherever
// the packs ntwk does, each as a scope of its own, once its genesis is here; no other node's does. What's final is
// written as well, the consensus ntwk, by every node for itself.
//
// Events are signed with my key, ntwk-me, or with another of mine, and each is judged as any key's is. All
// of it syncs as mine.
//
// A packs ntwk is to be read, so it syncs, whole and under its id, with whoever asks: two nodes that both
// have it, or follow it, sync it. A node takes up all that my other nodes have, and of anyone else's what it was
// told to follow, and the ones that name it: a genesis that has this node as a member is the reason to have it.
// What a ntwk is that a peer offers, the peer is asked: its genesis, which goes by its hash, that's its id.
//
// Ids, keys and hashes are named with their algorithm in events and by the node. The protocol wants bare
// hex, and callers are given it: they're 64 hex in all of these exports.

record publisher {
    pack: string,
    key: string,
}

// a packs ntwk
record packs {
    id: string,
    name: string,
    author: string,
    // who may release what, besides its author
    publishers: list<publisher>,
    // the member nodes its genesis names, by their keys, and how many of them make a tag final. 0: none
    quorum: u32,
    members: list<string>,
    // the members' accepting ntwks, in the same order, for `events`. None until its genesis is here
    accepting: list<string>,
    // the events that count so far
    events: u32,
    // and what's here of its members' accepting ntwks
    accepts: u32,
    // false while it's being followed and its genesis hasn't arrived
    here: bool,
}

record release {
    id: string,
    // the packs ntwk it's in
    ntwk: string,
    author: string,
    pack: string,
    version: string,
    // module or actor
    kind: string,
    // of all its bytes, and of each piece of them in turn
    hash: string,
    pieces: list<string>,
    manifest: string,
    // one line on what the pack is, or "": it isn't said, as in a release from before there was one
    description: string,
    // when its author says it was released, in ms since 1970: 0 if it doesn't say, as in one from before
    time: u64,
    // this version was released as something else too: it can't be loaded by its name
    clashes: bool,
}

// a tag of a pack that counts, and that stands: what the tag means now, or one that isn't final and that none
// of its others follows
record tag {
    id: string,
    ntwk: string,
    author: string,
    pack: string,
    tag: string,
    // the release it names, by its event, and that one's version and hash
    release: string,
    version: string,
    hash: string,
    // enough members have accepted it: that can't be undone, but a tag that follows it can take its place
    final: bool,
}

// a signed event, as it is: whether it counts isn't said. Its ids and keys are bare, but for those in what it says
record entry {
    id: string,
    author: string,
    // packs, publisher, remove, release or tag; accepting or accept, in a member's ntwk. "" if it doesn't say
    kind: string,
    // when its author says it was written, in ms since 1970: 0 if it doesn't say, as an accept never does
    time: u64,
    parents: list<string>,
    // its body, whole
    says: string,
}

record page {
    events: list<entry>,
    // the last one's position, for the next page to start after
    last: u64,
    more: bool,
}

// ntwk-sync's (../ntwk/sync/package/sync.pact)
record stored-event {
    id: string,
    scopes: list<string>,
}

record fingerprint {
    sum: string,
    count: u64,
}

record event-file {
    id: string,
    file: list<u8>,
}

// ntwk-client's (../ntwk/client/client.pact)
record event {
    id: string,
    author: string,
    sm: string,
    genesis: bool,
    parents: list<string>,
    body: list<u8>,
}

record stored {
    pos: u64,
    id: string,
    sm: string,
    author: string,
    parents: list<string>,
}

record notification {
    watch: string,
    stored: list<stored>,
}

record node-key {
    name: string,
    key: string,
}

record accepted {
    event: string,
    follows: list<string>,
}

record quorum {
    threshold: u32,
    members: list<string>,
}

// ntwk-causal's (../ntwk/causal/package/causal.pact), whose `event` this is
record given {
    id: string,
    ntwk: string,
    parents: list<string>,
    waits-for: option<list<string>>,
}

record place {
    depth: u32,
    id: string,
}

record waiting {
    id: string,
    parents: list<string>,
}

// what a watch notification changed
record noted {
    // the new events, for ntwk-sync to push
    events: list<stored-event>,
    // the sync policy changed (a packs ntwk arrived): ntwk-sync should refresh
    policy: bool,
}

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
    theater:simple/random {
        random-u64: func() -> u64,
    }
    theater:simple/timer {
        now: func() -> u64,
    }
    // for the node's own list, a page of any size
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    ntwk:client/node {
        use: func(node: string) -> result<_, string>,
        key: func(name: string) -> result<string, string>,
        publish: func(key: string, sm: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
        admit: func(file: list<u8>) -> result<string, string>,
        files: func(ids: list<string>) -> result<list<event-file>, string>,
        events: func(ids: list<string>) -> result<list<event>, string>,
        watch: func(watcher: string, sms: option<list<string>>, since: option<u64>) -> result<string, string>,
        unwatch: func(watch: string) -> result<_, string>,
    }
    ntwk:client/identity {
        node-key: func() -> result<node-key, string>,
        vouch: func(person: string) -> result<list<u8>, string>,
    }
    // ntwk-accepting's (../ntwk/accepting/package/accepting.pact)
    ntwk:accepting/output {
        accept: func(input: string, rules: string, events: list<accepted>) -> result<string, string>,
        id: func(input: string, rules: string) -> result<string, string>,
        accepted: func(input: string, rules: string) -> result<list<string>, string>,
    }
    // ntwk-quorum's (../ntwk/quorum/package/quorum.pact)
    ntwk:quorum/rule {
        named: func(body: list<u8>) -> result<option<quorum>, string>,
        outputs: func(input: string, rules: string) -> result<list<string>, string>,
        final: func(input: string, rules: string) -> result<list<string>, string>,
        write: func(input: string, rules: string) -> result<string, string>,
    }
    // ntwk-causal's (../ntwk/causal/package/causal.pact)
    ntwk:causal/delivery {
        take: func(ntwk: string, events: list<given>) -> list<place>,
        delivered: func(ntwk: string, start: option<place>) -> list<place>,
        heads: func(ntwk: string) -> list<string>,
        waiting: func(ntwk: string) -> list<waiting>,
        missing: func(ntwk: string) -> list<string>,
    }
    ntwk:client/events {
        read: func(text: list<u8>) -> result<event, string>,
        notification: func(message: list<u8>) -> option<notification>,
    }
}

exports {
    // once: the node, and the actor its watch tells (by message: pass those to noted). Answers my key
    ntwk:packs/rules.setup: func(node: string, watcher: string) -> result<string, string>,
    ntwk:packs/rules.me: func() -> string,
    // the public key of one of my keys, by its name ("": ntwk-me)
    ntwk:packs/rules.key: func(name: string) -> result<string, string>,
    ntwk:packs/rules.ntwks: func() -> list<packs>,
    // a packs ntwk's releases, by pack and then in order
    ntwk:packs/rules.releases: func(ntwk: string) -> result<list<release>, string>,
    // its tags that stand, by pack and tag: first the final one, if there is one
    ntwk:packs/rules.tags: func(ntwk: string) -> result<list<tag>, string>,
    // what `pack:<name>@<version>`, `pack:<name>:<tag>` (the last that's final) or `pack:sha256:<hex>` names, in a packs ntwk ("": the one there is, or for
    // a hash any). There can be more than one release of it: they're of the same bytes, and by a version
    // the same manifest too. None, or ones that aren't the same, is an error
    ntwk:packs/rules.find: func(ntwk: string, name: string) -> result<list<release>, string>,
    // The events the node holds of a ntwk, by its bare id, in the order it stored them: at most `limit` (and 256) of
    // those after a position, 0 for the start. It can be fewer, if they're large
    ntwk:packs/rules.events: func(ntwk: string, after: u64, limit: u32) -> result<page, string>,
    // the packs ntwks with a release that names this piece
    ntwk:packs/rules.naming: func(piece: string) -> list<string>,
    // A release without a description has the pack's last one's; with "", none.
    // Each of these writes an event, signed with one of my keys, by its name ("": ntwk-me), and
    // answers its id. Start a packs ntwk: that's its id. With members (nodes' keys, bare), its tags are final once
    // `quorum` of them accept (0: the least that's more than half)
    ntwk:packs/rules.start: func(name: string, members: list<string>, quorum: u32, key-name: string) -> result<string, string>,
    ntwk:packs/rules.publisher: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
    ntwk:packs/rules.remove: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
    ntwk:packs/rules.release: func(ntwk: string, pack: string, version: string, kind: string, hash: string, pieces: list<string>, manifest: string, description: option<string>, key-name: string) -> result<string, string>,
    ntwk:packs/rules.tag: func(ntwk: string, pack: string, tag: string, version: string, key-name: string) -> result<string, string>,
    // sync a packs ntwk from whoever has it
    ntwk:packs/rules.follow: func(ntwk: string) -> result<_, string>,
    // The ntwks peers have offered since this was last asked, that this node neither has nor follows; whether that's
    // still so of one; and, as a peer would ask, the text of the genesis of one it does sync, if it's here
    ntwk:packs/rules.offered: func() -> list<string>,
    ntwk:packs/rules.syncs: func(ntwk: string) -> bool,
    ntwk:packs/rules.genesis: func(ntwk: string) -> option<list<u8>>,
    // Told the text of a ntwk's genesis (whose hash is right): if it's a packs ntwk's, and this node is one of its
    // members, follow it. Answers whether it is
    ntwk:packs/rules.join: func(genesis: list<u8>) -> bool,
    // whether a peer has shown it holds this event: asks for it to be noted when one does
    ntwk:packs/rules.held: func(id: string) -> bool,
    // a watch notification arrived
    ntwk:packs/rules.noted: func(message: list<u8>) -> noted,

    ntwk:sync/app.key: func() -> string,
    ntwk:sync/app.sign: func(data: list<u8>) -> result<list<u8>, string>,
    ntwk:sync/app.nonce: func() -> string,
    ntwk:sync/app.knows: func(key: string) -> bool,
    ntwk:sync/app.offer: func(key: string) -> list<string>,
    ntwk:sync/app.take-up: func(key: string, scope: string) -> bool,
    ntwk:sync/app.ids: func(scope: string, prefix: string) -> list<string>,
    ntwk:sync/app.fingerprints: func(scope: string, prefixes: list<string>) -> list<fingerprint>,
    ntwk:sync/app.in-scopes: func(scopes: list<string>, ids: list<string>) -> list<string>,
    ntwk:sync/app.scopes-of: func(text: list<u8>) -> list<string>,
    ntwk:sync/app.get: func(ids: list<string>) -> list<event-file>,
    ntwk:sync/app.admit: func(file: list<u8>) -> result<string, string>,
}
