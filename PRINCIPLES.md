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
releases another version. There's no "latest": it would depend on what a node has synced.

*Proposed in ticket t-30076e12b91d; built as it says in ticket t-4d75aa.*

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
have, and of anyone else's only what it was told to `follow`, by its id.

**Why:** it's there to be read, and nothing yet needs one that isn't. A chat's nodes ask who's a member because what's
said there is for its members.

**So:** don't put in one what mustn't be read: whoever reaches a node of yours (from this machine, or by a tunnel) can
have your packs ntwks, and send events of them, which count or don't by the rules. A private one would need a policy.

*Decided in building, ticket t-4d75aa, from "be permissive by default" (Colin, 2026-12-27).*

## Every node writes what the rules accept

As ntwk's docs/ACCEPTING.md says: an accepting ntwk for each packs ntwk, signed with the node's key, not synced.

**So:** **a change to what counts needs a new version in `RULES`** (rules/src/lib.rs), which makes it a new output.

*As in tickets and chat (tickets t-adc6a01ef41f and t-59472b).*
