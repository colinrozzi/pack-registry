//! The one-shot commands, as a script runs them: the built binary, a process each, against a `keep` that's
//! one too, or keepers with the app as nix builds it for them (`nix develop .#test` says where both are).
//! Everything they'd share with yours (homes, keys, the peers folder) is in a folder of the test's.

use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use serde_json::Value;

struct World {
    dir: tempfile::TempDir,
}

/// Someone at a machine: their keys, and the machine's homes and peers folder
#[derive(Clone, Copy)]
struct Someone<'a> {
    world: &'a World,
    keys: &'static str,
    machine: &'static str,
    /// the folder of a home there, besides which there can be others
    home: &'static str,
}

/// A process that's stopped however the test ends
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl World {
    fn new() -> World {
        World { dir: tempfile::tempdir().unwrap() }
    }

    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    /// Write a file: its path
    fn file(&self, name: &str, data: &[u8]) -> String {
        std::fs::write(self.at(name), data).unwrap();
        self.at(name).to_string_lossy().into_owned()
    }

    fn on(&self, machine: &'static str) -> Someone<'_> {
        Someone { world: self, keys: "me", machine, home: "packs" }
    }
}

impl Someone<'_> {
    fn at(&self, p: &str) -> PathBuf {
        self.world.at(self.machine).join(p)
    }

    fn env(&self, mut c: Command) -> Command {
        c.env("PACK_REGISTRY_HOME", self.at(self.home)).env("NTWK_KEYS", self.world.at("keys").join(self.keys)).env("NTWK_PEERS", self.at("peers")).env("KEEPER_HOME", self.at("keeper"));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pack-registry"));
        c.args(args);
        self.env(c)
    }

    /// Run what stays up, until it's listed among the packs nodes
    async fn up(&self, mut c: Command) -> Kill {
        // a tunnel is a file there too, but isn't named by an address
        let listed = || std::fs::read_dir(self.at("peers/packs")).map_or(0, |d| d.flatten().filter(|f| f.file_name().to_string_lossy().starts_with("127.")).count());
        let before = listed();
        let k = Kill(c.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        for _ in 0..600 {
            if listed() > before {
                return k;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it didn't start");
    }

    async fn keep(&self) -> Kill {
        self.up(self.command(&["keep"])).await
    }

    /// A keeper with examples/keep.toml, but for where things are, that syncs here
    async fn keeper(&self, sync: &str) -> Kill {
        let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("no ${name}: run the tests in nix develop .#test"));
        let mut list = include_str!("../examples/keep.toml").to_string();
        for (from, to) in [
            ("~/.local/share/keeper/packages/packs/packs-app.wasm\"", format!("{}/packs-app.wasm\"", env("PACKS_APP"))),
            ("~/.local/share/pack-registry\"", format!("{}\"", self.at("packs").display())),
            ("127.0.0.1:7804", sync.to_string()),
        ] {
            assert_eq!(list.matches(from).count(), 1, "{from}");
            list = list.replace(from, &to);
        }
        assert!(!list.lines().any(|l| !l.starts_with('#') && l.contains('~')), "nothing of yours: {list}");
        std::fs::create_dir_all(self.at("")).unwrap();
        std::fs::write(self.at("keep.toml"), list).unwrap();
        let mut c = Command::new(env("KEEPER"));
        c.arg("run").arg("--list").arg(self.at("keep.toml"));
        self.up(self.env(c)).await
    }

    /// Run a command to its end, with longer than its own minute: every test runs at once
    fn cmd(&self, args: &[&str]) -> impl std::future::Future<Output = Output> + 'static {
        let mut all = vec![args[0], "--timeout", "120"];
        all.extend(&args[1..]);
        let c = self.command(&all).spawn().unwrap();
        async move { tokio::task::spawn_blocking(move || c.wait_with_output().unwrap()).await.unwrap() }
    }

    /// Run a command that should succeed: its stdout
    async fn ok(&self, args: &[&str]) -> String {
        let o = self.cmd(args).await;
        assert!(o.status.success(), "{args:?}: {o:?}");
        out(&o)
    }

    async fn json(&self, args: &[&str]) -> Value {
        let mut all = vec![args[0], "--json"];
        all.extend(&args[1..]);
        serde_json::from_str(&self.ok(&all).await).unwrap()
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("{v} isn't text"))
}

/// Something that starts as a wasm does, and is a few pieces long
fn wasm() -> Vec<u8> {
    b"\0asm".iter().copied().chain((0u32..100_000).flat_map(|n| n.wrapping_mul(2654435761).to_le_bytes())).collect()
}

/// Two machines of mine, each with a keeper. The mac can reach the box, as through an ssh tunnel, and the box
/// can't reach the mac: what's released on the mac is got on the box, the same bytes
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_machine_gets_what_another_released_each_under_a_keeper() {
    let w = World::new();
    let (mac, there) = (w.on("mac"), w.on("box"));
    let (near, far) = (ntwk_syncer::free_address().unwrap(), ntwk_syncer::free_address().unwrap());
    std::fs::create_dir_all(mac.at("peers/packs")).unwrap();
    std::fs::write(mac.at("peers/packs/box"), format!("{far}\n")).unwrap();
    let (_m, _b) = tokio::join!(mac.keeper(&near), there.keeper(&far));

    let packs = mac.json(&["new", "ours"]).await;
    let (file, manifest) = (w.file("counter.wasm", &wasm()), w.file("counter.toml", b"name = \"x\"\npackage = \"x.wasm\"\n[[handler]]\ntype = \"rpc\"\n"));
    let released = mac.json(&["publish", &file, "--name", "counter", "--version", "1.2.0", "--manifest", &manifest, "--description", "it counts"]).await;
    let (at, today) = (text(&released["time"]), pack_registry::when(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64).unwrap());
    assert!(text(&released["description"]) == "it counts" && at.ends_with('Z') && at <= today.as_str() && at > "2026", "{released}");
    assert_eq!((text(&released["type"]), text(&released["manifest"]), &released["ntwk"]), ("actor", "[[handler]]\ntype = \"rpc\"\n", &packs["id"]));
    assert!(there.at("packs/bytes").read_dir().map_or(true, |mut d| d.next().is_none()), "the box has none of it yet");

    let mut ls = Value::Null;
    for _ in 0..50 {
        ls = there.json(&["ls"]).await;
        if ls[0]["releases"].as_array().is_some_and(|r| !r.is_empty()) {
            break;
        }
    }
    assert_eq!(ls[0]["releases"], serde_json::json!([released]));
    let table = there.ok(&["ls"]).await;
    assert!(table.contains(&format!("  by {}  {}\n    it counts", &text(&released["author"])[..8], &at[..10])), "{table}");
    let to = w.at("got.wasm");
    assert_eq!(there.json(&["get", "pack:counter@1.2.0", "-o", to.to_str().unwrap()]).await, released);
    assert!(std::fs::read(&to).unwrap() == wasm(), "the same bytes");
    let why = there.cmd(&["get", "pack:counter@1.3.0"]).await;
    assert!(why.status.code() == Some(1) && err(&why).contains("no release here is pack:counter@1.3.0"), "{why:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_creator_lets_a_runner_release_a_pack_and_no_longer() {
    let w = World::new();
    let me = w.on("here");
    let file = w.file("list.wisp", b"(define (list . x) x)\n");
    let publish = |version: &'static str, who: &'static [&'static str]| {
        let file = file.clone();
        async move { me.cmd(&[&["publish", &file, "--name", "list", "--version", version], who].concat()).await }
    };
    // with no other node up nothing is written, and what can't be a pack isn't one
    let (alone, not) = tokio::join!(me.cmd(&["new", "ours"]), me.cmd(&["publish", "Cargo.toml", "--name", "x", "--version", "1"]));
    assert_eq!((alone.status.code(), not.status.code()), (Some(3), Some(1)), "{alone:?} {not:?}");
    assert!(err(&alone).contains("nothing was written") && err(&not).contains("neither an actor's wasm nor a .wisp module"));

    let _k = me.keep().await;
    let none = publish("1", &[]).await;
    assert!(err(&none).contains("no packs ntwk is here"), "{none:?}");
    me.ok(&["new", "ours"]).await;
    Someone { keys: "runner", ..me }.ok(&["me"]).await;
    std::fs::copy(w.at("keys/runner/ntwk-me.key"), w.at("keys/me/ntwk-runner.key")).unwrap();
    let (mine, runner) = tokio::join!(me.ok(&["me"]), me.ok(&["me", "--as", "runner"]));
    assert_ne!(mine, runner);

    // refused, and it says what to run, which lets it
    let o = publish("1", &["--as", "runner"]).await;
    assert_eq!(o.status.code(), Some(1));
    let said = err(&o);
    let words: Vec<&str> = said.split('`').nth(1).unwrap_or_else(|| panic!("{said}")).split(' ').collect();
    assert_eq!(words, ["pack-registry", "publisher", "list", &runner]);
    me.ok(&words[1..]).await;
    let o = publish("1", &["--as", "runner"]).await;
    assert!(o.status.success(), "{o:?}");
    let again = publish("1", &[]).await;
    assert!(err(&again).contains("released already"), "{again:?}");
    let ls = me.ok(&["ls", "list"]).await;
    assert!(ls.contains("pack:list@1  module  pack:sha256:") && ls.contains(&format!("publisher of list: {runner}")), "{ls}");

    me.ok(&["remove", "list", &runner]).await;
    let o = publish("2", &["--as", "runner"]).await;
    assert!(err(&o).contains("may not release list"), "{o:?}");
    // who's no publisher is removed already: nothing to write
    let before = me.json(&["ls"]).await;
    me.ok(&["remove", "list", &runner]).await;
    assert_eq!(me.json(&["ls"]).await, before);
}

/// Three nodes under homes of their own on one machine, the members of a packs ntwk, 2 of 3: a tag is moved, and got
/// by, with one of them down too. With two down it isn't final, and the name means what it did
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pack_is_got_by_its_tag_once_two_of_three_nodes_took_it() {
    let w = World::new();
    let me = w.on("mac");
    let none = me.cmd(&["me", "--node"]).await;
    assert!(none.status.code() == Some(1) && err(&none).contains("no node has stayed up in this home yet"), "{none:?}");
    let nodes = ["one", "two", "three"].map(|home| Someone { home, ..me });
    let (mut up, mut new) = (Vec::new(), vec!["new".to_string(), "ours".to_string()]);
    for n in &nodes {
        up.push(n.keep().await);
        new.extend(["--member".to_string(), n.ok(&["me", "--node"]).await]);
    }
    let packs = me.json(&new.iter().map(|x| x.as_str()).collect::<Vec<_>>()).await;
    assert_eq!((packs["quorum"].as_u64(), packs["members"].as_array().unwrap().len()), (Some(2), 3));

    let publish = |version: &'static str, data: Vec<u8>| {
        let file = w.file(&format!("{version}.wasm"), &data);
        async move { me.ok(&["publish", &file, "--name", "counter", "--version", version]).await }
    };
    let got = || async {
        let to = w.at("got.wasm");
        me.ok(&["get", "pack:counter:latest", "-o", to.to_str().unwrap()]).await;
        std::fs::read(&to).unwrap()
    };
    let second: Vec<u8> = wasm().into_iter().chain([1]).collect();
    publish("1", wasm()).await;
    let untagged = me.cmd(&["get", "pack:counter:latest"]).await;
    assert!(err(&untagged).contains("no tag here is pack:counter:latest"), "{untagged:?}");
    let t = me.json(&["tag", "counter", "latest", "1"]).await;
    assert_eq!((text(&t["version"]), &t["final"]), ("1", &Value::Bool(true)));
    assert!(got().await == wasm());

    publish("2", second.clone()).await;
    assert!(got().await == wasm(), "releasing moves no tag");
    up.pop();
    me.ok(&["tag", "counter", "latest", "2"]).await;
    assert!(got().await == second);
    // so already: nothing is written
    let before = me.json(&["ls"]).await;
    me.ok(&["tag", "counter", "latest", "2"]).await;
    assert_eq!(me.json(&["ls"]).await, before);
    let ls = me.ok(&["ls"]).await;
    assert!(ls.contains("pack:counter:latest  is 2  final") && ls.contains("tags are final at 2 of 3 members"), "{ls}");

    up.pop();
    let o = tokio::task::spawn_blocking({
        let mut c = me.command(&["tag", "counter", "latest", "1", "--timeout", "20"]);
        move || c.output().unwrap()
    });
    let o = o.await.unwrap();
    assert!(o.status.code() == Some(124) && err(&o).contains("isn't final: 2 of the 3 members"), "{o:?}");
    let ls = me.ok(&["ls"]).await;
    assert!(ls.contains("pack:counter:latest  is 2  final") && ls.contains("pack:counter:latest  is 1  not final"), "{ls}");
    assert!(got().await == second);
    // and once another is back, it is
    up.push(nodes[1].keep().await);
    for _ in 0..50 {
        if got().await == wasm() {
            return;
        }
    }
    panic!("never final: {}", me.ok(&["ls"]).await);
}

/// The first real quorum: three machines, each someone else's, with a keeper that runs the app and nothing more, are
/// the members of a packs ntwk made on a fourth. No one tells them to follow it, and a tag in it is final
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tag_is_final_at_nodes_of_others_each_under_a_keeper() {
    let w = World::new();
    let mac = w.on("mac");
    let theirs = [("one", "a"), ("two", "b"), ("three", "c")].map(|(machine, keys)| Someone { keys, ..w.on(machine) });
    std::fs::create_dir_all(mac.at("peers/packs")).unwrap();
    let (mut up, mut new) = (Vec::new(), vec!["new".to_string(), "ours".to_string()]);
    for n in &theirs {
        let sync = ntwk_syncer::free_address().unwrap();
        up.push(n.keeper(&sync).await);
        std::fs::write(mac.at("peers/packs").join(n.machine), sync).unwrap();
        new.extend(["--member".to_string(), n.ok(&["me", "--node"]).await]);
    }
    up.push(mac.keeper(&ntwk_syncer::free_address().unwrap()).await);
    mac.ok(&new.iter().map(|x| x.as_str()).collect::<Vec<_>>()).await;
    let file = w.file("counter.wasm", &wasm());
    mac.ok(&["publish", &file, "--name", "counter", "--version", "1"]).await;
    let t = mac.json(&["tag", "counter", "latest", "1"]).await;
    assert_eq!((text(&t["version"]), &t["final"]), ("1", &Value::Bool(true)));
}
