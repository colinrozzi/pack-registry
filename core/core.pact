// The packs core: one actor, this entry composed with packs-rules (what counts, and what names mean),
// ntwk-sync (the protocol), ntwk-peers (its connections), ntwk-causal (events after their parents), ntwk-client (the node), ntwk-accepting and
// ntwk-quorum (what this node accepts, and what's final), and with packs-bytes built in (finding bytes). The entry owns the actor's surface: the interface commands and
// other actors call (ntwk:packs/core), the one its host calls (ntwk:packs/peers), and Theater's callbacks
// for its sync connections and its node's watch.
//
// Bytes come and go a piece at a time, 64 KiB (bytes/src/lib.rs says why, and how peers ask for them).
// Its folder has a file for each it keeps, named by its hash. What's read back is checked again, so a
// damaged file is as good as none.

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

// packs-rules' (rules/rules.pact)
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

record stored-event {
    id: string,
    scopes: list<string>,
}

record noted {
    // the new events, for ntwk-sync to push
    events: list<stored-event>,
    // the sync policy changed (a packs ntwk arrived): ntwk-sync should refresh
    policy: bool,
}

// how far a fetch is
record fetched {
    // of how many pieces, how many are here
    have: u32,
    pieces: u32,
    // once all are, and they make the pack's hash: the release, whose pieces can be read in turn
    release: option<release>,
}

// ntwk-peers' (../ntwk/peers/peers.pact)
record peer {
    conn: string,
    // its key, once it proved it
    key: option<string>,
    initiator: bool,
    // the scopes active on the connection
    scopes: list<string>,
}

// a peer, for its host: its key ("" until it has proved it), and the packs ntwks syncing with it
record connected {
    key: string,
    ntwks: list<string>,
}

variant filesystem-error {
    not-found(string),
    permission-denied(string),
    already-exists(string),
    not-a-directory(string),
    is-a-directory(string),
    invalid-path(string),
    io-error(string),
}

// what a call did
record done {
    // how many messages it sent
    sent: u32,
    // the connections it dropped, for an app that keeps something by connection: they're gone, on-close or not
    dropped: list<string>,
}

// a peer to stay connected to
record address {
    address: string,
    // its connection, or the first connect to it while that's under way, as in peers
    conn: option<string>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        write-file-durable: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
    }
    // to the store of this machine, if it's told of one: ntwk-peers has the other connections
    theater:simple/tcp {
        connect-async: func(address: string) -> result<string, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
    ntwk:packs/rules {
        setup: func(node: string, watcher: string) -> result<string, string>,
        me: func() -> string,
        key: func(name: string) -> result<string, string>,
        ntwks: func() -> list<packs>,
        releases: func(ntwk: string) -> result<list<release>, string>,
        tags: func(ntwk: string) -> result<list<tag>, string>,
        find: func(ntwk: string, name: string) -> result<list<release>, string>,
        events: func(ntwk: string, after: u64, limit: u32) -> result<page, string>,
        naming: func(piece: string) -> list<string>,
        start: func(name: string, members: list<string>, quorum: u32, key-name: string) -> result<string, string>,
        publisher: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
        remove: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
        release: func(ntwk: string, pack: string, version: string, kind: string, hash: string, pieces: list<string>, manifest: string, description: option<string>, key-name: string) -> result<string, string>,
        tag: func(ntwk: string, pack: string, tag: string, version: string, key-name: string) -> result<string, string>,
        follow: func(ntwk: string) -> result<_, string>,
        offered: func() -> list<string>,
        syncs: func(ntwk: string) -> bool,
        genesis: func(ntwk: string) -> option<list<u8>>,
        join: func(genesis: list<u8>) -> bool,
        held: func(id: string) -> bool,
        noted: func(message: list<u8>) -> noted,
    }
    ntwk:peers/connections {
        setup: func(listen: string) -> result<_, string>,
        add-peer: func(address: string) -> bool,
        tick: func() -> bool,
        addresses: func() -> list<address>,
        peers: func() -> list<peer>,
        accepted: func(conn: string) -> result<done, string>,
        connected: func(conn: string, outcome: result<_, string>) -> result<done, string>,
        received: func(conn: string, data: list<u8>) -> done,
        closed: func(conn: string) -> bool,
        stored: func(events: list<stored-event>) -> done,
        refresh: func() -> done,
        send: func(conn: string, data: list<u8>) -> done,
        drop: func(conn: string, why: string) -> done,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // for commands, and other actors
    ntwk:packs/core.me: func() -> result<string, string>,
    // the public key of one of my keys, by its name ("": ntwk-me). Which it has is its manifest's to say
    ntwk:packs/core.key: func(name: string) -> result<string, string>,
    ntwk:packs/core.ntwks: func() -> result<list<packs>, string>,
    // a packs ntwk's releases, by pack and then in order
    ntwk:packs/core.releases: func(ntwk: string) -> result<list<release>, string>,
    // its tags that stand, by pack and tag: first the final one, if there is one
    ntwk:packs/core.tags: func(ntwk: string) -> result<list<tag>, string>,

    // The signed events this node holds of a packs ntwk, or of one of its members' accepting ntwks (packs.accepting), by
    // its id, in the order this node stored them, whether they count or not. At most `limit` (and 256) of those after a
    // position: 0 for the start, then each page's `last` while there's `more`, and later for what's new. A page can
    // be shorter, if its events are large. A ntwk that isn't here has none
    ntwk:packs/core.events: func(ntwk: string, after: u64, limit: u32) -> result<page, string>,

    // Get a pack here, by `pack:<name>@<version>`, `pack:<name>:<tag>` or `pack:sha256:<hex>`, in a packs ntwk
    // ("": the one there is, or for a hash any). A tag means the last one that's final. It asks for what's missing and answers at once: call it until it answers
    // the release. It's an error if there's no such release, or a version of different things, or no peer
    // that's connected has the bytes: then calling again asks them all again
    ntwk:packs/core.fetch: func(ntwk: string, name: string) -> result<fetched, string>,
    // a piece that's here, by its hash
    ntwk:packs/core.piece: func(hash: string) -> result<list<u8>, string>,

    // Release a pack. First keep its bytes, in pieces of 64 KiB, the last one what's left: each answers
    // its hash. Then release them, in turn: this works out the pack's hash, and writes the event.
    // `description` is one line on what the pack is, at most 200 bytes: none for that of the pack's last release, "" for no
    // description any more
    ntwk:packs/core.keep: func(piece: list<u8>) -> result<string, string>,
    ntwk:packs/core.release: func(ntwk: string, pack: string, version: string, kind: string, pieces: list<string>, manifest: string, description: option<string>, key-name: string) -> result<string, string>,

    // These write an event too, signed with one of my keys, by its name, and answer its id. Start a
    // packs ntwk: that's its id. Its tags are final once `quorum` of the member nodes (by their keys, 64 hex)
    // accept them: more than half; 0 is the least that is. With no members it can't have tags
    ntwk:packs/core.start: func(name: string, members: list<string>, quorum: u32, key-name: string) -> result<string, string>,
    // have a tag of a pack name this version, from now on: as its creator, or a publisher of that pack
    ntwk:packs/core.tag: func(ntwk: string, pack: string, tag: string, version: string, key-name: string) -> result<string, string>,
    // its creator lets a key release a pack, or no longer
    ntwk:packs/core.publisher: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
    ntwk:packs/core.remove: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
    // sync a packs ntwk from whoever has it
    ntwk:packs/core.follow: func(ntwk: string) -> result<_, string>,
    // whether a peer (with this key, or any if it's "") holds this event of a packs ntwk: ask until so
    ntwk:packs/core.reached: func(ntwk: string, id: string, key: string) -> result<bool, string>,

    // for its host: once, the node and where to listen for peers (answers my key); then peers
    ntwk:packs/peers.setup: func(node: string, listen: string) -> result<string, string>,
    // where this machine's node of a store ntwk syncs (github.com/colinrozzi/store-ntwk): what's released goes in it, once
    // its bytes are here, and a piece that isn't here is asked of it first
    ntwk:packs/peers.store: func(address: string) -> result<_, string>,
    ntwk:packs/peers.add-peer: func(address: string) -> result<_, string>,
    ntwk:packs/peers.tick: func() -> result<_, string>,
    ntwk:packs/peers.connected: func() -> result<list<connected>, string>,
    ntwk:packs/peers.status: func() -> result<string, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-connect: func(connection-id: string, outcome: result<_, string>) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,

    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
