//! What counts, whoever wrote it: stores of events signed here, as a node that doesn't refuse what
//! pack-registry does could write them, read by an app on its own.

mod accepts;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use accepts::{accepts, consensus, nearest, stored, RULES};
use ed25519_dalek::{Signer, SigningKey};
use ntwk_accepting::{accept, accepting};
use ntwk_event::{encode, hex_of_id, id_of, parse, to_sign};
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
        self.sign(who, encode(Some(ntwk).filter(|n| !n.is_empty()), &who.key(), &parents, body.as_bytes()).unwrap())
    }

    /// A member's word that it accepts an event, as its node would write it
    fn accepted(&mut self, who: &Who, ntwk: &str, event: &str) -> String {
        let output = id_of(&accepting(&who.key(), ntwk, RULES).unwrap());
        self.sign(who, accept(&who.key(), &output, event, &[]).unwrap())
    }

    fn sign(&mut self, who: &Who, text: Vec<u8>) -> String {
        let id = id_of(&text);
        let e = parse(&text).unwrap();
        let (ntwk, parents) = (e.ntwk, e.parents);
        let file = [who.0.sign(to_sign(&id).as_bytes()).to_bytes().as_slice(), &text].concat();
        let after = if parents.is_empty() { "-".to_string() } else { parents.join(",") };
        self.0.push((id.clone(), format!("{id} {} {} {after}\n", ntwk.as_deref().unwrap_or("-"), who.key()), file));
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

    /// The same three orders, of a packs ntwk with members: its tags that stand (each its version, and whether it's
    /// final), and what the app says of each of these names. `took` is how many events this node accepts, and
    /// `finals` how many are final
    async fn tags(&self, took: usize, finals: usize, names: &[&str]) -> (Vec<(String, bool)>, Vec<String>) {
        let n = self.0.len();
        let written: Vec<usize> = (0..n).collect();
        let mixed = written.iter().rev().filter(|i| *i % 2 == 0).chain(written.iter().filter(|i| *i % 2 == 1)).copied().collect();
        let read = |order: Vec<usize>| async move {
            let home = tempfile::tempdir().unwrap();
            self.lay(home.path(), &order);
            let app = App::run(options(home.path(), &home.path().join("keys"))).await.unwrap();
            // and the vouch, and the two outputs' geneses
            settled(home.path(), n + 3 + took + finals).await;
            let ntwks = app.ntwks().await.unwrap();
            assert_eq!(ntwks.len(), 1, "one packs ntwk, and nothing of its members' shown as one: {ntwks:?}");
            let p = format!("sha256:{}", ntwks[0].id);
            assert_eq!(accepts(home.path(), &p).graph.len(), took);
            let proofs = consensus(home.path(), &p);
            assert!(proofs.len() == finals && proofs.values().all(|by| by.len() == ntwks[0].quorum as usize), "{proofs:?}");
            let tags: Vec<(String, bool)> = app.tags(&ntwks[0].id).await.unwrap().into_iter().map(|t| (t.version, t.is_final)).collect();
            let mut found = Vec::new();
            for name in names {
                found.push(app.fetch("", name).await.unwrap_err());
            }
            (tags, found)
        };
        let (a, b, c) = tokio::join!(read(written.clone()), read(written.into_iter().rev().collect()), read(mixed));
        assert!(a == b && a == c, "whatever order they came in: {a:#?} {b:#?} {c:#?}");
        a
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
    assert!(found[7..].iter().all(|w| w.contains("a pack is pack:<name>@<version>, pack:<name>:<tag> or pack:sha256:<64 hex>")), "{found:?}");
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

/// What a release says of itself decides nothing: one from before there was a description or a time counts, and
/// so does one that says either wrongly, as if it didn't. The same thing described differently is the same thing
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_description_and_a_time_are_told_and_decide_nothing() {
    let me = Who::new(1);
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    let with = |version: &str, more: &str| format!("{}{more}\n[[handler]]\ndescription no\ntime 5\n", release("a", version, 1));
    let mut x = p.clone();
    for (version, more) in [
        ("1", String::new()),
        ("2", "description it counts\ntime 1766707200123\n".to_string()),
        // no order comes of it
        ("3", "time 1\n".to_string()),
        ("4", format!("description {}\ntime yesterday\n", "x".repeat(201))),
        ("5", "description a\u{1b}[2J\ntime -1\n".to_string()),
    ] {
        x = s.write(&me, &p, &[&x], &with(version, &more));
    }
    s.write(&me, &p, &[&x], &with("6", "description one\n"));
    s.write(&me, &p, &[&x], &with("6", "description another\n"));

    let (_, releases, found) = s.read(8, &["pack:a@6"]).await;
    let said: Vec<(&str, &str, u64)> = releases[..5].iter().map(|r| (r.version.as_str(), r.description.as_str(), r.time)).collect();
    assert_eq!(said, [("1", "", 0), ("2", "it counts", 1766707200123), ("3", "", 1), ("4", "", 0), ("5", "", 0)]);
    assert!(releases.iter().all(|r| !r.clashes) && found[0].starts_with(NOBODY), "{releases:?} {found:?}");
    assert_eq!(releases[5..].iter().map(|r| r.description.as_str()).collect::<BTreeSet<_>>(), ["another", "one"].into());
}

// ── tags ────────────────────────────────────────────────────────────────────

fn members(keys: &[String], quorum: usize) -> String {
    format!("{PACKS}quorum {quorum}\n{}", keys.iter().map(|k| format!("member {k}\n")).collect::<String>())
}

fn tag(pack: &str, tag: &str, release: &str) -> String {
    format!("kind tag\npack {pack}\ntag {tag}\nrelease {release}\n")
}

/// A packs ntwk with three members, 2 of 3, and versions 1 to 5 of the pack `a`, one after another
struct Tagged {
    s: Store,
    me: Who,
    members: [Who; 3],
    p: String,
    versions: Vec<String>,
}

fn tagged() -> Tagged {
    let (me, members_) = (Who::new(1), [Who::new(11), Who::new(12), Who::new(13)]);
    let mut s = Store::default();
    let p = s.write(&me, "", &[], &members(&members_.each_ref().map(Who::key), 2));
    let mut versions: Vec<String> = Vec::new();
    for v in 1..=5 {
        let after = versions.last().unwrap_or(&p).clone();
        versions.push(s.write(&me, &p, &[&after], &release("a", &v.to_string(), v)));
    }
    Tagged { s, me, members: members_, p, versions }
}

impl Tagged {
    /// Tag a version (from 1) as latest, after these
    fn tag(&mut self, version: usize, after: &[&str]) -> String {
        self.s.write(&self.me, &self.p, after, &tag("a", "latest", &self.versions[version - 1]))
    }

    /// The nth member (from 1) accepts an event
    fn accepted(&mut self, n: usize, event: &str) {
        self.s.accepted(&self.members[n - 1], &self.p, event);
    }
}

fn versions(want: &[(&str, bool)]) -> Vec<(String, bool)> {
    want.iter().map(|(v, f)| (v.to_string(), *f)).collect()
}

const LATEST: [&str; 1] = ["pack:a:latest"];

/// Two at once, the first pick of 2 of 3 nodes the same: that's what the name means. A rival that comes late, and that
/// the third takes, changes nothing
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tag_is_final_at_the_quorum_and_a_rival_never_flips_it() {
    let mut t = tagged();
    let x = t.versions[4].clone();
    let (a, b) = (t.tag(1, &[&x]), t.tag(2, &[&x]));
    t.accepted(1, &a);
    t.accepted(2, &b);
    // so far, one each
    let (tags, found) = t.s.tags(6 + 1, 0, &LATEST).await;
    assert_eq!(tags.into_iter().collect::<BTreeSet<_>>(), versions(&[("1", false), ("2", false)]).into_iter().collect());
    assert!(found[0].contains("pack:a:latest isn't final") && found[0].contains("2 of the 3 members"), "{found:?}");
    assert!([&a, &b].iter().all(|t| found[0].contains(hex_of_id(t).unwrap())), "it lists them: {found:?}");

    t.accepted(3, &a);
    let late = t.tag(3, &[&x]);
    // a member that lies, and one that isn't one: neither makes two
    t.accepted(2, &late);
    t.s.accepted(&Who::new(14), &t.p.clone(), &late);
    let (tags, found) = t.s.tags(6 + 1, 1, &LATEST).await;
    assert_eq!(tags[0], ("1".to_string(), true));
    assert_eq!(tags[1..].iter().cloned().collect::<BTreeSet<_>>(), versions(&[("2", false), ("3", false)]).into_iter().collect());
    assert!(found[0].starts_with(NOBODY), "it means a release: {found:?}");
}

/// Three at once, each taken by one of three: none is final, and the name means what it did. The next tag, which
/// follows them all, is every node's next, and settles it
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_split_is_settled_by_the_tag_that_follows() {
    let mut t = tagged();
    let x = t.versions[4].clone();
    let first = t.tag(1, &[&x]);
    t.accepted(1, &first);
    t.accepted(3, &first);
    let split = [2, 3, 4].map(|v| t.tag(v, &[&first]));
    (1..).zip(&split).for_each(|(n, s)| t.accepted(n, s));
    let (tags, found) = t.s.tags(6 + 2, 1, &LATEST).await;
    assert_eq!(tags[0], ("1".to_string(), true));
    assert_eq!(tags[1..].iter().cloned().collect::<BTreeSet<_>>(), versions(&[("2", false), ("3", false), ("4", false)]).into_iter().collect());
    assert!(found[0].starts_with(NOBODY), "{found:?}");

    let next = t.tag(5, &split.each_ref().map(|s| s.as_str()));
    t.accepted(3, &next);
    let (tags, _) = t.s.tags(6 + 3, 1, &[]).await;
    assert_eq!(tags, versions(&[("1", true), ("5", false)]), "it's what stands, and isn't final yet");
    t.accepted(2, &next);
    let (tags, _) = t.s.tags(6 + 3, 2, &[]).await;
    assert_eq!(tags, versions(&[("5", true)]));
}

/// By the creator or a publisher of that pack, of a release of it that its author had seen; and only where there
/// are members to agree
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn which_tags_count() {
    let (me, publisher, outsider, m) = (Who::new(1), Who::new(2), Who::new(3), Who::new(11));
    let mut s = Store::default();
    let p = s.write(&me, "", &[], &members(&[m.key()], 1));
    let let_ = s.write(&me, &p, &[&p], &may(&publisher, "a"));
    let a = s.write(&me, &p, &[&let_], &release("a", "1", 1));
    let b = s.write(&me, &p, &[&a], &release("b", "2", 2));
    let hashed = s.write(&me, &p, &[&b], &release("sha256", "3", 3));
    let mut x = hashed.clone();
    for (who, body) in [
        (&outsider, tag("a", "latest", &a)),
        (&publisher, tag("b", "latest", &b)),
        (&me, tag("a", "latest", &b)),
        (&me, tag("a", "latest", &p)),
        (&me, tag("a", "la test", &a)),
        (&me, tag("sha256", "latest", &hashed)),
    ] {
        x = s.write(who, &p, &[&x], &body);
    }
    // beside the release, so it hadn't seen it
    let blind = s.write(&me, &p, &[&let_], &tag("a", "latest", &a));
    let good = s.write(&publisher, &p, &[&x], &tag("a", "stable", &a));
    for e in [&blind, &x, &good] {
        s.accepted(&m, &p, e);
    }
    // a member's word makes nothing count that doesn't: it's final, and still no tag
    let names = ["pack:a:stable", "pack:a:latest", "pack:b:latest", "pack:sha256:latest"];
    let (tags, found) = s.tags(6, 3, &names).await;
    assert_eq!(tags, versions(&[("1", true)]));
    assert!(found[0].starts_with(NOBODY) && found[1..3].iter().all(|f| f.contains("no tag here is pack:")) && found[3].contains("a pack is"), "{found:?}");

    // no members, no tags; and members that couldn't be a quorum, no packs ntwk
    let mut s = Store::default();
    let p = s.write(&me, "", &[], PACKS);
    let a = s.write(&me, &p, &[&p], &release("a", "1", 1));
    s.write(&me, &p, &[&a], &tag("a", "latest", &a));
    s.write(&me, "", &[], &members(&[m.key(), me.key()], 1));
    let (packs, _, found) = s.read(2, &LATEST).await;
    assert!(packs.quorum == 0 && found[0].contains("no tag here is pack:a:latest"), "{found:?}");
}

/// Its key, and an app's, from a first start of an app in this home
async fn keys_of(home: &Path, keys: &Path) -> (String, String) {
    let app = App::run(options(home, keys)).await.unwrap();
    (app.node_key(home).await.unwrap(), app.key().to_string())
}

fn took(home: &Path, p: &str) -> BTreeSet<String> {
    accepts(home, p).graph.into_keys().collect()
}

/// Which of two rivals a node took follows from no event, so once it's written the node keeps to it: started again it
/// reads both at once, the other first
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_started_again_keeps_to_the_tag_it_took() {
    let home = tempfile::tempdir().unwrap();
    let keys = home.path().join("keys");
    let (node, _) = keys_of(home.path(), &keys).await;
    let (me, other) = (Who::new(1), Who::new(12));
    let mut s = Store::default();
    let p = s.write(&me, "", &[], &members(&[format!("ed25519:{node}"), other.key()], 2));
    let r = s.write(&me, &p, &[&p], &release("a", "1", 1));
    let r2 = s.write(&me, &p, &[&r], &release("a", "2", 2));
    let (x, y) = (s.write(&me, &p, &[&r2], &tag("a", "latest", &r)), s.write(&me, &p, &[&r2], &tag("a", "latest", &r2)));
    // the one of the higher id came first
    let (first, second) = if x > y { (3, 4) } else { (4, 3) };
    s.lay(home.path(), &[0, 1, 2, first]);
    let app = App::run(options(home.path(), &keys)).await.unwrap();
    settled(home.path(), 4 + 3 + 4).await;
    let before = took(home.path(), &p);
    assert!(before.contains(&s.0[first].0));
    drop(app);

    // the other comes, before what's there and after
    let log = home.path().join("node/log");
    let lines = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, format!("{}{lines}", s.0[second].1)).unwrap();
    for _ in 0..2 {
        let app = App::run(options(home.path(), &keys)).await.unwrap();
        settled(home.path(), 4 + 3 + 4 + 1).await;
        assert_eq!(app.tags(p.strip_prefix("sha256:").unwrap()).await.unwrap().len(), 2, "it holds both");
        assert_eq!(took(home.path(), &p), before);
    }
}

/// Three member nodes that each took another tag before they met: none is final. One more settles it, on all
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_nodes_that_split_agree_on_the_next() {
    let keys = tempfile::tempdir().unwrap();
    let homes = [(); 3].map(|_| tempfile::tempdir().unwrap());
    let (a, b, c) = tokio::join!(keys_of(homes[0].path(), keys.path()), keys_of(homes[1].path(), keys.path()), keys_of(homes[2].path(), keys.path()));
    let me = Who::new(1);
    let mut s = Store::default();
    let p = s.write(&me, "", &[], &members(&[&a.0, &b.0, &c.0].map(|k| format!("ed25519:{k}")), 2));
    let mut x = s.write(&me, &p, &[&p], &format!("kind publisher\npack a\nkey ed25519:{}\n", a.1));
    let mut releases = Vec::new();
    for v in 1..=4 {
        x = s.write(&me, &p, &[&x], &release("a", &v.to_string(), v));
        releases.push(x.clone());
    }
    let mut apps = Vec::new();
    for (i, home) in homes.iter().enumerate() {
        s.write(&me, &p, &[&x], &tag("a", "latest", &releases[i]));
        s.lay(home.path(), &[0, 1, 2, 3, 4, 5, 6 + i]);
        apps.push(App::run(options(home.path(), keys.path())).await.unwrap());
    }
    for home in &homes {
        settled(home.path(), 7 + 3 + 7).await;
    }
    apps[0].add_peer(apps[1].listen()).await.unwrap();
    apps[1].add_peer(apps[2].listen()).await.unwrap();
    // each has all three tags, and the others' accepts: 7 and a genesis each. Of what they agree on, 6 are final
    for home in &homes {
        settled(home.path(), 9 + 3 * 8 + 1 + 1 + 6).await;
    }
    let id = p.strip_prefix("sha256:").unwrap();
    for app in &apps {
        assert!(app.tags(id).await.unwrap().iter().filter(|t| !t.is_final).count() == 3);
        assert!(app.fetch("", LATEST[0]).await.unwrap_err().contains("isn't final"));
    }
    let next = apps[2].tag(id, "a", "latest", "4").await.unwrap();
    for (app, home) in apps.iter().zip(&homes) {
        settled(home.path(), 9 + 3 * 8 + 1 + 1 + 6 + 1 + 3 + 1).await;
        let tags = app.tags(id).await.unwrap();
        assert_eq!(tags.iter().map(|t| (t.id.as_str(), t.version.as_str(), t.is_final)).collect::<Vec<_>>(), [(next.as_str(), "4", true)]);
        assert_eq!(consensus(home.path(), &p)[&format!("sha256:{next}")].len(), 2);
    }
}
