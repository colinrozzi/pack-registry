//! The app from bytes: in a runtime that has none of its packages built in, its root is given its children's
//! wasms (`ntwk:packs/app.setup-from`), as by whoever resolved their names.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ntwk_host::{call, theater, NODE_MANIFEST, NODE_WASM};
use theater::actor::ActorHandle;
use theater::config::actor_manifest::{FileSystemHandlerConfig, ManifestConfig};
use theater::config::permissions::RuntimePermissions;
use theater::handler::HandlerRegistry;
use theater::id::TheaterId;
use theater::messages::{default_init_state, TheaterCommand};
use theater::pack_bridge::{Value, ValueType};
use theater::utils::ResourceCache;
use theater_handler_keys::{KeysHandler, KeysHandlerConfig};
use theater_handler_message_server::{MessageRouter, MessageServerHandler};
use theater_handler_random::{RandomHandler, RandomHandlerConfig};
use theater_handler_tcp::{TcpHandler, TcpHandlerConfig};
use theater_handler_timer::{TimerHandler, TimerHandlerConfig};
use tokio::sync::{mpsc, oneshot};

const APP_WASM: &[u8] = include_bytes!("../app/target/wasm32-unknown-unknown/release/packs_app.wasm");
const CORE_WASM: &[u8] = include_bytes!("../build/packs-core.wasm");
const GATEWAY_WASM: &[u8] = include_bytes!("../build/packs-gateway.wasm");

/// What a spawner grants the app. Not `built_in_only`: its children's wasms are the spawner's
const GRANT: &str = r#"
name = "packs-app"
version = "0.1.0"
package = "packs-app"
handler = [
    { type = "self" },
    { type = "rpc" },
    { type = "message-server" },
    { type = "random" },
    { type = "timer" },
    { type = "lifecycle" },
    { type = "runtime" },
    { type = "filesystem", path = "{home}" },
    { type = "keys", keys = ["ntwk-me", "ntwk-node-*", "ntwk-coordinator"] },
    { type = "tcp", allowed_listen = ["{sync}", "{serve}"] },
]
[permission_policy.runtime]
type = "restrict"
config = { children = true }
"#;

/// A runtime with no packages of its own, and the app's root in it, not set up
struct Host {
    commands: mpsc::UnboundedSender<TheaterCommand>,
    root: ActorHandle,
    home: tempfile::TempDir,
    _keys: tempfile::TempDir,
    sync: String,
    /// where a gateway may serve
    serve: String,
}

impl Host {
    /// With these packages built in
    async fn new(built_in: &[(&str, &[u8])]) -> Host {
        let (home, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (sync, serve) = (ntwk_syncer::free_address().unwrap(), ntwk_syncer::free_address().unwrap());
        let (commands, rx) = mpsc::unbounded_channel();
        let children = RuntimePermissions { inspect: false, mutate: false, children: true, built_in_only: false };
        let files = FileSystemHandlerConfig { path: Some(home.path().into()), new_dir: None, allowed_commands: None };
        let mut registry = HandlerRegistry::new();
        registry.register(theater_handler_self::SelfHandler::new(theater_handler_self::SelfHostConfig {}, commands.clone(), None).with_show_logs(true));
        registry.register(theater_handler_rpc::RpcHandler::new(commands.clone()));
        registry.register(MessageServerHandler::new(None, MessageRouter::new()));
        registry.register(RandomHandler::new(RandomHandlerConfig::default()));
        registry.register(TimerHandler::new(TimerHandlerConfig::default()));
        registry.register(theater_handler_lifecycle::LifecycleHandler::new(commands.clone()));
        registry.register(theater_handler_filesystem::FileSystemHandler::new(files, None));
        registry.register(KeysHandler::new(KeysHandlerConfig { dir: Some(keys.path().into()) }));
        registry.register(TcpHandler::new(TcpHandlerConfig { allowed_listen: Some(vec![sync.clone(), serve.clone()]), allowed_connect: None, ..Default::default() }));
        let runtime = theater_handler_runtime::RuntimeHandler::new(theater_handler_runtime::RuntimeHostConfig {}, Some(children));
        registry.register(built_in.iter().fold(runtime, |r, (name, wasm)| r.with_built_in(*name, Arc::new(wasm.to_vec()))));
        let tx = commands.clone();
        tokio::spawn(async move {
            let mut rt = theater::theater_runtime::TheaterRuntime::new(tx, rx, registry, Arc::new(ResourceCache::new()), theater_native::TokioSpawn).await.unwrap();
            let _ = rt.run().await;
        });

        let grant = GRANT.replace("{home}", &path(home.path())).replace("{sync}", &sync).replace("{serve}", &serve);
        let (response_tx, id) = oneshot::channel();
        commands
            .send(TheaterCommand::SetupActor {
                wasm_bytes: APP_WASM.to_vec(),
                name: Some("packs-app".into()),
                manifest: Some(ManifestConfig::from_toml_str(&grant).unwrap()),
                init_state: default_init_state(),
                response_tx,
                subscription_tx: None,
                parent_id: None,
            })
            .unwrap();
        let root = handle(&commands, id.await.unwrap().unwrap()).await.unwrap();
        call(&root, "theater:simple/actor.init", vec![]).await.unwrap();
        Host { commands, root, home, _keys: keys, sync, serve }
    }

    /// What setup takes
    fn args(&self) -> Vec<Value> {
        let home = path(self.home.path());
        vec![s(&format!("{home}/node")), s(&format!("{home}/bytes")), s(&self.sync), s("ntwk-coordinator"), s(NODE_MANIFEST)]
    }

    /// Set the app up from its children's wasms: answers its core's id
    async fn setup_from(&self, node: &[u8], core: &[u8]) -> Result<String, String> {
        let args = self.args().into_iter().chain([Value::Bytes(node.to_vec()), Value::Bytes(core.to_vec())]).collect();
        call(&self.root, "ntwk:packs/app.setup-from", args).await.map(text)
    }

    /// Call the core the root is running now
    async fn core(&self, f: &str, args: Vec<Value>) -> Result<Value, String> {
        let id = text(call(&self.root, "ntwk:packs/app.core", vec![]).await?);
        let core = handle(&self.commands, TheaterId::parse(&id).unwrap()).await.ok_or("the core's gone")?;
        call(&core, &format!("ntwk:packs/core.{f}"), args).await
    }

    async fn until<T, F: std::future::Future<Output = Result<T, String>>>(&self, f: impl Fn() -> F) -> T {
        let mut last = String::new();
        for _ in 0..300 {
            match f().await {
                Ok(x) => return x,
                Err(e) => last = e,
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("never: {last}");
    }
}

async fn handle(commands: &mpsc::UnboundedSender<TheaterCommand>, id: TheaterId) -> Option<ActorHandle> {
    let (response_tx, rx) = oneshot::channel();
    commands.send(TheaterCommand::GetActorHandle { actor_id: id, response_tx }).unwrap();
    rx.await.unwrap()
}

fn path(p: &Path) -> String {
    std::fs::canonicalize(p).unwrap().to_string_lossy().into_owned()
}

fn s(x: &str) -> Value {
    Value::String(x.into())
}

fn text(v: Value) -> String {
    match v {
        Value::String(x) => x,
        other => panic!("not text: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_app_runs_its_children_from_bytes_and_starts_them_again() {
    let host = Host::new(&[]).await;
    call(&host.root, "ntwk:packs/app.setup", host.args()).await.expect_err("this runtime has no ntwk-node of its own");

    let old = host.setup_from(NODE_WASM, CORE_WASM).await.unwrap();
    let me = text(host.core("me", vec![]).await.unwrap());
    assert_eq!(me.len(), 64, "{me}");
    // its core has the other key it was set up with
    assert_ne!(text(host.core("key", vec![s("ntwk-coordinator")]).await.unwrap()), me);

    // a core started again is of the same bytes
    let (response_tx, stopped) = oneshot::channel();
    host.commands.send(TheaterCommand::StopActor { actor_id: TheaterId::parse(&old).unwrap(), response_tx }).unwrap();
    stopped.await.unwrap().unwrap();
    assert_eq!(text(host.until(|| host.core("me", vec![])).await), me);
    assert_ne!(text(call(&host.root, "ntwk:packs/app.core", vec![]).await.unwrap()), old);
}

/// What a gateway answers a request, whole: "" if it isn't up, or hangs up
fn http(at: &str, path: &str) -> Vec<u8> {
    let mut got = Vec::new();
    if let Ok(mut c) = TcpStream::connect(at) {
        c.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let _ = write!(c, "GET {path} HTTP/1.0\r\n\r\n").and_then(|_| c.read_to_end(&mut got));
    }
    got
}

impl Host {
    /// The gateway that's running, if there is one
    async fn gateway(&self) -> Option<TheaterId> {
        let (response_tx, all) = oneshot::channel();
        self.commands.send(TheaterCommand::GetActors { response_tx }).unwrap();
        all.await.unwrap().unwrap().into_iter().find(|(_, name, _)| name == "packs-gateway").map(|(id, _, _)| id)
    }

    async fn stop(&self, actor_id: TheaterId) {
        let (response_tx, stopped) = oneshot::channel();
        self.commands.send(TheaterCommand::StopActor { actor_id, response_tx }).unwrap();
        stopped.await.unwrap().unwrap();
    }

    /// Until it serves, by a gateway other than this one
    async fn serves(&self, not: Option<TheaterId>) -> TheaterId {
        self.until(|| async {
            let now = self.gateway().await.filter(|id| Some(*id) != not).ok_or("no other gateway")?;
            let at = self.serve.clone();
            let got = tokio::task::spawn_blocking(move || http(&at, "/index.json")).await.unwrap();
            if got.starts_with(b"HTTP/1.1 200 ") { Ok(now) } else { Err(String::from_utf8_lossy(&got).into_owned()) }
        })
        .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gateway_follows_its_core_waits_for_no_one_long_and_ending_takes_nothing_down() {
    let host = Host::new(&[("ntwk-node", NODE_WASM), ("packs-core", CORE_WASM), ("packs-gateway", GATEWAY_WASM)]).await;
    let args = host.args().into_iter().chain([s(&host.serve)]).collect();
    call(&host.root, "ntwk:packs/app.setup-with-gateway", args).await.unwrap();
    let first = host.serves(None).await;

    // a pack larger than sockets hold, asked for by one that never reads it, and by one that does
    let list = |items| Value::List { elem_type: ValueType::String, items };
    let ntwk = text(host.core("start", vec![s("ours"), list(vec![]), Value::U32(0), s("")]).await.unwrap());
    let piece = text(host.core("keep", vec![Value::Bytes(vec![7; 65536])]).await.unwrap());
    let none = Value::Option { inner_type: ValueType::String, value: None };
    host.until(|| host.core("release", vec![s(&ntwk), s("big"), s("1"), s("module"), list(vec![s(&piece); 256]), s(""), none.clone(), s("")])).await;
    let mut stuck = TcpStream::connect(&host.serve).unwrap();
    host.until(|| async { if http(&host.serve, "/pack/big@1").len() > 256 * 65536 { Ok(()) } else { Err("not all of it".to_string()) } }).await;
    write!(stuck, "GET /pack/big@1 HTTP/1.1\r\n\r\n").unwrap();
    let (at, begun) = (host.serve.clone(), std::time::Instant::now());
    let got = tokio::task::spawn_blocking(move || http(&at, "/pack/big@1")).await.unwrap();
    let body = got.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert!(got.len() - body == 256 * 65536 && got[body..].iter().all(|b| *b == 7), "{}", got.len());
    assert!(begun.elapsed() < Duration::from_secs(30), "{:?}", begun.elapsed());
    println!("16 MB beside one that's stuck: {:?}", begun.elapsed());

    // a new core has a new gateway
    let core = text(call(&host.root, "ntwk:packs/app.core", vec![]).await.unwrap());
    host.stop(TheaterId::parse(&core).unwrap()).await;
    let mut gateway = host.serves(Some(first)).await;

    // one that ends is started again, five times, and the app is up without it
    let core = text(call(&host.root, "ntwk:packs/app.core", vec![]).await.unwrap());
    for _ in 0..5 {
        host.stop(gateway).await;
        gateway = host.serves(Some(gateway)).await;
    }
    host.stop(gateway).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(host.gateway().await.is_none() && http(&host.serve, "/index.json").is_empty());
    assert_eq!(text(call(&host.root, "ntwk:packs/app.core", vec![]).await.unwrap()), core);
    host.core("me", vec![]).await.unwrap();
}

/// What reads requests from the internet can't sign, write, or call what does. Its own imports are all it can reach:
/// of the core, what packs-reads has, and that only reads
#[test]
fn the_gateway_can_only_read() {
    let imports = |pact: &str| {
        let said = pact.split("\nimports {\n").nth(1).unwrap().split("\n}\n").next().unwrap();
        said.lines().filter_map(|l| l.strip_suffix(" {")).map(|l| l.trim().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(imports(include_str!("../gateway/gateway.pact")), ["theater:simple/self", "theater:simple/tcp", "theater:simple/timer", "ntwk:packs/reads"]);
    assert_eq!(imports(include_str!("../reads/reads.pact")), ["theater:simple/rpc"]);
    let asks: Vec<&str> = include_str!("../reads/src/lib.rs").lines().filter_map(|l| l.trim().strip_prefix("ask(\"")?.split('"').next()).collect();
    assert_eq!(asks, ["ntwks", "releases", "tags", "fetch", "piece"]);
    let manifest = ManifestConfig::from_toml_str(include_str!("../gateway/manifest.toml")).unwrap();
    assert_eq!(manifest.handlers.iter().map(|h| h.type_name()).collect::<Vec<_>>(), ["self", "rpc", "tcp", "timer"]);
}
