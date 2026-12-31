# pack-registry

Packs, distributed as a ntwk. A **pack** is what packr builds, an actor's wasm, or a Wisp module. Releasing one is
writing an event, synced like any ntwk's; its bytes are fetched by hash, from whichever node has them.

```sh
./build.sh                                             # needs nix, nothing else (see Building)
pack-registry keep                                     # a node that stays up (or a keeper runs it: below)

pack-registry new packs                                # a packs ntwk: you say who may release what in it
pack-registry publish counter.wasm --name counter --version 1.2.0 --manifest counter.toml --description "counts what it's sent"
pack-registry ls
pack-registry get pack:counter@1.2.0 -o counter.wasm   # here, or on any machine that syncs with this one
```

This is step 1. Not yet: a keeper's list, `require` and `spawn-actor` taking `pack:` names. What they'd call is below
(For other actors).

## Commands

| command | |
|---|---|
| `me` | your key, for someone to let publish (`--as`: that identity's). `--node`: the key of the node that stays up here, to be a member (Tags, below) |
| `new <name> [--member <node's key>]... [--quorum <n>]` | start a packs ntwk. A machine mostly follows one. It has tags if it names members |
| `follow <id>` | have someone else's, by its id |
| `ls [<pack>]` | what's released, who may release it, and its tags: each final, or not |
| `publish <file> --name <pack> --version <version> [--manifest <toml>] [--description <line>]` | release an actor's wasm, or a `.wisp` module |
| `tag <pack> <tag> <version>` | have a tag name this version from now on, and wait until it's final |
| `get <pack:...> [-o <file>]` | fetch a pack's bytes, and write them to a file. Without `-o` they're only kept here |
| `publisher <pack> <key>` | as its creator, let a key release a pack |
| `remove <pack> <key>` | and no longer |
| `keep` | stay up, for the others to sync with |

A pack goes by `pack:<name>@<version>`, by a tag, `pack:<name>:<tag>`, or by its bytes, whoever released them:
`pack:sha256:<hex>`. Names, versions and tags are letters, digits and `. _ - +`, at most 64.

- **A version is released once.** `publish` of the same thing again writes nothing, and answers what there is. If a
  version was released as two different things at the same moment, by nodes that couldn't know of each other, it's an
  error to get it, which lists them by their hashes.
- **A manifest** is the actor's Theater manifest, for the grants it needs. Its `name`, `version` and `package` are left
  out of the release, which says them. `ls --json` and `get --json` show it.
- **A description** is one line on what the pack is, at most 200 bytes. Say it once: the next versions have it too,
  until one is released with another, or with `--description ""` for none.
- **A release's time** is when its author says it was written; it orders nothing. `ls` shows the day, and `--json` has
  `time`, or null for a release made with v0.1.1 or before, which has no description either.
- `--in <name|id>` says which packs ntwk, if you have more than one; `--json` prints the answer as JSON;
  `--timeout <seconds>` is how long to wait, 60 if not said. A `get` that ran out goes on, the next time, from what it
  got.
- `--as runner` and `--as coordinator` sign as this machine's agent runner, or the session that hands out work to
  agents, with their keys, as in ntwk-tickets and ntwk-chat. To release, they have to be let, too.
- Exit codes: 0 done; 1 it failed, and stderr says why; 2 asked wrongly; 3 no other node is up that would have what's
  written, and nothing was; 124 timed out, and stderr says at what.

Each command is a node of its own for a moment: it catches up with the nodes it finds, does its one thing, waits
until another node has what it wrote, and exits.

**Where the bytes are:** in `~/.local/share/pack-registry/bytes`, which every node on this machine shares. What
you publish is only there until someone gets it, so a node has to be up on this machine for others to. Nothing is
deleted from it yet.

### Tags

`counter:latest` is an event a pack's publisher writes, and moves by writing the next. Nodes can hold different ones, so
a packs ntwk names member nodes, and a tag counts once more than half of them have accepted it: it's **final**, for
good. Three nodes on one machine, 2 of 3:

```sh
for n in one two three; do PACK_REGISTRY_HOME=~/packs/$n pack-registry keep & done        # each has a key of its own
for n in one two three; do PACK_REGISTRY_HOME=~/packs/$n pack-registry me --node; done    # these

pack-registry new packs --member <key> --member <key> --member <key>     # --quorum 2, if not said
pack-registry publish counter.wasm --name counter --version 1.2.0
pack-registry tag counter latest 1.2.0                                   # done once two of them have it
pack-registry get pack:counter:latest -o counter.wasm
```

- `pack:counter:latest` is the last tag that's final. Until the next one is, it means what it did.
- With too few members up, `tag` times out (124). It's written, and is final once enough of them are back.
- Two tags at the same moment: a member accepts the one it has first. If that splits them, none may be final. Tag again:
  a tag that follows them all settles it.
- Members are named when a packs ntwk is started, and don't change after. One without any has no tags.
- A member can be anyone's node, on any machine: `me --node` there says its key. It takes up the packs ntwk that names it
  from any peer that has it, without being told to `follow` it. Both have to run v0.1.1 or later.

### Under a keeper

A keeper runs the app without its host, from four files: `packs-app.wasm`, the root; `ntwk-node.wasm` and
`packs-core.wasm`, the packages it spawns; and `ntwk-node.toml`. They're what can't come from pack-registry itself, so
each [release](https://github.com/colinrozzi/pack-registry/releases) has them, with a `.sha256` each: no Nix.
It has a fifth, `packs-gateway.wasm`, only for serving over HTTP (below).
In a keeper it does what `pack-registry keep` does, in the same home, so only one of them runs at a time.

[examples/keep.toml](examples/keep.toml) starts with the commands that get them, and the rest of it is for the
keeper's list, `~/.config/keeper/keep.toml`. Add it, and start the keeper again, as it reads its list once. To build the
files instead: `nix build .#app -o ~/.local/share/keeper/packages/packs`.

One keeper has one `ntwk-node`, so its apps have to be built with the same ntwk (their flake.locks): it refuses a list
with two.

**From v0.1.1 or before:** the app needs the time now, so add `timer` to its handlers in your list, as the example has
it, before you put the new files there.

A host needn't have the app's packages by name. Whoever spawns `packs-app` can find the wasms of `ntwk-node` and
`packs-core` itself, and give them to `ntwk:packs/app.setup-from`, after `setup`'s arguments. Its grant of `runtime` is
then `{ children = true }`, as `built_in_only` would refuse them. A keeper uses `setup` until it resolves `pack:` names.

### Getting a pack in CI

Or anywhere else without a node: with curl, from a node that serves what it has over HTTP. Pin the sha256, and check
it. The one who serves the bytes isn't trusted, and neither is a version or a tag as they say it, but bytes with that hash are
the ones you looked at when you pinned them:

```sh
sha256=0000000000000000000000000000000000000000000000000000000000000000
curl -fsSL --retry 5 -o counter.wasm https://packs.colinrozzi.com/pack/counter@1.2.0
echo "$sha256  counter.wasm" | sha256sum -c
```

`pack-registry ls` says it, on a node of yours, which has checked who released it. So does the index, and an answer's
`X-Sha256` header, but those are only the server's word: enough to see that a download is whole.

| | |
|---|---|
| `/index.json` | each packs ntwk there: its packs, their versions (`kind`, `sha256`, `time`, ...) and tags (what each names, and whether it's `final`) |
| `/pack/<name>@<version>` | a release's bytes |
| `/pack/<name>:<tag>` | the same, by a tag: the last one that's final |
| `/pack/sha256:<hex>` | the same, whoever released them |

- It's 404 for what isn't there, and 503, which `--retry` tries again, for a release that no node that's up has all the
  bytes of. Its node fetches what it hasn't got from its peers.
- With more than one packs ntwk there, a name needs `?in=<its name or id>`, or it's 400. A hash doesn't.
- It only reads. Releasing a pack takes a key, and a node.

### Serving over HTTP

A keeper's list can name an address for that: [examples/keep.toml](examples/keep.toml) says how. Then the app
runs one more actor, `packs-gateway`, which answers anyone, with whatever its node has, of every packs ntwk that has. It's
plain HTTP/1.1 and one request a connection: have it listen on this machine only, and put something in front that does TLS,
and waits for slow clients' requests (Caddy does both). Off, unless the list says it.

### Another machine

Nodes find each other in a folder, `$NTWK_PEERS/packs` (`~/.local/share/ntwk/peers/packs`): each file in it is an
address to sync with. For a node on another machine, forward a port to where it syncs, and list your end of that. A
keeper's app always syncs at the address its list says (7804 in the example):

```sh
ssh -N -L 7904:127.0.0.1:7804 box                                # or one more -L on a tunnel you have
echo 127.0.0.1:7904 > ~/.local/share/ntwk/peers/packs/box        # on this machine only
```

One direction is enough: events and bytes go both ways, and a command on the box gets what's on this machine, as its
node asks the one that's connected. Nodes prove their keys, but don't encrypt: don't forward it over anything
that doesn't.

Your own nodes sync every packs ntwk with each other. Someone else's node has yours once it's told to `follow` its id,
or if it's one of its members, and yours has theirs in the same way. **Whoever can reach a node can have its packs ntwks**: they're there to be read.

## For other actors

The core's interface, `ntwk:packs/core` ([core/core.pact](core/core.pact)), is what the commands use, and what an
actor that may call it can:

```
fetch(ntwk, name) -> { have, pieces, release }    ask for what's missing; call until it has the release
piece(hash) -> bytes                              each of the release's pieces in turn is the pack
keep(piece) -> hash                               to release one: keep its pieces,
release(ntwk, pack, version, type, pieces, manifest, description, key-name) -> id        and then write the event
```

`releases(ntwk)` lists them, each with its `description` (`""`: none) and `time` (ms since 1970, 0: not said). A
`release` whose `description` is none, not `""`, has that of the pack's last one.

`events(ntwk, after, limit) -> { events, last, more }` pages through what was signed, in the order this node stored it,
whether it counts or not: start `after` 0, then after each page's `last`. An event has its `id`, `kind`, `author`,
`time`, `parents` and `says`, its whole body. A member's accepts are in a ntwk of its own: `ntwks()` has their ids, as
`accepting`, and `events` takes one of those too.

`tags(ntwk)` and `tag(ntwk, pack, tag, version, key-name)` list and write tags, and `fetch` takes a tag's name.
`ntwk` is `""` for the one there is. `ntwk:packs/app.core` answers which actor the core is.

## How it's put together

It's made as [ntwk-tickets](https://github.com/colinrozzi/ntwk-tickets) is: a process with one Theater runtime in it
(`src/runtime.rs`), or a keeper, runs one actor, the root, which spawns the rest with a share of its grant:

```text
packs-app                   app/              granted in src/runtime.rs, or a keeper's list
  ├── ntwk-node             ntwk's node/manifest.toml: its store, and a key of its own
  ├── packs-core            core/manifest.toml: your key and its node's, the bytes folder, listening where it syncs
  └── packs-gateway         gateway/manifest.toml: listening where it serves. Only if a keeper's list says where
```

```
app/     the root actor: the tree above, and restarts
rules/   packs-rules, a package: the events, which count, what a name means, the sync policy
bytes/   packs-bytes, a crate with no I/O: pieces, the two messages about them, whom to ask next
core/    the packs core's entry: composed with packs-rules, ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client,
         ntwk-accepting and ntwk-quorum into one actor, with packs-bytes built in
gateway/ what answers HTTP: composed with reads/ into an actor of its own
reads/   packs-reads, a package: the five things the gateway can ask of the core
src/     the host: runtime.rs (the runtime and the root), lib.rs (App: running it, calling the core),
         main.rs (keep), oneshot.rs (the commands), names.rs
tests/   rules.rs, what counts and what's final, in several orders; core.rs, apps syncing, and peers that lie;
         commands.rs, the binary's commands, two keepers, one that serves over HTTP, and three nodes that are a quorum; app.rs, the app from its wasms;
         release.sh, a release's files, got as examples/keep.toml says, under a keeper
tools/   publish.sh, CI's releases in the packs ntwk; and what building takes
```

The events' bodies, and which of them count, are in [rules/rules.pact](rules/rules.pact); how bytes travel is in
[bytes/src/lib.rs](bytes/src/lib.rs). [PRINCIPLES.md](PRINCIPLES.md) has what was decided, and why.

A home has `bytes/`; `node/` and `lock`, `keep`'s or the keeper's; and `spare/1`, `spare/2`, ..., a node for each command
that runs at once. It's `$PACK_REGISTRY_HOME`, or `~/.local/share/pack-registry`.

## Building

```sh
./build.sh                                             # target/release/pack-registry: needs nix, nothing else
nix build                                              # the same, in result/bin/
nix develop .#test -c cargo test --release             # the tests, after ./build.sh
(cd bytes && nix develop .. -c cargo test)             # and those of finding bytes
```

The `test` shell has a keeper, and the app as nix builds it from what git tracks here: `git add` a new file first.

ntwk's and Theater's crates are git dependencies, pinned by the Cargo.locks. The wasms the core is composed with, and
the node that ntwk-host embeds, are packages of ntwk's flake, pinned by flake.lock at the same revision (checked).
`tools/update-deps.sh` takes the newest of them all. To change ntwk or Theater with it, checked out beside this repo:

```sh
tools/local-deps.sh on
./build.sh
nix develop .#test $(tools/local-deps.sh args) -c cargo test --release
tools/local-deps.sh off
```

It works as in ntwk-tickets (see its README).

CI compiles each thing once. The actors are the release's files, and what the host and its tests depend on is a
derivation, `.#host-deps`, so cargo compiles only this repo's host and tests there. Everything nix builds is downloaded
from cache.colinrozzi.com if it has it: that's what the nixos box has built. **After a change to Cargo.toml, Cargo.lock
or flake.lock**, build it there, or each run compiles the dependencies itself, some minutes more:

```sh
nix build --no-link .#release .#devShells.x86_64-linux.ci .#devShells.x86_64-linux.default
```

What CI runs, in a fresh checkout: `nix develop .#ci -c tools/ci-target.sh`, and then the tests, in that shell.

## Releasing

Push a tag, `v` and Cargo.toml's version, which is also the one examples/keep.toml downloads (checked):

```sh
git tag v0.1.1 && git push origin v0.1.1
```

[release.yml](.github/workflows/release.yml) builds `nix build .#release`, the app's files with their `.sha256`s, runs
the tests, has a keeper run those very files, installed as examples/keep.toml says, and if all of that went well makes
the release. A pull request does all but the release. The last of the tests, here:

```sh
nix build .#release && nix develop .#test -c tests/release.sh result
```

### Into the packs ntwk

After that it releases the packs themselves, in the packs ntwk that packs.colinrozzi.com serves, with a key that's only
CI's: `packs-app`, `packs-core` and `packs-gateway` at this repo's version, and `ntwk-node`, `tickets-app` and
`tickets-core` at the commits flake.lock has, as `0.1.0+<commit>`. `nix build .#packs` makes them, and
[tools/publish.sh](tools/publish.sh) releases them. It ends well once that gateway serves each one, so its node has the bytes when
CI's is gone. If it fails, run that job again: what's released already is only offered again.

- **Newer tickets:** `nix flake update tickets`. Another app is an input and a few lines of `packs` in flake.nix, and the
  creator lets CI's key release its packs.
- **No tag is moved.** `latest` is yours to move: `pack-registry tag packs-app latest <version>`.

It takes four settings of this repo on GitHub, and two things elsewhere:

| | |
|---|---|
| secret `PACKS_PUBLISHER_KEY` | CI's key: an ed25519 seed, 64 lowercase hex, as the `<name>.key` files in ntwk's key folder are |
| secret `PACKS_SSH_KEY` | an OpenSSH private key without a passphrase, for the tunnel only (Another machine, above) |
| variable `PACKS_SSH_TO` | `<user>@<host>` of a machine whose packs node syncs on 127.0.0.1:7804: best the one that serves packs.colinrozzi.com |
| variable `PACKS_SSH_KNOWN_HOSTS` | that host's `known_hosts` line, taken where you trust it, not from CI |

```sh
# CI's key: made in a folder of its own, and never shown. It prints the public one
d=$(mktemp -d)
NTWK_KEYS=$d/keys NTWK_PEERS=$d/peers PACK_REGISTRY_HOME=$d/home pack-registry me
gh secret set PACKS_PUBLISHER_KEY -R colinrozzi/pack-registry < $d/keys/ntwk-me.key
# the tunnel's
ssh-keygen -q -t ed25519 -N '' -C pack-registry-ci -f $d/ssh
gh secret set PACKS_SSH_KEY -R colinrozzi/pack-registry < $d/ssh
cat $d/ssh.pub
rm -r $d

# there, in that user's authorized_keys: it can reach the packs node, and nothing else
restrict,port-forwarding,command="/bin/false",permitopen="127.0.0.1:7804",permitlisten="127.0.0.1:1" ssh-ed25519 AAAA... pack-registry-ci

# as the packs ntwk's creator, once
for p in packs-app packs-core packs-gateway ntwk-node tickets-app tickets-core; do
    pack-registry publisher $p <CI's public key>
done
```

`pack-registry remove <pack> <key>` takes that back.

## Not yet

- Steps 2 and 3: `pack:` names in a keeper's list, `require` and `spawn-actor`.
- Deleting bytes no one needs any more.
- A key that was stolen can sign a release that doesn't follow its removal, and it counts. `pack:sha256:` isn't
  affected. Refusing one takes nodes that agree: the members could, as they do on tags.
- Changing a packs ntwk's members: one that's lost for good is gone until there's a new packs ntwk.
