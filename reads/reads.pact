// All the gateway can ask the packs core: these five of ntwk:packs/core, which read. A package, so that this is
// the only code in the gateway's actor that can call another: Theater says who may call an actor, but not what they
// may call of it, and the core also signs and writes. The gateway's entry, which reads what the internet sends,
// has a memory of its own, and imports this, not theater:simple/rpc.

imports {
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
}

exports {
    // once: which actor the core is
    ntwk:packs/reads.setup: func(core: string) -> result<_, string>,

    // each answers what the core does (core/core.pact), in a result, whose error is text
    ntwk:packs/reads.ntwks: func() -> value,
    ntwk:packs/reads.releases: func(ntwk: string) -> value,
    ntwk:packs/reads.tags: func(ntwk: string) -> value,
    ntwk:packs/reads.fetch: func(ntwk: string, name: string) -> value,
    ntwk:packs/reads.piece: func(hash: string) -> value,
}
