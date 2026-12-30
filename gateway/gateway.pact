// The gateway: what's released, over plain HTTP/1.1, to whoever has no node. It only reads, and answers anyone. An actor
// beside the core, which the app spawns when it's given an address to serve on: this entry composed with
// packs-reads (reads/), which is all it can ask of the core. Something else puts HTTPS in front.
//
//   GET /index.json                      each packs ntwk here: its packs, their versions, and their tags
//   GET /pack/<name>@<version>           a release's bytes: what `pack:` names, after /pack/
//   GET /pack/<name>:<tag>                 by a tag: the last one that's final, as everywhere
//   GET /pack/sha256:<hex>
//
// `?in=<name or id>` says which packs ntwk a name is in, which it has to if there's more than one here. HEAD is
// answered as GET is, without the body. An answer with a pack's bytes has their sha256 as X-Sha256.
//
//   400  a name that could be in more than one packs ntwk, or not HTTP
//   404  nothing here goes by that. A tag that isn't final doesn't
//   405  not GET or HEAD
//   431  a request of more than 8 KiB
//   503  it's released, but no node that's up has all of its bytes, or the core is starting again: try later
//
// Bytes that aren't on this node are fetched, as `pack-registry get` does, before it answers. Each connection is one request.

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/tcp {
        listen: func(address: string) -> result<string, string>,
        activate: func(connection-id: string) -> result<_, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
        set-write-timeout: func(timeout-ms: u64) -> result<_, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
    theater:simple/timer {
        set-interval: func(name: string, interval-ms: u64) -> result<string, string>,
        clear-interval: func(name: string) -> result<_, string>,
    }
    // packs-reads' (reads/reads.pact)
    ntwk:packs/reads {
        setup: func(core: string) -> result<_, string>,
        ntwks: func() -> value,
        releases: func(ntwk: string) -> value,
        tags: func(ntwk: string) -> value,
        fetch: func(ntwk: string, name: string) -> value,
        piece: func(hash: string) -> value,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // from the app, once: which actor the core is, and where to serve
    ntwk:packs/gateway.setup: func(core: string, listen: string) -> result<_, string>,

    theater:simple/timer.handle-tick: func(name: string) -> result<_, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,
}
