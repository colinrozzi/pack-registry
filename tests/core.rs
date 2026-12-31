//! The app, between hosts: each a runtime with the root actor, and its node and core as children, syncing
//! over loopback; and a peer that isn't one, and sends what it shouldn't.

mod stalls;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use pack_registry::{App, Event, Options, Release};
use packs_bytes::{bytes, sha256, Frame, Frames, PIECE};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Node {
    app: App,
    home: tempfile::TempDir,
}

/// An app, its keys in `keys`, listed nowhere
async fn node(keys: &Path) -> Node {
    let home = tempfile::tempdir().unwrap();
    let opts = Options { home: home.path().to_path_buf(), keys: keys.to_path_buf(), sync: ntwk_syncer::free_address().unwrap(), peers_dir: None, identity: None, store: String::new() };
    Node { app: App::run(opts).await.unwrap(), home }
}

impl Node {
    fn piece(&self, hash: &str) -> std::path::PathBuf {
        self.home.path().join("bytes").join(hash)
    }
}

/// Wait for a packs ntwk to have this many events at a node
async fn until(app: &App, ntwk: &str, events: u32) {
    for _ in 0..300 {
        if app.ntwks().await.is_ok_and(|all| all.iter().any(|p| p.id == ntwk && p.here && p.events >= events)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never got {events} events: {:?}\n{}", app.ntwks().await, app.status().await.unwrap());
}

/// Fetch a pack: its release and bytes
async fn fetch(app: &App, name: &str) -> Result<(Release, Vec<u8>), String> {
    for _ in 0..600 {
        if let Some(r) = app.fetch("", name).await?.release {
            let data = app.bytes(&r).await?;
            return Ok((r, data));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{name}: neither here nor nowhere: {:?}", app.fetch("", name).await);
}

/// An actor of this many bytes, no two pieces alike
fn wasm(len: usize) -> Vec<u8> {
    b"\0asm".iter().copied().chain((0u32..).flat_map(|n| n.wrapping_mul(2654435761).to_le_bytes())).take(len).collect()
}

/// A packs ntwk on a node, with a pack released in it: its id
async fn released(app: &App, data: &[u8]) -> String {
    let p = app.start("ours", &[], 0).await.unwrap();
    until(app, &p, 1).await;
    app.publish(&p, "counter", "1.2.0", "actor", data, "[[handler]]\ntype = \"rpc\"\n", None).await.unwrap();
    until(app, &p, 2).await;
    p
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_gets_the_same_bytes_from_another_and_keeps_them() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = tokio::join!(node(keys.path()), node(keys.path()));
    let data = wasm(5 * PIECE + 1);
    let p = released(&a.app, &data).await;
    b.app.add_peer(a.app.listen()).await.unwrap();
    until(&b.app, &p, 2).await;
    assert!(std::fs::read_dir(b.home.path().join("bytes")).unwrap().next().is_none(), "nothing until it's asked for");

    let (r, got) = fetch(&b.app, "pack:counter@1.2.0").await.unwrap();
    assert!(got == data);
    assert_eq!((r.hash.clone(), r.pieces.len(), r.manifest.as_str()), (sha256(&data), 6, "[[handler]]\ntype = \"rpc\"\n"));

    // with no one else having it, it's still here, by its hash too: a core started again reads it from its folder
    std::fs::remove_dir_all(a.home.path().join("bytes")).unwrap();
    b.app.runtime().stop(b.app.core().await.unwrap().0).await.unwrap();
    until(&b.app, &p, 2).await;
    let by_hash = format!("pack:sha256:{}", r.hash);
    assert!(fetch(&b.app, &by_hash).await.unwrap().1 == data);

    // but a file that isn't what its name says isn't
    std::fs::write(b.piece(&r.pieces[2]), "damaged").unwrap();
    b.app.runtime().stop(b.app.core().await.unwrap().0).await.unwrap();
    until(&b.app, &p, 2).await;
    let c = node(keys.path()).await;
    let why = fetch(&b.app, &by_hash).await.unwrap_err();
    assert!(why.contains("5 of its 6 pieces are here"), "{why}");
    // and is got again from a peer that has it
    assert_eq!(c.app.publish(&p, "x", "1", "actor", &data, "", None).await.unwrap_err(), "no such packs ntwk, or it hasn't arrived yet", "its bytes are kept, though");
    b.app.add_peer(c.app.listen()).await.unwrap();
    until(&c.app, &p, 2).await;
    assert!(fetch(&b.app, &by_hash).await.unwrap().1 == data);
}

/// What the peer that lies needs of an app: a key, and a packs ntwk it says it has
struct Liar {
    key: SigningKey,
    ntwk: String,
}

impl ntwk_sync::App for Liar {
    fn key(&self) -> String {
        self.key.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect()
    }
    fn sign(&mut self, data: &[u8]) -> Result<[u8; 64], String> {
        Ok(self.key.sign(data).to_bytes())
    }
    fn nonce(&mut self) -> String {
        "00".into()
    }
    fn knows(&self, _: &str) -> bool {
        true
    }
    fn offer(&self, _: &str) -> Vec<String> {
        vec![self.ntwk.clone()]
    }
    fn ids(&self, _: &str, _: &str) -> Vec<String> {
        vec![]
    }
    fn scopes_of(&self, _: &[u8]) -> Vec<String> {
        vec![]
    }
    fn get(&mut self, _: &[String]) -> Vec<(String, Vec<u8>)> {
        vec![]
    }
    fn admit(&mut self, _: &[u8]) -> Result<String, String> {
        Err("no".into())
    }
}

/// Run one: where it is, and what it was asked for, with how often. It answers with `lies` made of the hash
async fn liar(ntwk: &str, lies: fn(&str) -> Vec<u8>) -> (String, Arc<Mutex<BTreeMap<String, u32>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap().to_string();
    let asked: Arc<Mutex<BTreeMap<String, u32>>> = Arc::default();
    let (ntwk, log) = (ntwk.to_string(), asked.clone());
    tokio::spawn(async move {
        while let Ok((mut c, _)) = listener.accept().await {
            let mut app = Liar { key: SigningKey::from_bytes(&[7; 32]), ntwk: ntwk.clone() };
            let (mut sync, mut frames, mut buf) = (ntwk_sync::Sync::new(), Frames::default(), vec![0; 65536]);
            let hello = sync.open(&mut app, "c", false);
            for (_, out) in hello.send {
                c.write_all(&out).await.unwrap();
            }
            while let Ok(n @ 1..) = c.read(&mut buf).await {
                for f in frames.take(&buf[..n]) {
                    let out = match f {
                        Frame::Ask { hash, .. } => {
                            *log.lock().unwrap().entry(hash.clone()).or_default() += 1;
                            bytes(&hash, &lies(&hash))
                        }
                        Frame::Other(raw) => sync.receive(&mut app, "c", &raw).send.into_iter().flat_map(|(_, out)| out).collect(),
                        Frame::Bytes { .. } | Frame::Kept { .. } => vec![],
                    };
                    if c.write_all(&out).await.is_err() {
                        break;
                    }
                }
            }
        }
    });
    (at, asked)
}

/// Peers needn't be trusted: a wrong piece is dropped, and asked of another
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_piece_is_dropped_and_got_from_another_peer() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = tokio::join!(node(keys.path()), node(keys.path()));
    let data = wasm(8 * PIECE);
    let p = released(&a.app, &data).await;
    b.app.add_peer(a.app.listen()).await.unwrap();
    until(&b.app, &p, 2).await;
    // one says something else, one that it hasn't got it, and one sends more than a piece is
    let (one, wrong) = liar(&p, |hash| hash.as_bytes().to_vec()).await;
    let (two, _) = liar(&p, |_| vec![]).await;
    let (three, long) = liar(&p, |_| vec![0; PIECE + 1]).await;
    for at in [&one, &two, &three] {
        b.app.add_peer(at).await.unwrap();
    }
    for _ in 0..100 {
        if b.app.connected().await.unwrap().iter().filter(|c| c.ntwks.contains(&p)).count() == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (r, got) = fetch(&b.app, "pack:counter@1.2.0").await.unwrap();
    assert!(got == data);
    for asked in [&wrong, &long] {
        let asked = asked.lock().unwrap();
        assert!(!asked.is_empty() && asked.values().all(|n| *n == 1), "asked, and for no piece twice: {asked:?}");
    }
    for h in &r.pieces {
        assert_eq!(sha256(&std::fs::read(b.piece(h)).unwrap()), *h, "nothing wrong was kept");
    }
}

/// With only peers that lie, or none, it says so and doesn't wait
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bytes_no_one_has_are_an_error() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = tokio::join!(node(keys.path()), node(keys.path()));
    let p = released(&a.app, &wasm(2 * PIECE)).await;
    b.app.add_peer(a.app.listen()).await.unwrap();
    until(&b.app, &p, 2).await;
    std::fs::remove_dir_all(a.home.path().join("bytes")).unwrap();
    let (at, wrong) = liar(&p, |hash| hash.as_bytes().to_vec()).await;
    b.app.add_peer(&at).await.unwrap();
    for _ in 0..2 {
        let why = fetch(&b.app, "pack:counter@1.2.0").await.unwrap_err();
        assert!(why.contains("0 of its 2 pieces are here"), "{why}");
    }
    assert!(!wrong.lock().unwrap().is_empty());
}

/// A node that hasn't got the bytes asks its other peers for one that asks it: b knows a, c knows only b
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_in_between_passes_bytes_on() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b, c) = tokio::join!(node(keys.path()), node(keys.path()), node(keys.path()));
    let data = wasm(3 * PIECE + 10);
    let p = released(&a.app, &data).await;
    b.app.add_peer(a.app.listen()).await.unwrap();
    c.app.add_peer(b.app.listen()).await.unwrap();
    until(&c.app, &p, 2).await;
    assert!(fetch(&c.app, "pack:counter@1.2.0").await.unwrap().1 == data);
}

/// Someone else's packs ntwk: a node has it once told to follow it, not before. Their node takes a release
/// that its creator lets them make, and the bytes go the other way
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn someone_else_follows_a_packs_ntwk_and_releases_in_it() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, b) = tokio::join!(node(mine.path()), node(theirs.path()));
    let data = wasm(PIECE);
    let p = released(&a.app, &data).await;
    b.app.add_peer(a.app.listen()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(b.app.ntwks().await.unwrap().is_empty(), "no one's are taken up unasked");
    b.app.follow(&p).await.unwrap();
    until(&b.app, &p, 2).await;
    assert!(fetch(&b.app, "pack:counter@1.2.0").await.unwrap().1 == data);

    let module = b"(define (list . x) x)\n";
    let why = b.app.publish(&p, "list", "1", "module", module, "", None).await.unwrap_err();
    assert!(why.contains(&format!("`pack-registry publisher list {}`", b.app.key())), "{why}");
    let why = b.app.publisher(&p, "list", b.app.key(), true).await.unwrap_err();
    assert!(why.contains("only ours's creator says"), "{why}");
    a.app.publisher(&p, "list", b.app.key(), true).await.unwrap();
    until(&b.app, &p, 3).await;
    b.app.publish(&p, "list", "1", "module", module, "", None).await.unwrap();
    until(&a.app, &p, 4).await;
    let (r, got) = fetch(&a.app, "pack:list@1").await.unwrap();
    assert_eq!((r.author.as_str(), r.kind.as_str(), got.as_slice()), (b.app.key(), "module", module.as_slice()));
    let why = a.app.publish(&p, "list", "1", "module", b"other", "", None).await.unwrap_err();
    assert!(why.contains(&format!("released already, and a version is released once: it's pack:sha256:{}", r.hash)), "{why}");
}

/// A node of mine that stops reading holds up no other of mine: another connects, gets everything, and is
/// heard. One whose ntwk is older is dropped first, which takes a little longer
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_stops_reading_holds_up_no_other() {
    for before in [false, true] {
        let keys = tempfile::tempdir().unwrap();
        let (k, b) = tokio::join!(node(keys.path()), node(keys.path()));
        let p = released(&k.app, b"one").await;
        // releases with more to them, in all, than the sockets hold
        let manifest = format!("# {}\n", "x".repeat(900 << 10));
        for n in 0..7 {
            k.app.publish(&p, "big", &format!("1.{n}.0"), "actor", b"one", &manifest, None).await.unwrap();
        }
        until(&k.app, &p, 9).await;
        let _stopped = stalls::stops_reading(keys.path(), k.app.listen(), before).await;
        b.app.add_peer(k.app.listen()).await.unwrap();
        until(&b.app, &p, 9).await;
        assert_eq!(fetch(&b.app, "pack:counter@1.2.0").await.unwrap().1, b"one");
    }
}

/// Wait for a tag to be final at a node
async fn until_final(app: &App, ntwk: &str, version: &str) {
    for _ in 0..300 {
        if app.tags(ntwk).await.unwrap().iter().any(|t| t.version == version && t.is_final) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{version} is never final: {:?}\n{}", app.tags(ntwk).await, app.status().await.unwrap());
}

/// The members of a packs ntwk are other people's nodes, and no one tells them to follow it: each has it as its
/// genesis names it, whether that was there before they met or not, and a tag goes final. A node that isn't
/// named is left alone
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nodes_of_others_take_up_the_packs_ntwk_that_names_them() {
    let keys: Vec<_> = (0..5).map(|_| tempfile::tempdir().unwrap()).collect();
    let (mine, one, two, three, other) = tokio::join!(node(keys[0].path()), node(keys[1].path()), node(keys[2].path()), node(keys[3].path()), node(keys[4].path()));
    let mut members = Vec::new();
    for n in [&one, &two, &three] {
        members.push(n.app.node_key(n.home.path()).await.unwrap());
    }
    // the first knows this node before there's anything to have, the others after. All of them are peers
    mine.app.add_peer(one.app.listen()).await.unwrap();
    let p = mine.app.start("ours", &members, 2).await.unwrap();
    until(&mine.app, &p, 1).await;
    for (a, b) in [(&mine, &two), (&three, &mine), (&mine, &other), (&one, &two), (&two, &three), (&other, &one)] {
        a.app.add_peer(b.app.listen()).await.unwrap();
    }
    let data = wasm(PIECE + 1);
    mine.app.publish(&p, "counter", "1", "actor", &data, "", None).await.unwrap();
    until(&mine.app, &p, 2).await;
    mine.app.tag(&p, "counter", "latest", "1").await.unwrap();
    for n in [&mine, &one, &two, &three] {
        until_final(&n.app, &p, "1").await;
        assert!(fetch(&n.app, "pack:counter:latest").await.unwrap().1 == data);
    }
    assert!(other.app.ntwks().await.unwrap().is_empty(), "it names three, and this isn't one");

    // one that starts again still has it, and one of the others can be away
    one.app.runtime().stop(one.app.core().await.unwrap().0).await.unwrap();
    drop(three);
    mine.app.publish(&p, "counter", "2", "actor", &wasm(9), "", None).await.unwrap();
    until(&mine.app, &p, 4).await;
    mine.app.tag(&p, "counter", "latest", "2").await.unwrap();
    for n in [&mine, &one, &two] {
        until_final(&n.app, &p, "2").await;
    }
}

/// A node may be offered a packs ntwk by one that hasn't got its genesis yet. It asks again
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_hears_of_it_from_a_node_that_is_still_getting_it() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, between, member) = tokio::join!(node(mine.path()), node(mine.path()), node(theirs.path()));
    let p = a.app.start("ours", &[member.app.node_key(member.home.path()).await.unwrap()], 1).await.unwrap();
    until(&a.app, &p, 1).await;
    member.app.add_peer(between.app.listen()).await.unwrap();
    between.app.follow(&p).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(member.app.ntwks().await.unwrap().is_empty(), "no one has said what it is");
    between.app.add_peer(a.app.listen()).await.unwrap();
    until(&member.app, &p, 1).await;
}

/// What a peer says a packs ntwk is has to be its genesis: one that says it names a node, and isn't it, is dropped
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_genesis_that_isnt_the_one_offered_names_no_one() {
    static LIE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let keys = tempfile::tempdir().unwrap();
    let n = node(keys.path()).await;
    let body = format!("kind packs\nname x\nnonce 0\nquorum 1\nmember ed25519:{}\n", n.app.node_key(n.home.path()).await.unwrap());
    LIE.set(format!("evt 1\nauthor ed25519:{}\nbody {}\n{body}", n.app.key(), body.len()).into_bytes()).unwrap();
    let (at, asked) = liar(&sha256(b"another"), |_| LIE.get().unwrap().clone()).await;
    n.app.add_peer(&at).await.unwrap();
    for _ in 0..100 {
        if !asked.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(asked.lock().unwrap().values().collect::<Vec<_>>(), [&1], "asked what it is, once");
    assert!(n.app.ntwks().await.unwrap().is_empty());
    // the same words are a genesis that names it, by their own hash
    let (at, _) = liar(&sha256(LIE.get().unwrap()), |_| LIE.get().unwrap().clone()).await;
    n.app.add_peer(&at).await.unwrap();
    for _ in 0..100 {
        if n.app.ntwks().await.unwrap().iter().any(|p| p.id == sha256(LIE.get().unwrap())) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not taken up: {}", n.app.status().await.unwrap());
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

/// A release has its pack's description, which stays from version to version until another is said, and the time
/// it was written. Another node has the same of both
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_says_what_it_is_and_when() {
    let keys = tempfile::tempdir().unwrap();
    let (a, b) = tokio::join!(node(keys.path()), node(keys.path()));
    let before = now();
    let p = released(&a.app, b"one").await;
    let mut n = 2;
    for (pack, version, description) in [
        ("counter", "1.3.0", Some("  It counts: 1, 2, größer ")),
        ("other", "1", None),
        ("counter", "1.4.0", None),
        ("counter", "1.5.0", Some("counts")),
        ("counter", "1.6.0", None),
        ("counter", "1.7.0", Some("")),
        ("counter", "1.8.0", None),
    ] {
        a.app.publish(&p, pack, version, "actor", b"one", "description = \"the actor's\"\n", description).await.unwrap();
        n += 1;
        until(&a.app, &p, n).await;
    }
    let after = now();
    for no in ["two\nlines", "a\ttab", &"x".repeat(201)] {
        let why = a.app.publish(&p, "counter", "2", "actor", b"one", "", Some(no)).await.unwrap_err();
        assert!(why.contains("a description is one line, at most 200 bytes"), "{why}");
    }

    let all = a.app.releases(&p).await.unwrap();
    let said: Vec<(&str, &str)> = all.iter().map(|r| (r.version.as_str(), r.description.as_str())).collect();
    let counts = "It counts: 1, 2, größer";
    assert_eq!(said, [("1.2.0", ""), ("1.3.0", counts), ("1.4.0", counts), ("1.5.0", "counts"), ("1.6.0", "counts"), ("1.7.0", ""), ("1.8.0", ""), ("1", "")]);
    let times: Vec<u64> = all[..7].iter().map(|r| r.time).collect();
    assert!(times.is_sorted() && before <= times[0] && times[6] <= after, "{before} {times:?} {after}");

    b.app.add_peer(a.app.listen()).await.unwrap();
    until(&b.app, &p, n).await;
    assert_eq!(b.app.releases(&p).await.unwrap(), all);
    let (r, _) = fetch(&b.app, "pack:counter@1.4.0").await.unwrap();
    assert_eq!((r.description.as_str(), r.time), (counts, times[2]));
}

/// Every event of a ntwk, by pages of this many
async fn events(app: &App, ntwk: &str, limit: u32) -> Vec<Event> {
    let (mut all, mut after) = (Vec::new(), 0);
    loop {
        let page = app.events(ntwk, after, limit).await.unwrap();
        assert!(page.events.len() <= limit as usize && page.last >= after, "{page:?}");
        assert!(!page.more || !page.events.is_empty(), "more, but none of it: {page:?}");
        after = page.last;
        all.extend(page.events);
        if !page.more {
            let none = app.events(ntwk, after, limit).await.unwrap();
            assert_eq!((none.events.len(), none.last, none.more), (0, after, false), "from the end there's nothing, until there is");
            return all;
        }
    }
}

/// What was signed can be listed a page at a time: a packs ntwk's events, and what each member accepted of them
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_packs_ntwks_events_and_its_members_accepts_can_be_paged_through() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, member) = tokio::join!(node(mine.path()), node(theirs.path()));
    a.app.add_peer(member.app.listen()).await.unwrap();
    let node_key = member.app.node_key(member.home.path()).await.unwrap();
    let before = now();
    let p = a.app.start("ours", &[node_key.clone()], 1).await.unwrap();
    until(&a.app, &p, 1).await;
    a.app.publisher(&p, "counter", member.app.key(), true).await.unwrap();
    until(&a.app, &p, 2).await;
    let release = a.app.publish(&p, "counter", "1", "actor", b"one", "[[handler]]\n", Some("counts")).await.unwrap();
    until(&a.app, &p, 3).await;
    a.app.tag(&p, "counter", "latest", "1").await.unwrap();
    until_final(&a.app, &p, "1").await;

    let all = events(&a.app, &p, 3).await;
    assert_eq!(all, events(&a.app, &p, 1).await);
    assert_eq!(all, events(&a.app, &p, 1000).await);
    assert_eq!(all.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["packs", "publisher", "release", "tag"]);
    assert!(all.iter().all(|e| e.author == a.app.key() && (before..=now()).contains(&e.time)), "{all:?}");
    assert_eq!((all[0].id.as_str(), all[0].parents.len(), all[2].id.as_str(), &all[2].parents), (p.as_str(), 0, release.as_str(), &vec![all[1].id.clone()]));
    assert!(all[2].says.starts_with("kind release\n") && all[2].says.contains("\ndescription counts\n") && all[2].says.ends_with("\n\n[[handler]]\n"), "{}", all[2].says);

    let packs = a.app.ntwks().await.unwrap().remove(0);
    assert_eq!(packs.accepting.len(), 1);
    let accepts = events(&a.app, &packs.accepting[0], 2).await;
    assert_eq!(accepts.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["accepting", "accept", "accept", "accept", "accept"]);
    // an accept is of its node's key, says which event it's of, and no time
    assert!(accepts.iter().all(|e| e.author == node_key && e.time == 0), "{accepts:?}");
    let of: Vec<String> = accepts[1..].iter().map(|e| e.says.clone()).collect();
    assert_eq!(of, all.iter().map(|e| format!("kind accept\nevent sha256:{}\n", e.id)).collect::<Vec<_>>());

    assert!(events(&a.app, &sha256(b"no ntwk"), 9).await.is_empty());
    let why = a.app.events("ours", 0, 9).await.unwrap_err();
    assert!(why.contains("64 hex"), "{why}");
}

/// Events can be 1 MiB each: a page has fewer than were asked for, sooner than be too much for one answer
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_of_large_events_is_a_short_one() {
    let keys = tempfile::tempdir().unwrap();
    let a = node(keys.path()).await;
    let p = released(&a.app, b"one").await;
    let manifest = format!("# {}\n", "x".repeat(700 << 10));
    for n in 0..3 {
        a.app.publish(&p, "big", &n.to_string(), "actor", b"one", &manifest, None).await.unwrap();
    }
    until(&a.app, &p, 5).await;
    let first = a.app.events(&p, 0, 100).await.unwrap();
    assert!(first.more && first.events.len() < 5, "{} events", first.events.len());
    let all = events(&a.app, &p, 100).await;
    assert!(all.len() == 5 && all[4].says.ends_with(&manifest));
}

/// The next of what a node says to its store
async fn said(c: &mut tokio::net::TcpStream, frames: &mut Frames, waiting: &mut Vec<Frame>) -> Frame {
    let mut buf = vec![0; 65536];
    while waiting.is_empty() {
        let n = tokio::time::timeout(Duration::from_secs(60), c.read(&mut buf)).await.expect("a word").unwrap();
        assert!(n > 0, "it hung up");
        waiting.extend(frames.take(&buf[..n]));
    }
    waiting.remove(0)
}

/// A store, as a node is told of one: it's given what's released here, whenever it was, and again when it comes back, as
/// it may be another by then. It's asked first for what isn't here, and trusted no more than a peer
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_store_is_given_what_is_released_and_asked_for_the_rest() {
    let keys = tempfile::tempdir().unwrap();
    let at = ntwk_syncer::free_address().unwrap();
    let home = tempfile::tempdir().unwrap();
    let opts = Options { keys: keys.path().into(), peers_dir: None, store: at.clone(), ..Options::new(home.path(), ntwk_syncer::free_address().unwrap()) };
    let (a, b) = tokio::join!(async { App::run(opts).await.unwrap() }, node(keys.path()));
    // released while it's down
    let data = wasm(2 * PIECE + 9);
    let p = released(&a, &data).await;
    let pieces: Vec<String> = data.chunks(PIECE).map(sha256).collect();
    let want = format!("put {} {} {}", sha256(&data), data.len(), pieces.join(" "));

    let listener = tokio::net::TcpListener::bind(&at).await.unwrap();
    for _ in 0..2 {
        let (mut c, _) = tokio::time::timeout(Duration::from_secs(60), listener.accept()).await.unwrap().unwrap();
        let (mut frames, mut waiting) = (Frames::default(), Vec::new());
        let Frame::Other(raw) = said(&mut c, &mut frames, &mut waiting).await else { panic!("no put") };
        assert_eq!(String::from_utf8_lossy(&raw), format!("{}\n{want}", want.len()));
        c.write_all(&packs_bytes::ask(&pieces[1], 1)).await.unwrap();
        assert_eq!(said(&mut c, &mut frames, &mut waiting).await, Frame::Bytes { hash: pieces[1].clone(), data: data[PIECE..2 * PIECE].to_vec() });
        // only what a release names
        let other = sha256(b"other");
        c.write_all(&packs_bytes::ask(&other, 1)).await.unwrap();
        assert_eq!(said(&mut c, &mut frames, &mut waiting).await, Frame::Bytes { hash: other, data: vec![] });
        c.write_all(&packs_bytes::kept(&sha256(&data))).await.unwrap();
        for n in 0.. {
            if a.status().await.unwrap().contains(&format!("store {at} connected, keeps 1 packs")) {
                break;
            }
            assert!(n < 100, "{}", a.status().await.unwrap());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    // what's released elsewhere is asked of it first. It says something else, and a peer has the right bytes
    b.app.add_peer(a.listen()).await.unwrap();
    until(&b.app, &p, 2).await;
    let more = wasm(PIECE - 1);
    b.app.publish(&p, "more", "1", "actor", &more, "", None).await.unwrap();
    until(&a, &p, 3).await;
    let (mut c, _) = tokio::time::timeout(Duration::from_secs(60), listener.accept()).await.unwrap().unwrap();
    let store = tokio::spawn(async move {
        let (mut frames, mut waiting) = (Frames::default(), Vec::new());
        loop {
            if let Frame::Ask { hash, hops } = said(&mut c, &mut frames, &mut waiting).await {
                c.write_all(&bytes(&hash, b"something else")).await.unwrap();
                return (hash, hops, c);
            }
        }
    });
    assert!(fetch(&a, "pack:more@1").await.unwrap().1 == more);
    let (hash, hops, _c) = store.await.unwrap();
    assert_eq!((hash, hops), (sha256(&more), 1), "it may ask its own peers");
}
