# Principles

The decisions that shape pack-registry, with the reason for each where one was given. Judge a change by these,
and by [ntwk's](https://github.com/colinrozzi/ntwk/blob/main/PRINCIPLES.md), which they follow. When a change
makes a new decision of this kind, add it here in the same PR: what, why, what it means in practice, and where it
was decided.

The design is ntwk's proposal on packages, being renamed to
[PACKS.md](https://github.com/colinrozzi/ntwk/tree/main/docs/proposals). What follows is the part that's built.

## What packr builds is a pack

It's named `pack:<name>@<version>`, or by its bytes' hash, `pack:sha256:<hex>`.

*Colin, 2026-12-28.*

## The creator says who may release each pack

A packs ntwk has a genesis, and `publisher`, `remove` and `release` events. The creator writes the first two; they or
a publisher of that pack write releases.

**Why:** "the first to use a name owns it" would need an order of arrival, which a ntwk doesn't have.

**So:** an event is judged by what its author had seen, the events it descends from, and once. A release made beside
the event that removes its author counts: nobody could have known.

*Proposed in ticket t-30076e12b91d; built as it says in ticket t-4d75aa.*

## A version is released once

A release that follows one of the same pack and version doesn't count. Two made at once both do, and if they differ
in type, hash or manifest, that version is an error that lists them.

**So:** nothing settles such a version, a third release neither. Its packs go by their hashes, and the publisher
releases another version.

*Proposed in ticket t-30076e12b91d; built as it says in ticket t-4d75aa.*

## What a release says of itself decides nothing

A release has an optional one-line description, and every event these rules write says when: `time <ms>`, as chat's do.
Both are its author's word. They're told to whoever asks, and what counts, the order, and whether two releases are the
same thing are as without them.

**Why:** a page for someone who wants a pack has to say what it is and when it came out. An event has no time of its own,
and one from a node's arrival would differ from node to node; ntwk's principle is that a time enters only as an author's
signed word. And as neither decides anything, nodes from before this judge every event alike, so `RULES` stays as it was.

**So:** a release from before this has neither, and one that says either wrongly counts, as if it didn't say it. A time
can be wrong, so nothing may come to rest on it.

**Each release says its own description.** One published without a word on it repeats that of the pack's last release, so
it's written once, and changed or dropped by saying so. The writer repeats it, not the reader: then a release is read
alone, and two made at once leave nothing to choose between.

*That there's a description and a time: asked for in ticket t-29f6679c68cb. The rest: decided in building, there.*

## A tag is an event the publisher moves, final at a quorum

`<pack>:latest` is a `tag` event, by the pack's creator or a publisher of it (Colin: "named deployments like
<project-name>:latest"). This replaces "there's no latest". A node accepts a tag for a name only if it descends from the
one it accepts now, or it has none yet. It's final once a threshold of the member nodes that the genesis names, more than
half, have accepted it. `pack:<name>:<tag>` means the last final one, and nothing else.

**Why:** Colin: "ordering is determined by ancestry, there is no need for a 'behind' to ever exist".

**So:** a split blocks nothing. The next tag follows what its writer had seen, so every node accepts it as a move ("the
ntwk just keeps moving"). [ntwk's QUORUM.md](https://github.com/colinrozzi/ntwk/blob/main/docs/proposals/QUORUM.md)
has the rule. The first quorum is three nodes on one Mac, 2 of 3.

*Colin, 2026-12-28 (ticket t-afb2c798e371).*

Decided in building, in that ticket:

- **A tag names a release by its event**, not by its version. A version can turn out to be released as two things at
  once, and then the same final tag would load something else on two nodes.
- **A rival counts on every node, also where it isn't accepted.** Only the node's output leaves it out. So what's written
  next follows all the rivals its writer holds, and settles them.
- **A node reads from its store what it accepted before it accepts another tag.** Which rival came first follows from
  no event, and one that forgot could accept both. If it can't read that, it accepts none until it's started again.
- **The members' accepting ntwks sync wherever the packs ntwk does**, each a scope of its own, as every ntwk is. Nodes
  that aren't members keep theirs. Every node works out what's final for itself, so the consensus ntwk isn't synced.
- **A packs ntwk without members has no tags**, as none could be final.

## Let and removed at once is removed

If an author has seen a `publisher` and a `remove` of the same key and pack, and neither follows the other, the key may
not release it.

**Why:** a removal may be of a stolen key, so it's the one that does harm when it's lost. A `publisher` that follows
both lets the key again.

*Decided in building, ticket t-4d75aa.*

## The app keeps the bytes, in a folder of its own, by hash

**Why:** the Theater runtime stores nothing (its first principle), so there's no content store of its to put them in.

**So:** each piece is a file in the app's `bytes` folder, named by its hash, and nothing deletes one yet. What's
read back is hashed again, so a damaged file is as good as none, and is fetched again. As a file's name says what's in
it, all the nodes in one home share the folder: `publish` is a process that's gone a moment later, and what
it kept is there for the keeper's node to send.

*That the app keeps them, by hash, and Theater doesn't: ticket t-4d75aa, as given (2026-12-28). Pieces as files, and
one folder for a home's nodes: decided in building, there.*

## A release names its pieces

Bytes go in pieces of 64 KiB, and a release has the sha256 of each, beside the whole's: `piece sha256:<hex>` lines, in
order.

**Why:** a peer needn't be trusted only if what it sends can be checked. With the whole's hash alone, a wrong piece
shows once everything is there, and not whose it was. A list of pieces from a peer would need trusting itself. The
release is signed already, and 1 MB of a pack costs it about 1.2 kB. The size: a node that sends waits
until its socket has taken it all, reading nothing meanwhile. Two that send each other a piece at once would
both wait if a piece were more than sockets hold.

**So:** a piece is checked as it arrives, and what a fetch that was cut short got is kept. A release whose
pieces don't make its hash is its publisher's mistake: `fetch` says so, or uses another release of the same bytes. An
event is at most 1 MiB, so a pack is at most about 800 MB.

*Decided in building, ticket t-4d75aa. It adds a line to the design's release.*

## Two messages move bytes, on the connection that syncs

```
ask <hash> <hops>       have you this piece?
bytes <hash> <data>     this is it; with no data, I haven't got it
```

They're frames like ntwk-sync's, on the same connection, taken out before ntwk-sync sees them.

**Why:** the peers to ask are the ones this node syncs the packs ntwk with. That connection has proved who they are,
knows what they sync, and goes through the same tunnel. Everything else a fetch needs, the release says.

**So:**

- A peer is asked for one piece at a time, and several peers at once for different ones. One that hasn't got a piece,
  sends something else, goes, or is silent for a while is passed over for that piece, and another is asked.
- **Hops:** a node asks with 1. A peer that hasn't got the piece asks its own peers, with 0, keeps what it gets, and
  sends it on. A command's node only knows this machine's, and the bytes may be on one that only that node reaches.
  A question with a hop waits only for ones with none, and those are answered at once, so nodes that want the same
  piece at the same moment can't wait for each other. For that, what a node seeks for a peer is kept apart from what it
  seeks for itself, and a peer can have one question of each kind.
- When there's no one left to ask it's an error, not a wait.
- A node sends only pieces that a release names, in a packs ntwk that it syncs with who asks.

*Decided in building, ticket t-4d75aa.*

## A packs ntwk syncs with whoever asks for it

Two nodes that both have it, or follow it, sync it, whoever's they are. A node takes up everything my other nodes
have, and of anyone else's what it was told to `follow`, by its id, and what names it a member (below).

**Why:** it's there to be read, and nothing yet needs one that isn't. A chat's nodes ask who's a member because what's
said there is for its members.

**So:** don't put in one what mustn't be read: whoever reaches a node of yours (from this machine, or by a tunnel) can
have your packs ntwks, and send events of them, which count or don't by the rules. A private one would need a policy.

*Decided in building, ticket t-4d75aa, from "be permissive by default" (Colin, 2026-12-27).*

## Anyone can read over HTTP

An app that's told an address serves what its node has there, to whoever asks: the index, and packs' bytes. There's no
password, and nothing that writes.

**Why:** "Public!" (Colin, 2026-12-30, asked whether reads are public or behind a password). A CI runner, or curl, can
have a pack without running a node.

**So:** every packs ntwk that such a node has can be read by the whole internet, not only by who reaches a node.

*That reads are public: Colin, 2026-12-30 (ticket t-ce2841d534be).*

Decided in building, there:

- **It isn't trusted.** A client checks the bytes against a sha256 it pinned. An answer says the sha256, but that's the
  server's word, as the index is, so the README's way for CI pins one.
- **Its names are `pack:` names**, after `/pack/`, and mean what they mean everywhere: a tag that isn't final is 404.
- **It fetches what its node hasn't got**, as `get` does. Else it could serve only what was released on its own machine.
  That a release's bytes are nowhere now is 503, not 404, as clients try that again.
- **Off unless the list says where**, by calling `setup-with-gateway` instead of `setup`: a list from before is as it was.

## HTTP is answered by an actor of its own

`packs-gateway` runs beside the node and the core. The app spawns it, only when it's told where to serve, and gives it the
core's id. It ends with the app.

*An actor beside the node, between HTTP and it: Colin, 2026-12-30 (ticket t-ce2841d534be).*

Decided in building, there:

- **Why its own actor:** what reads requests from the internet mustn't be able to sign or write.

- **Least privilege.** It may listen on the one address, call other actors, and have a timer. It has no keys, no files, and
  nowhere to connect to.
- **It can ask five things of the core**: `ntwks`, `releases`, `tags`, `fetch` and `piece`. A Theater manifest can't say
  that: it has who may call an actor, not what they may call. So it's in how the actor is composed. Only `packs-reads`
  imports Theater's `rpc`, with those five names written in it, and the package that reads requests imports
  `packs-reads`. Each has a memory of its own. If Theater gets a word for it, the manifest should say it too.
- **A gateway that ends doesn't take the app down.** The app gives up when its node or its core ends too often, but what
  ends the gateway can be a stranger's doing. It's started again five times, and then the app goes on without it.

## A member holds the packs ntwk that names it

A node that a packs ntwk's genesis names as a member takes it up from any peer that offers it. No one tells it to.

**Why:** being named is the reason to have it. Members can be other people's nodes, on machines where nothing can tell
them to `follow` one, and a tag isn't final until they have it.

*Asked for in ticket t-57d8e238b168.*

Decided in building, there:

- **The member asks.** A peer offers its packs ntwks by their ids, which don't say who's named, and proves its person's
  key, not its node's. So a node asks for the genesis of each one it's offered and hasn't got, and reads it.
- **It asks with `ask` and `bytes`.** A ntwk's id is its genesis's hash, so a genesis goes by its hash as a piece does, and
  what comes is checked the same way. A node from before this answers that it hasn't got it, where a new message would
  have made it hang up.
- **It's asked again if a peer can't say**, one ntwk a tick for each peer, as that one may still be getting it.
- **Anyone can have a node take up a packs ntwk, by naming it.** That's permissive, as the rest is. If it's abused, a
  node could be told whose to take.
- **There's no list of what to follow in the app's setup.** It would say again what the genesis says already.

## Every node writes what the rules accept

As ntwk's accepting/README.md says: an accepting ntwk for each packs ntwk, signed with the node's key, and synced only if
the node is a member of it.

**So:** **a change to what counts needs a new version in `RULES`** (rules/src/lib.rs), which makes it a new output.

*As in tickets and chat (tickets t-adc6a01ef41f and t-59472b).*

## A package's name is resolved where the spawner is

Never in a table of the host's. The runtime is given bytes.

**So:** the app takes its children's wasms from whoever spawns it (`ntwk:packs/app.setup-from`), and keeps them, as it
starts a child again from the same bytes. `setup`, whose children the host has built in by name, stays only until a
keeper resolves `pack:` names itself.

*Colin, 2026-12-28 (ticket t-ba9a91b67b52). That the app keeps the bytes: decided in building, there.*

## Running it needs no Nix

What a keeper needs before pack-registry can give it anything, the app's files, is on a GitHub release, each with
its sha256. Building them takes Nix, in CI or here.

**Why:** they're the one thing that can't come from pack-registry itself. "I love nix but it might be good to force us to
install something another way" (Colin, 2026-12-29).

**So:** instructions for running it work without Nix, and a release has only files that were tested as installed that way:
`tests/release.sh` runs the commands in examples/keep.toml.

*Asked for in ticket t-33f6d6a5756e; that a release is the files that were tested, and how: decided in building, there.*

## CI compiles each thing once

What the tests need besides this repo's own host is a Nix derivation: the actors are the release's files, and the
dependencies are `.#host-deps`. One job makes the files and tests them.

**Why:** a derivation is kept by what it's made of, so any run finds it, on any branch or tag. GitHub's own cache is kept
by branch, and as nothing runs on main, each pull request and each tag began without one. Two jobs each had a store of
their own, and built the actors and ntwk's packages twice.

**So:** `tools/ci-target.sh` fails if cargo compiles a dependency again, as that would only show as a slow run. CI
doesn't run `build.sh`, which is for working here. A cache that's down or refuses makes a run slow, and warns, but
doesn't fail it.

*Compile each thing once: asked for in ticket t-980a69b23f45. How: decided in building, there.*

## CI releases packs with a key of its own

A pushed tag has CI release the real packs in the packs ntwk, signed with a key that's only CI's, not `ntwk-me`. It's made
on the box and kept as a GitHub secret of this repo. The key is never printed or committed.

*Yes to a CI publisher key, separate from `ntwk-me`: Colin, 2026-12-31 (ticket t-1e9340b95f26).*

Decided in building, there:

- **The rules are as they were.** A creator lets a key release a pack with a `publisher` event, so a second key takes one of
  those for each pack, and no new kind of event or version of `RULES`. `remove` takes it back. CI's key can release
  the packs it was let, and nothing else: it can't let others. It could move those packs' tags too, as any publisher can.
- **CI moves no tag.** A release changes nothing for who runs a pack, and `latest` does. So a person moves it.
- **CI's node reaches one that stays up through an ssh tunnel**, with an ssh key that can only do that. The nodes listen
  on their own machines only, and their connections aren't encrypted. Opening one's port to the internet for this would be
  a larger change than one key in one `authorized_keys`.
- **It's done when the gateway serves the bytes**, not when the event is written. CI's machine is gone a minute later, and a
  release whose bytes nobody has can't be written again. The gateway's node keeps what it fetches.
- **Releasing the same thing again writes nothing, and isn't an error.** It keeps the bytes for others to fetch, so a job
  that failed half way is run again. Other bytes or another manifest under a version that's released are refused, as before.
- **A pack from a repo without releases has its commit in its version**, `0.1.0+<commit>`, as its Cargo.toml's version
  stays the same while it changes, and a version is released once.
- **A root's release has the grants its examples/keep.toml has.** A child's (`packs-core`, ...) has none: the root that
  spawns it says what it gets.
