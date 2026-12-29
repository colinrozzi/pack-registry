//! What counts, whoever wrote it: stores of events signed here, as a node that doesn't refuse what
//! pack-registry does could write them, read by an app on its own.

mod accepts;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use accepts::{accepts, nearest, stored};
use ed25519_dalek::{Signer, SigningKey};
use ntwk_event::{encode, hex_of_id, id_of, to_sign};
use pack_registry::{App, Options, Packs, Release};

struct Who(SigningKey);

impl Who {
    fn new(seed: u8) -> Who {
        Who(SigningKey::from_bytes(&[seed; 32]))
    }

    /// Bare, as an app says it
    fn hex(&self) -> String {
        self.0.verifying_key().as_bytes().iter().map(|x| format!("{x:02x}")).collect()
    }

    /// As events name it
    fn key(&self) -> String {
        format!("ed25519:{}", self.hex())
    }
}

/// The events of a store, in the order written: each its id, its line of the log, and its file
#[derive(Default)]
struct Store(Vec<(String, String, Vec<u8>)>);

fn options(home: &Path, keys: &Path) -> Options {
    Options { keys: keys.into(), peers_dir: None, ..Options::new(home, ntwk_syncer::free_address().unwrap()) }
}

/// Wait until a store has this many events, and a moment more, for any that shouldn't come
async fn settled(home: &Path, n: usize) {
    for _ in 0..300 {
        if stored(home).len() >= n {
            tokio::time::sleep(Duration::from_millis(500)).await;
            return assert_eq!(stored(home).len(), n);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{} of {n} events", stored(home).len());
}

impl Store {
    /// Write an event of a ntwk, or, with none, a genesis: answers its id
    fn write(&mut self, who: &Who, ntwk: &str, parents: &[&str], body: &str) -> String {
        let parents: Vec<String> = parents.iter().map(|p| p.to_string()).collect();
        let ntwk = Some(ntwk).filter(|n| !n.is_empty());
        let text = encode(ntwk, &who.key(), &parents, body.as_bytes()).unwrap();
        let id = id_of(&text);
        let file = [who.0.sign(to_sign(&id).as_bytes()).to_bytes().as_slice(), &text].concat();
        let after = if parents.is_empty() { "-".to_string() } else { parents.join(",") };
        self.0.push((id.clone(), format!("{id} {} {} {after}\n", ntwk.unwrap_or("-"), who.key()), file));
        id
    }

    fn lay(&self, home: &Path, order: &[usize]) {
        let node = home.join("node");
        std::fs::create_dir_all(node.join("events")).unwrap();
        for (id, _, file) in &self.0 {
            std::fs::write(node.join("events").join(id), file).unwrap();
        }
        std::fs::write(node.join("log"), order.iter().map(|i| self.0[*i].1.as_str()).collect::<String>()).unwrap();
    }

    /// What an app makes of these, once it has read them all and written the `counted` accepts: the same
    /// whatever order they came in. And what it says of each of these names
    async fn read(&self, counted: usize, names: &[&str]) -> (Packs, Vec<Release>, Vec<String>) {
        let n = self.0.len();
        let written: Vec<usize> = (0..n).collect();
        // every other one first, and those last to first: most come before what they follow
        let mixed = written.iter().rev().filter(|i| *i % 2 == 0).chain(written.iter().filter(|i| *i % 2 == 1)).copied().collect();
        let read = |order: Vec<usize>| async move {
            let home = tempfile::tempdir().unwrap();
            self.lay(home.path(), &order);
            let app = App::run(options(home.path(), &home.path().join("keys"))).await.unwrap();
            // and the vouch, and the output's genesis
            settled(home.path(), n + 2 + counted).await;
            let ntwks = app.ntwks().await.unwrap();
            assert_eq!(ntwks.len(), 1, "one packs ntwk: {ntwks:?}");
            let releases = app.releases(&ntwks[0].id).await.unwrap();
            assert_eq!(ntwks[0].events as usize, counted);

            let wrote = accepts(home.path(), &format!("sha256:{}", ntwks[0].id));
            let ids: BTreeSet<&String> = wrote.graph.keys().collect();
            assert!(releases.iter().all(|r| ids.contains(&format!("sha256:{}", r.id))));
            for (event, follows) in &wrote.graph {
                assert_eq!(*follows, nearest(home.path(), event, &ids), "what {event} follows");
            }
            let mut found = Vec::new();
            for name in names {
                // none of the bytes are anywhere: it's what it says that tells
                found.push(app.fetch("", name).await.unwrap_err());
            }
            (ntwks.into_iter().next().unwrap(), releases, wrote.graph, found)
        };
        let (a, b, c) = tokio::join!(read(written.clone()), read(written.into_iter().rev().collect()), read(mixed));
        assert!(a == b && a == c, "whatever order they came in: {a:#?} {b:#?} {c:#?}");
        (a.0, a.1, a.3)
    }
}

const PACKS: &str = "kind packs\nname ours\nnonce 1\n";

fn may(who: &Who, pack: &str) -> String {
    format!("kind publisher\npack {pack}\nkey {}\n", who.key())
}

fn no_more(who: &Who, pack: &str) -> String {
    format!("kind remove\npack {pack}\nkey {}\n", who.key())
}

/// 64 hex, to be a hash of something
fn hash(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

fn release(pack: &str, version: &str, n: u8) -> String {
    format!("kind release\npack {pack}\nversion {version}\ntype actor\nhash sha256:{0}\npiece sha256:{0}\n", hash(n))
}

/// What was released, by pack and then in order
fn released(r: &[Release]) -> Vec<String> {
    r.iter().map(|r| format!("{}@{}", r.pack, r.version)).collect()
}

const NOBODY: &str = "no node that's up has all of";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_creator_or_a_publisher_of_that_pack_may_release_it() {
    let (me, publisher, outsider) = (Who::new(1), Who::new(2), Who::new(3));
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    let x = s.write(&me, &p, &[&p], &release("list", "1", 1));
    let x = s.write(&outsider, &p, &[&x], &release("list", "2", 2));
    // no one but the creator says who may, a publisher neither
    let x = s.write(&outsider, &p, &[&x], &may(&outsider, "counter"));
    let x = s.write(&me, &p, &[&x], &may(&publisher, "counter"));
    let x = s.write(&publisher, &p, &[&x], &may(&outsider, "counter"));
    let x = s.write(&outsider, &p, &[&x], &release("counter", "1", 3));
    let x = s.write(&publisher, &p, &[&x], &release("list", "2", 4));
    let x = s.write(&publisher, &p, &[&x], &format!("{}\n[[handler]]\ntype = \"rpc\"\n", release("counter", "1", 5)));
    let x = s.write(&me, &p, &[&x], &release("counter", "2", 6));
    // removed, and let again
    let x = s.write(&me, &p, &[&x], &no_more(&publisher, "counter"));
    let x = s.write(&publisher, &p, &[&x], &release("counter", "3", 7));
    let x = s.write(&me, &p, &[&x], &may(&publisher, "counter"));
    s.write(&publisher, &p, &[&x], &release("counter", "4", 8));

    let (packs, releases, _) = s.read(8, &[]).await;
    assert_eq!((packs.name.as_str(), packs.author), ("ours", me.hex()));
    assert_eq!(packs.publishers.iter().map(|x| (x.pack.as_str(), x.key.clone())).collect::<Vec<_>>(), [("counter", publisher.hex())]);
    assert_eq!(released(&releases), ["counter@1", "counter@2", "counter@4", "list@1"]);
    let r = &releases[0];
    assert_eq!((r.author.clone(), r.kind.as_str(), r.hash.clone(), r.pieces.clone()), (publisher.hex(), "actor", hash(5), vec![hash(5)]));
    assert_eq!((r.manifest.as_str(), r.clashes), ("[[handler]]\ntype = \"rpc\"\n", false));
}

/// A release is judged by what its author had seen: being let beside it, or later, doesn't make it count, and
/// being removed beside it doesn't undo it
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_is_judged_by_what_its_author_had_seen() {
    let (me, them) = (Who::new(1), Who::new(2));
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    s.write(&them, &p, &[&p], &release("a", "early", 1));
    let let_ = s.write(&me, &p, &[&p], &may(&them, "a"));
    let one = s.write(&them, &p, &[&let_], &release("a", "1", 2));
    let gone = s.write(&me, &p, &[&one], &no_more(&them, "a"));
    let beside = s.write(&them, &p, &[&one], &release("a", "beside", 3));
    // it had seen both branches, and so the removal
    let x = s.write(&them, &p, &[&beside, &gone], &release("a", "after", 4));
    // let again and removed at once, by two nodes of the creator's: removed
    let yes = s.write(&me, &p, &[&x], &may(&them, "a"));
    let no = s.write(&me, &p, &[&x], &no_more(&them, "a"));
    s.write(&them, &p, &[&yes], &release("a", "2", 5));
    let x = s.write(&them, &p, &[&yes, &no], &release("a", "3", 6));
    // and one that follows both settles it
    let x = s.write(&me, &p, &[&x], &may(&them, "a"));
    s.write(&them, &p, &[&x], &release("a", "4", 7));

    let (_, releases, _) = s.read(10, &[]).await;
    assert_eq!(released(&releases).into_iter().collect::<BTreeSet<_>>(), ["a@1", "a@beside", "a@2", "a@4"].map(String::from).into());
}

/// A version is released once. Two that couldn't have known of each other both count: if they're of different
/// things that version is an error which lists them, and each still goes by its hash
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_version_is_released_once() {
    let me = Who::new(1);
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    let one = s.write(&me, &p, &[&p], &release("a", "1", 1));
    let x = s.write(&me, &p, &[&one], &release("a", "1", 2));
    // the same name for another pack, and another name for the same bytes, are fine
    let x = s.write(&me, &p, &[&x], &release("b", "1", 1));
    // at once: other bytes; another manifest; and the same thing twice
    let two = s.write(&me, &p, &[&x], &release("a", "2", 3));
    let other = s.write(&me, &p, &[&x], &release("a", "2", 4));
    let y = s.write(&me, &p, &[&two], &release("a", "3", 5));
    let y2 = s.write(&me, &p, &[&other], &format!("{}\ninitial_state = \"x\"\n", release("a", "3", 5)));
    let z = s.write(&me, &p, &[&y], &release("a", "4", 6));
    let z2 = s.write(&me, &p, &[&y2], &release("a", "4", 6));
    // no one settles it by releasing it again
    s.write(&me, &p, &[&z, &z2], &release("a", "2", 3));

    let names = ["pack:a@1", "pack:a@2", "pack:a@3", "pack:a@4", &format!("pack:sha256:{}", hash(3)), "pack:a@5", &format!("pack:sha256:{}", hash(2)), "a@1", "pack:sha256:0f", "pack:a"];
    let (_, releases, found) = s.read(9, &names).await;
    let clashes: Vec<(String, bool)> = releases.iter().map(|r| (format!("{}@{}", r.pack, r.version), r.clashes)).collect();
    let want = [("a@1", false), ("a@2", true), ("a@2", true), ("a@3", true), ("a@3", true), ("a@4", false), ("a@4", false), ("b@1", false)];
    assert_eq!(clashes, want.map(|(n, c)| (n.to_string(), c)));
    assert!(found[0].starts_with(NOBODY), "{found:?}");
    for (why, (h, ids)) in found[1..3].iter().zip([([3, 4], [&two, &other]), ([5, 5], [&y, &y2])]) {
        assert!(h.iter().all(|h| why.contains(&format!("pack:sha256:{}", hash(*h)))) && ids.iter().all(|i| why.contains(hex_of_id(i).unwrap())), "it lists them: {why}");
    }
    assert!(found[3].starts_with(NOBODY) && found[4].starts_with(NOBODY), "{found:?}");
    assert!(found[5].contains("no release here is") && found[6].contains("no release here is"), "{found:?}");
    assert!(found[7..].iter().all(|w| w.contains("a pack is pack:<name>@<version> or pack:sha256:<64 hex>")), "{found:?}");
}

/// What's no event of these, or says something no one could name or fetch
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_makes_no_sense_does_not_count() {
    let me = Who::new(1);
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    let r = release("a", "1", 1);
    let mut x = p.clone();
    for bad in [
        PACKS.to_string(),
        "kind rename\nname x\n".to_string(),
        may(&me, "a b"),
        format!("kind publisher\npack a\nkey {}\n", me.hex()),
        release("a@b", "1", 1),
        release("a", "", 1),
        release("a", &"1".repeat(65), 1),
        r.replace("actor", "program"),
        r.replace("piece", "part"),
        r.replace("\nhash sha256:", "\nhash "),
        format!("{r}piece {}\n", hash(1)),
        // a module runs with its session's grants
        format!("{}\n[[handler]]\n", r.replace("actor", "module")),
    ] {
        x = s.write(&me, &p, &[&x], &bad);
    }
    // what follows all those is fine
    s.write(&me, &p, &[&x], &r.replace("actor", "module"));
    // and what isn't of packs isn't shown as if it were
    s.write(&me, "", &[], "kind chat\nname lobby\nnonce 1\n");

    let (_, releases, _) = s.read(2, &[]).await;
    assert_eq!((released(&releases), releases[0].kind.as_str()), (vec!["a@1".to_string()], "module"));
}

/// A release whose pieces don't make its hash is its publisher's mistake: its bytes are never taken for what it
/// says, and another release of the same bytes does
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pieces_that_do_not_make_the_hash_are_refused() {
    let me = Who::new(1);
    let (right, wrong) = (b"\0asm right", b"\0asm wrong");
    let (h, w) = (packs_bytes::sha256(right), packs_bytes::sha256(wrong));
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    let release = |pack: &str, piece: &str| format!("kind release\npack {pack}\nversion 1\ntype actor\nhash sha256:{h}\npiece sha256:{piece}\n");
    let x = s.write(&me, &p, &[&p], &release("bad", &w));
    s.write(&me, &p, &[&x], &release("good", &h));
    let home = tempfile::tempdir().unwrap();
    s.lay(home.path(), &[0, 1, 2]);
    std::fs::create_dir_all(home.path().join("bytes")).unwrap();
    for (name, data) in [(&h, right), (&w, wrong)] {
        std::fs::write(home.path().join("bytes").join(name), data).unwrap();
    }
    let app = App::run(options(home.path(), &home.path().join("keys"))).await.unwrap();
    settled(home.path(), 3 + 2 + 3).await;
    let why = app.fetch("", "pack:bad@1").await.unwrap_err();
    assert!(why.contains("don't make its hash"), "{why}");
    let r = app.fetch("", &format!("pack:sha256:{h}")).await.unwrap().release.unwrap();
    assert_eq!((r.pack.as_str(), app.bytes(&r).await.unwrap().as_slice()), ("good", right.as_slice()));
}
