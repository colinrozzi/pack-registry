//! How packs' bytes move between nodes. No I/O: the packs core does that, and drives this.
//!
//! A pack's bytes are cut into **pieces** of [`PIECE`] bytes, the last one what's left. Its release, a
//! signed event, names each by its sha256, so a node can tell a piece is right as it arrives, whoever
//! sent it, and a node keeps each as a file named by its hash.
//!
//! Peers ask each other for pieces on the connection they sync on, in frames like ntwk-sync's
//! (`<len>\n<payload>`). ntwk-sync never sees them:
//!
//! ```text
//! ask <hash> <hops>       have you this piece? With hops left, a node that hasn't asks its other peers,
//!                         with one less, before it answers
//! bytes <hash> <data>     this is it. No data: I haven't got it
//! ```
//!
//! A [store ntwk](https://github.com/colinrozzi/store-ntwk)'s node is asked in the same two, and there are two more to
//! have it keep a pack:
//!
//! ```text
//! put <hash> <size> <piece's hash> ...     I have these bytes: ask me for the pieces
//! kept <hash>                              its answer: they're kept
//! ```
//!
//! [`Frames`] takes these out of what arrives on a connection. [`Seeking`] is what a node is looking for:
//! which peer to ask for what, a piece at a time, and who next when one hasn't got it, sends
//! something else, goes, or doesn't answer.
//!
//! A ntwk's genesis goes by its hash too, which is the ntwk's id. So a node asks what a ntwk is that a peer
//! offers it in the same two frames: `ask <id> 0`, and the bytes are the genesis's text. [`Offered`] is whom it
//! has yet to ask, and what.

#![no_std]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sha2::{Digest, Sha256};

/// Every piece of a pack but its last is this long, and the last is no longer. A node that sends one waits
/// until its socket has taken it, reading nothing meanwhile, and so may the peer it sends to: it has to fit in
/// what sockets hold, or two that answer each other at once would both wait
pub const PIECE: usize = 64 * 1024;
/// The largest frame read, ntwk-sync's too
const MAX_FRAME: usize = 2 << 20;
/// How many ticks a peer has to answer, and twice as many again for each hop it may ask on
const PATIENCE: u32 = 5;

/// A sha256, as 64 hex
pub fn sha256(data: &[u8]) -> String {
    let mut h = Hash::default();
    h.add(data);
    h.hex()
}

/// The sha256 of what's added, a piece at a time
#[derive(Default)]
pub struct Hash(Sha256);

impl Hash {
    pub fn add(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    pub fn hex(self) -> String {
        self.0.finalize().iter().map(|b| format!("{:02x}", b)).collect()
    }
}

pub fn is_hash(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ── frames ──────────────────────────────────────────────────────────────────

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut f = format!("{}\n", payload.len()).into_bytes();
    f.extend_from_slice(payload);
    f
}

pub fn ask(hash: &str, hops: u32) -> Vec<u8> {
    frame(format!("ask {} {}", hash, hops).as_bytes())
}

/// An answer: a piece, or with no data, that it isn't here
pub fn bytes(hash: &str, data: &[u8]) -> Vec<u8> {
    let mut p = format!("bytes {} ", hash).into_bytes();
    p.extend_from_slice(data);
    frame(&p)
}

/// Bytes for a store to keep, by the hash of all of them, how many there are, and each piece's hash
pub fn put(hash: &str, size: u64, pieces: &[String]) -> Vec<u8> {
    frame(format!("put {} {} {}", hash, size, pieces.join(" ")).as_bytes())
}

pub fn kept(hash: &str) -> Vec<u8> {
    frame(format!("kept {}", hash).as_bytes())
}

#[derive(Debug, PartialEq)]
pub enum Frame {
    Ask { hash: String, hops: u32 },
    Bytes { hash: String, data: Vec<u8> },
    /// a store's word that it keeps these
    Kept { hash: String },
    /// not one of these: ntwk-sync's to read, or to refuse
    Other(Vec<u8>),
}

fn read(payload: &[u8]) -> Option<Frame> {
    if let Some(rest) = payload.strip_prefix(b"ask ") {
        let (hash, hops) = core::str::from_utf8(rest).ok()?.split_once(' ')?;
        return is_hash(hash).then_some(Frame::Ask { hash: hash.to_string(), hops: hops.parse().ok()? });
    }
    if let Some(hash) = payload.strip_prefix(b"kept ") {
        let hash = core::str::from_utf8(hash).ok().filter(|h| is_hash(h))?;
        return Some(Frame::Kept { hash: hash.to_string() });
    }
    let (hash, data) = payload.strip_prefix(b"bytes ")?.split_at_checked(64)?;
    let hash = core::str::from_utf8(hash).ok().filter(|h| is_hash(h))?;
    Some(Frame::Bytes { hash: hash.to_string(), data: data.strip_prefix(b" ")?.to_vec() })
}

/// What has arrived on a connection, and isn't a whole frame yet
#[derive(Default)]
pub struct Frames(Vec<u8>);

impl Frames {
    /// More arrived: the frames that are whole now
    pub fn take(&mut self, data: &[u8]) -> Vec<Frame> {
        self.0.extend_from_slice(data);
        let (mut frames, mut at) = (Vec::new(), 0);
        loop {
            let left = &self.0[at..];
            let head = left.iter().take(12).position(|b| *b == b'\n');
            let len = head.and_then(|nl| core::str::from_utf8(&left[..nl]).ok()?.parse::<usize>().ok()).filter(|len| *len <= MAX_FRAME);
            match (head, len) {
                (Some(nl), Some(len)) => {
                    let Some(whole) = left.get(..nl + 1 + len) else { break };
                    frames.push(read(&whole[nl + 1..]).unwrap_or_else(|| Frame::Other(whole.to_vec())));
                    at += whole.len();
                }
                (None, _) if left.len() < 12 => break,
                // no frame: ntwk-sync says so, and hangs up
                _ => {
                    frames.push(Frame::Other(left.to_vec()));
                    at = self.0.len();
                    break;
                }
            }
        }
        self.0.drain(..at);
        frames
    }
}

// ── seeking ─────────────────────────────────────────────────────────────────

/// What to do about a piece
#[derive(Debug, PartialEq)]
pub enum Do {
    /// ask this peer for it
    Ask { conn: String, hash: String, hops: u32 },
    /// it's come, and it's right: keep it. This is before any answer that sends it
    Keep { hash: String, data: Vec<u8> },
    /// tell a peer that asked: it's kept here now, or (not `found`) no one has it
    Answer { conn: String, hash: String, found: bool },
    /// a peer sent something else: worth saying
    Wrong { conn: String, hash: String },
}

#[derive(Default)]
struct Want {
    /// this node wants it, and not only a peer that asked
    mine: bool,
    /// the peers to tell
    askers: BTreeSet<String>,
    asked: Option<String>,
    /// the ones that didn't have it, or sent something else, or didn't answer
    tried: BTreeSet<String>,
}

/// The pieces a node is looking for, and how far each may be asked on. A piece wanted at two distances is two
/// wants, and each peer has a question of each distance at most. So one with hops waits only for ones with
/// fewer, and one with none is answered at once: nodes that all want the same can't wait for each other
#[derive(Default)]
pub struct Seeking {
    /// by hops, then hash
    wants: BTreeMap<(u32, String), Want>,
    /// by peer and hops: the piece it's been asked for, and the tick it has until
    busy: BTreeMap<(String, u32), (String, u32)>,
    /// pieces this node wanted, and no peer had
    nowhere: BTreeSet<String>,
    now: u32,
}

impl Seeking {
    /// This node wants a piece: seek it until [`Seeking::next`] has no one left to ask
    pub fn want(&mut self, hash: &str, hops: u32) {
        self.wants.entry((hops, hash.to_string())).or_default().mine = true;
    }

    /// A peer asked for a piece that isn't here: seek it for them, with the hops that are left
    pub fn want_for(&mut self, conn: &str, hash: &str, hops: u32) {
        self.wants.entry((hops, hash.to_string())).or_default().askers.insert(conn.to_string());
    }

    /// The pieces waiting for someone to ask
    pub fn wanted(&self) -> BTreeSet<String> {
        self.wants.iter().filter(|(_, w)| w.asked.is_none()).map(|((_, h), _)| h.clone()).collect()
    }

    /// Whether no peer had a piece this node wanted. Said once: to want it again is to ask them again
    pub fn nowhere(&mut self, hash: &str) -> bool {
        self.nowhere.remove(hash)
    }

    /// Whom to ask now, of the peers that may have each piece, and what's come to nothing
    pub fn next(&mut self, peers: impl Fn(&str) -> Vec<String>) -> Vec<Do> {
        let mut todo = Vec::new();
        let waiting: Vec<(u32, String)> = self.wants.iter().filter(|(_, w)| w.asked.is_none()).map(|(k, _)| k.clone()).collect();
        for (hops, hash) in waiting {
            let key = (hops, hash.clone());
            let w = self.wants.get_mut(&key).unwrap();
            let left: Vec<String> = peers(&hash).into_iter().filter(|c| !w.tried.contains(c) && !w.askers.contains(c)).collect();
            if left.is_empty() {
                let w = self.wants.remove(&key).unwrap();
                todo.extend(w.askers.into_iter().map(|conn| Do::Answer { conn, hash: hash.clone(), found: false }));
                if w.mine {
                    self.nowhere.insert(hash);
                }
            } else if let Some(conn) = left.into_iter().find(|c| !self.busy.contains_key(&(c.clone(), hops))) {
                w.asked = Some(conn.clone());
                self.busy.insert((conn.clone(), hops), (hash.clone(), self.now + PATIENCE * (1 + 2 * hops)));
                todo.push(Do::Ask { conn, hash, hops });
            }
        }
        todo
    }

    /// An answer came
    pub fn answered(&mut self, conn: &str, hash: &str, data: Vec<u8>) -> Vec<Do> {
        // the question it's to: of two for the same piece, the one with fewer hops, which is answered first
        let asked = self.busy.iter().find(|((c, _), (h, _))| c == conn && h == hash).map(|((_, hops), _)| *hops);
        if let Some(hops) = asked {
            self.busy.remove(&(conn.to_string(), hops));
        }
        let wants: Vec<(u32, String)> = self.wants.keys().filter(|(_, h)| h == hash).cloned().collect();
        // not wanted any more, or it never was
        if wants.is_empty() {
            return Vec::new();
        }
        if !data.is_empty() && data.len() <= PIECE && sha256(&data) == hash {
            let askers: BTreeSet<String> = wants.iter().filter_map(|k| self.wants.remove(k)).flat_map(|w| w.askers).collect();
            let mut todo = alloc::vec![Do::Keep { hash: hash.to_string(), data }];
            todo.extend(askers.into_iter().map(|conn| Do::Answer { conn, hash: hash.to_string(), found: true }));
            return todo;
        }
        if let Some(hops) = asked {
            self.pass_over(conn, hops, hash);
        }
        if data.is_empty() {
            Vec::new()
        } else {
            alloc::vec![Do::Wrong { conn: conn.to_string(), hash: hash.to_string() }]
        }
    }

    fn pass_over(&mut self, conn: &str, hops: u32, hash: &str) {
        let Some(w) = self.wants.get_mut(&(hops, hash.to_string())) else { return };
        w.tried.insert(conn.to_string());
        if w.asked.as_deref() == Some(conn) {
            w.asked = None;
        }
    }

    /// The questions no answer is to be waited for any more
    fn give_up(&mut self, on: impl Fn(&str, u32) -> bool) {
        let gone: Vec<((String, u32), String)> = self.busy.iter().filter(|((c, _), (_, until))| on(c, *until)).map(|(k, (h, _))| (k.clone(), h.clone())).collect();
        for ((conn, hops), hash) in gone {
            self.pass_over(&conn, hops, &hash);
            self.busy.remove(&(conn, hops));
        }
    }

    /// A connection closed
    pub fn closed(&mut self, conn: &str) {
        self.give_up(|c, _| c == conn);
        self.wants.retain(|_, w| !w.askers.remove(conn) || w.mine || !w.askers.is_empty());
    }

    /// Time passes: those who haven't answered by now are passed over
    pub fn tick(&mut self) {
        self.now += 1;
        let now = self.now;
        self.give_up(|_, until| until <= now);
    }
}

// ── what's offered ──────────────────────────────────────────────────────────

#[derive(Default)]
struct Offers {
    left: VecDeque<String>,
    asked: Option<String>,
    /// it couldn't say: it's still getting it itself, or is a node that doesn't answer this
    unsaid: VecDeque<String>,
}

/// The ntwks that peers offer and this node hasn't got: each peer is asked for the genesis of one at a time. Told
/// once, whatever it says; one that couldn't say is asked again, one ntwk a tick
#[derive(Default)]
pub struct Offered(BTreeMap<String, Offers>);

impl Offered {
    pub fn offered(&mut self, conn: &str, ntwks: Vec<String>) {
        if !ntwks.is_empty() {
            self.0.entry(conn.to_string()).or_default().left.extend(ntwks);
        }
    }

    /// The peers that can be asked now
    pub fn free(&self) -> Vec<String> {
        self.0.iter().filter(|(_, o)| o.asked.is_none() && !o.left.is_empty()).map(|(conn, _)| conn.clone()).collect()
    }

    /// What to ask one of those next: `asking` says so. Ones this node has by now needn't be
    pub fn next(&mut self, conn: &str) -> Option<String> {
        self.0.get_mut(conn)?.left.pop_front()
    }

    pub fn asking(&mut self, conn: &str, ntwk: String) {
        if let Some(o) = self.0.get_mut(conn) {
            o.asked = Some(ntwk);
        }
    }

    /// Bytes came. None: they answer no question of these. Otherwise, whether they're the genesis
    pub fn answered(&mut self, conn: &str, hash: &str, data: &[u8]) -> Option<bool> {
        let o = self.0.get_mut(conn)?;
        let ntwk = o.asked.take_if(|asked| asked == hash)?;
        if data.is_empty() {
            o.unsaid.push_back(ntwk);
        }
        Some(!data.is_empty() && sha256(data) == hash)
    }

    pub fn closed(&mut self, conn: &str) {
        self.0.remove(conn);
    }

    /// Time passes: ask each peer again for one that it couldn't say
    pub fn tick(&mut self) {
        for o in self.0.values_mut() {
            o.left.extend(o.unsaid.pop_front());
        }
    }
}
