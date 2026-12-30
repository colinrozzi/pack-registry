//! The app, between hosts: each a runtime with the root actor, and its node and core as children, syncing
//! over loopback; and a peer that isn't one, and sends what it shouldn't.

mod stalls;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use pack_registry::{App, Options, Release};
use packs_bytes::{bytes, sha256, Frame, Frames, PIECE};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Node {
    app: App,
    home: tempfile::TempDir,
}

/// An app, its keys in `keys`, listed nowhere
async fn node(keys: &Path) -> Node {
    let home = tempfile::tempdir().unwrap();
    let opts = Options { home: home.path().to_path_buf(), keys: keys.to_path_buf(), sync: ntwk_syncer::free_address().unwrap(), peers_dir: None, identity: None };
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
    app.publish(&p, "counter", "1.2.0", "actor", data, "[[handler]]\ntype = \"rpc\"\n").await.unwrap();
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
    assert_eq!(c.app.publish(&p, "x", "1", "actor", &data, "").await.unwrap_err(), "no such packs ntwk, or it hasn't arrived yet", "its bytes are kept, though");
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
                        Frame::Bytes { .. } => vec![],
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
    let why = b.app.publish(&p, "list", "1", "module", module, "").await.unwrap_err();
    assert!(why.contains(&format!("`pack-registry publisher list {}`", b.app.key())), "{why}");
    let why = b.app.publisher(&p, "list", b.app.key(), true).await.unwrap_err();
    assert!(why.contains("only ours's creator says"), "{why}");
    a.app.publisher(&p, "list", b.app.key(), true).await.unwrap();
    until(&b.app, &p, 3).await;
    b.app.publish(&p, "list", "1", "module", module, "").await.unwrap();
    until(&a.app, &p, 4).await;
    let (r, got) = fetch(&a.app, "pack:list@1").await.unwrap();
    assert_eq!((r.author.as_str(), r.kind.as_str(), got.as_slice()), (b.app.key(), "module", module.as_slice()));
    let why = a.app.publish(&p, "list", "1", "module", b"other", "").await.unwrap_err();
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
            k.app.publish(&p, "big", &format!("1.{n}.0"), "actor", b"one", &manifest).await.unwrap();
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
    mine.app.publish(&p, "counter", "1", "actor", &data, "").await.unwrap();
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
    mine.app.publish(&p, "counter", "2", "actor", &wasm(9), "").await.unwrap();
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
