// The packs core: one actor, this entry composed with packs-rules (what counts, and what names mean),
// ntwk-sync (the protocol), ntwk-causal (events after their parents) and ntwk-client (the node), and with
// packs-bytes built in (finding bytes). The entry owns the actor's surface: the interface commands and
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
    // the events that count so far
    events: u32,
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
    // this version was released as something else too: it can't be loaded by its name
    clashes: bool,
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

// ntwk-sync's (../ntwk/sync/package/sync.pact)
record send {
    conn: string,
    data: list<u8>,
}

record close {
    conn: string,
    why: string,
}

record out {
    send: list<send>,
    close: list<close>,
}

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

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/tcp {
        connect: func(address: string) -> result<string, string>,
        listen: func(address: string) -> result<string, string>,
        activate: func(connection-id: string) -> result<_, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
        write-file-durable: func(path: string, content: list<u8>) -> result<_, filesystem-error>,
    }
    ntwk:packs/rules {
        setup: func(node: string, watcher: string) -> result<string, string>,
        me: func() -> string,
        key: func(name: string) -> result<string, string>,
        ntwks: func() -> list<packs>,
        releases: func(ntwk: string) -> result<list<release>, string>,
        find: func(ntwk: string, name: string) -> result<list<release>, string>,
        naming: func(piece: string) -> list<string>,
        start: func(name: string, key-name: string) -> result<string, string>,
        publisher: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
        remove: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
        release: func(ntwk: string, pack: string, version: string, kind: string, hash: string, pieces: list<string>, manifest: string, key-name: string) -> result<string, string>,
        follow: func(ntwk: string) -> result<_, string>,
        held: func(id: string) -> bool,
        noted: func(message: list<u8>) -> noted,
    }
    ntwk:sync/protocol {
        open: func(conn: string, initiator: bool) -> out,
        closed: func(conn: string) -> bool,
        receive: func(conn: string, data: list<u8>) -> out,
        stored: func(events: list<stored-event>) -> out,
        refresh: func() -> out,
        peers: func() -> list<peer>,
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

    // Get a pack here, by `pack:<name>@<version>` or `pack:sha256:<hex>`, in a packs ntwk ("": the one there
    // is, or for a hash any). It asks for what's missing and answers at once: call it until it answers
    // the release. It's an error if there's no such release, or a version of different things, or no peer
    // that's connected has the bytes: then calling again asks them all again
    ntwk:packs/core.fetch: func(ntwk: string, name: string) -> result<fetched, string>,
    // a piece that's here, by its hash
    ntwk:packs/core.piece: func(hash: string) -> result<list<u8>, string>,

    // Release a pack. First keep its bytes, in pieces of 64 KiB, the last one what's left: each answers
    // its hash. Then release them, in turn: this works out the pack's hash, and writes the event
    ntwk:packs/core.keep: func(piece: list<u8>) -> result<string, string>,
    ntwk:packs/core.release: func(ntwk: string, pack: string, version: string, kind: string, pieces: list<string>, manifest: string, key-name: string) -> result<string, string>,

    // These write an event too, signed with one of my keys, by its name, and answer its id. Start a
    // packs ntwk: that's its id
    ntwk:packs/core.start: func(name: string, key-name: string) -> result<string, string>,
    // its creator lets a key release a pack, or no longer
    ntwk:packs/core.publisher: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
    ntwk:packs/core.remove: func(ntwk: string, pack: string, key: string, key-name: string) -> result<string, string>,
    // sync a packs ntwk from whoever has it
    ntwk:packs/core.follow: func(ntwk: string) -> result<_, string>,
    // whether a peer (with this key, or any if it's "") holds this event of a packs ntwk: ask until so
    ntwk:packs/core.reached: func(ntwk: string, id: string, key: string) -> result<bool, string>,

    // for its host: once, the node and where to listen for peers (answers my key); then peers
    ntwk:packs/peers.setup: func(node: string, listen: string) -> result<string, string>,
    ntwk:packs/peers.add-peer: func(address: string) -> result<_, string>,
    ntwk:packs/peers.tick: func() -> result<_, string>,
    ntwk:packs/peers.connected: func() -> result<list<connected>, string>,
    ntwk:packs/peers.status: func() -> result<string, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,

    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
