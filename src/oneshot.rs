//! One-shot commands, for people, scripts and agents: `pack-registry publish`, `ls`, `get`, ...
//!
//! As ntwk-tickets' are. Each starts an app of its own, with a node no other process is using, unlisted and
//! without its actors' logs; catches up with the cores on this machine; does the one thing; and, if it
//! wrote something, waits until another node has it. stdout is the answer (a table, or JSON), stderr is
//! everything else.

use std::cell::RefCell;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use pack_registry::names::find_ntwk;
use pack_registry::{when, App, Identity, Options, Packs, Release, Tag, UNLISTED};
use packs_bytes::sha256;
use tokio::time::sleep;

use crate::{home, USAGE};

pub const COMMANDS: [&str; 9] = ["me", "new", "follow", "ls", "publish", "tag", "get", "publisher", "remove"];

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Asked wrongly; no other node is up; timed out (as timeout(1) says it)
pub const MISUSED: u8 = 2;
const ALONE: u8 = 3;
const TIMED_OUT: u8 = 124;

/// How often the app is asked again while waiting
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq)]
struct Args {
    json: bool,
    timeout: Duration,
    identity: Option<Identity>,
    /// the packs ntwk: its name, or the start of its id
    ntwk: Option<String>,
    /// me's: the node's that stays up here
    node: bool,
    // new's
    members: Vec<String>,
    quorum: u32,
    // publish's
    name: Option<String>,
    version: Option<String>,
    manifest: Option<String>,
    description: Option<String>,
    /// get's: where to write it
    out: Option<String>,
    /// the command's arguments
    words: Vec<String>,
}

fn parse(command: &str, args: &[&str]) -> Result<Args, String> {
    let mut a = Args { json: false, timeout: DEFAULT_TIMEOUT, identity: None, ntwk: None, node: false, members: Vec::new(), quorum: 0, name: None, version: None, manifest: None, description: None, out: None, words: Vec::new() };
    let mut it = args.iter();
    while let Some(&arg) = it.next() {
        if !arg.starts_with('-') {
            a.words.push(arg.to_string());
            continue;
        }
        let mut value = || it.next().map(|v| v.to_string()).ok_or(format!("{arg} wants a value"));
        match arg {
            "--json" => a.json = true,
            "--as" => {
                let who = value()?;
                a.identity = Some(Identity::named(&who).ok_or(format!("--as is runner or coordinator, not {who}"))?);
            }
            "--in" if !matches!(command, "me" | "new" | "follow") => a.ntwk = Some(value()?),
            "--node" if command == "me" => a.node = true,
            "--member" if command == "new" => {
                let k = value()?.to_ascii_lowercase();
                a.members.push(Some(k).filter(|k| is_key(k)).ok_or("--member is a node's key, 64 hex: `pack-registry me --node` says it")?);
            }
            "--quorum" if command == "new" => {
                let v = value()?;
                a.quorum = v.parse().ok().filter(|n| *n > 0).ok_or(format!("--quorum is a number of members, not {v}"))?;
            }
            "--name" if command == "publish" => a.name = Some(value()?),
            "--version" if command == "publish" => a.version = Some(value()?),
            "--manifest" if command == "publish" => a.manifest = Some(value()?),
            "--description" if command == "publish" => a.description = Some(value()?),
            "-o" if command == "get" => a.out = Some(value()?),
            "--timeout" => {
                let v = value()?;
                a.timeout = v.parse().ok().filter(|n| *n > 0).map(Duration::from_secs).ok_or(format!("--timeout is a number of seconds, not {v}"))?;
            }
            _ => return Err(format!("{command} has no option {arg}")),
        }
    }
    let right = match (command, a.words.len()) {
        ("me", n) => n == 0,
        ("ls", n) => n <= 1,
        ("new" | "follow" | "get", n) => n == 1,
        ("publish", n) => n == 1 && a.name.is_some() && a.version.is_some(),
        ("publisher" | "remove", n) => n == 2,
        ("tag", n) => n == 3,
        _ => false,
    };
    if !right {
        return Err(format!("{command}: wrong arguments"));
    }
    Ok(a)
}

/// Why a command didn't do it
enum Failed {
    /// no other node is up that would take it
    Alone(String),
    Because(String),
}

impl From<String> for Failed {
    fn from(e: String) -> Self {
        Failed::Because(e)
    }
}

pub async fn main(command: &str, args: &[&str]) -> ExitCode {
    let args = match parse(command, args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("pack-registry: {e}\n{USAGE}");
            return ExitCode::from(MISUSED);
        }
    };
    let waiting = RefCell::new("starting up".to_string());
    match tokio::time::timeout(args.timeout, run(command, &args, &waiting)).await {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(Failed::Because(e))) => {
            eprintln!("pack-registry: {e}");
            ExitCode::FAILURE
        }
        Ok(Err(Failed::Alone(what))) => {
            eprintln!("pack-registry: {what} (a keeper or `pack-registry keep` runs one), so nothing was written");
            ExitCode::from(ALONE)
        }
        Err(_) => {
            eprintln!("pack-registry: timed out after {}s: {}", args.timeout.as_secs(), waiting.borrow());
            ExitCode::from(TIMED_OUT)
        }
    }
}

async fn run(command: &str, args: &Args, waiting: &RefCell<String>) -> Result<(), Failed> {
    let now = |what: String| *waiting.borrow_mut() = what;
    // read first: a file that can't be released needs no node to say so
    let pack = if command == "publish" { Some(Pack::read(&args.words[0], args.manifest.as_deref())?) } else { None };
    let mut opts = Options::new(home(), UNLISTED.to_string());
    opts.identity = args.identity;
    let app = App::run_spare(opts).await?;
    let words: Vec<&str> = args.words.iter().map(|w| w.as_str()).collect();
    if command == "me" {
        let key = if args.node { app.node_key(&home()).await? } else { app.author().await? };
        return print(args.json, &key, || println!("{key}")).map_err(Failed::from);
    }

    now("catching up with the other nodes".to_string());
    let alone = app.caught_up().await?.is_none();
    match command {
        "ls" => {
            if alone {
                eprintln!("pack-registry: no other node is up here: this is what was known last");
            }
            return ls(&app, args).await;
        }
        "get" => return get(&app, args, now).await,
        _ => {}
    }

    // nothing is written until someone is there to take it: else it would wait in this node, and
    // happen whenever a later command took that up
    if alone {
        return Err(Failed::Alone("no other node is up here".to_string()));
    }
    let me = app.key().to_string();
    if matches!(command, "new" | "follow") {
        // one that's new here is taken up only by nodes of mine
        if !app.connected().await?.iter().any(|p| p.key == me) {
            return Err(Failed::Alone("no other node of yours is up here".to_string()));
        }
        let id = if command == "new" {
            app.start(words[0], &args.members, args.quorum).await?
        } else {
            let id = words[0].to_ascii_lowercase();
            app.follow(&id).await?;
            id
        };
        now(format!("no node that's up has {id}"));
        let packs = loop {
            if let Some(p) = app.ntwks().await?.into_iter().find(|p| p.id == id && p.here) {
                break p;
            }
            sleep(POLL).await;
        };
        reached(&app, &id, &id, Some(&me), now).await?;
        return print(args.json, &packs, || print_packs(&packs)).map_err(Failed::from);
    }

    let ntwks = app.ntwks().await?;
    let packs = find_ntwk(&ntwks, args.ntwk.as_deref())?;
    if !app.connected().await?.iter().any(|p| p.ntwks.contains(&packs.id)) {
        return Err(Failed::Alone(format!("no other node with {} is up here", line(&packs.name))));
    }
    if let Some(pack) = pack {
        let (name, version) = (args.name.as_deref().unwrap_or(""), args.version.as_deref().unwrap_or(""));
        now("keeping its bytes here".to_string());
        // so already: nothing to write. But its bytes may be on no node that's up, so they're kept here all the same
        let is = app.releases(&packs.id).await?.into_iter().find(|r| (r.pack.as_str(), r.version.as_str()) == (name, version) && !r.clashes);
        if let Some(r) = is.filter(|r| (r.kind.as_str(), &r.hash, &r.manifest) == (pack.kind, &sha256(&pack.data), &pack.manifest)) {
            app.keep(&pack.data).await?;
            return print(args.json, &r, || print_release(&r)).map_err(Failed::from);
        }
        let id = app.publish(&packs.id, name, version, pack.kind, &pack.data, &pack.manifest, args.description.as_deref()).await?;
        reached(&app, &packs.id, &id, None, now).await?;
        let r = app.releases(&packs.id).await?.into_iter().find(|r| r.id == id).ok_or("it's written, but doesn't count: this version was released, or you were removed, at the same moment".to_string())?;
        return print(args.json, &r, || print_release(&r)).map_err(Failed::from);
    }
    if command == "tag" {
        let t = tag(&app, packs, words[0], words[1], words[2], now).await?;
        return print(args.json, &t, || print_tag(&t)).map_err(Failed::from);
    }
    let (pack, key, may) = (words[0], key(words[1], &me)?, command == "publisher");
    // so already: nothing to write
    let is = packs.author == key || packs.publishers.iter().any(|p| p.pack == pack && p.key == key);
    if packs.author == key {
        eprintln!("pack-registry: {key} created {}, and may release anything in it", line(&packs.name));
    } else if is != may {
        let id = app.publisher(&packs.id, pack, &key, may).await?;
        reached(&app, &packs.id, &id, None, now).await?;
    }
    let packs = app.ntwks().await?.into_iter().find(|p| p.id == packs.id).ok_or("the packs ntwk is gone".to_string())?;
    print(args.json, &packs, || print_packs(&packs)).map_err(Failed::from)
}

/// Have a tag name a version, and wait until it's final: until then the name means what it did
async fn tag(app: &App, packs: &Packs, pack: &str, tag: &str, version: &str, now: impl Fn(String)) -> Result<Tag, String> {
    let stand = || async { Ok::<_, String>(app.tags(&packs.id).await?.into_iter().filter(|t| t.pack == pack && t.tag == tag).collect::<Vec<_>>()) };
    // so already, and nothing beside it to settle: nothing to write
    if let [t] = stand().await?.as_slice() {
        if t.is_final && t.version == version {
            return Ok(t.clone());
        }
    }
    let id = app.tag(&packs.id, pack, tag, version).await?;
    reached(app, &packs.id, &id, None, &now).await?;
    now(format!(
        "it's written, but isn't final: {} of the {} members have to accept it, and haven't yet, as far as this node knows. Fewer may be up, or have taken another tag made at the same moment: tagging again settles that",
        packs.quorum,
        packs.members.len()
    ));
    loop {
        match stand().await?.into_iter().find(|t| t.id == id) {
            Some(t) if t.is_final => return Ok(t),
            Some(_) => sleep(POLL).await,
            None => return Err("it's written, but doesn't stand: another tag followed it already, or you were removed at the same moment".to_string()),
        }
    }
}

/// Wait until this node's core has placed an event it wrote, and another node has it
async fn reached(app: &App, ntwk: &str, event: &str, whose: Option<&str>, now: impl Fn(String)) -> Result<(), String> {
    now("it's written, but no other node has said it has it. It's kept here, and goes out with a later command".to_string());
    while !app.reached(ntwk, event, whose).await? {
        sleep(POLL).await;
    }
    Ok(())
}

/// A key said whole, or `me`: mine, whoever this writes as
fn key(k: &str, me: &str) -> Result<String, String> {
    match k.to_ascii_lowercase() {
        k if k == "me" => Ok(me.to_string()),
        k if is_key(&k) => Ok(k),
        _ => Err(format!("{k} isn't a key: 64 hex")),
    }
}

fn is_key(k: &str) -> bool {
    k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit())
}

// ── packs ───────────────────────────────────────────────────────────────────

/// What's to be released
struct Pack {
    kind: &'static str,
    data: Vec<u8>,
    manifest: String,
}

impl Pack {
    fn read(file: &str, manifest: Option<&str>) -> Result<Pack, String> {
        let data = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
        let kind = if data.starts_with(b"\0asm") {
            "actor"
        } else if Path::new(file).extension().is_some_and(|e| e == "wisp") && !data.is_empty() && std::str::from_utf8(&data).is_ok() {
            "module"
        } else {
            return Err(format!("{file} is neither an actor's wasm nor a .wisp module"));
        };
        let manifest = match manifest {
            None => String::new(),
            Some(_) if kind == "module" => return Err("a module has no manifest: it runs with its session's grants".to_string()),
            Some(m) => grants(&std::fs::read_to_string(m).map_err(|e| format!("{m}: {e}"))?).map_err(|e| format!("{m}: {e}"))?,
        };
        Ok(Pack { kind, data, manifest })
    }
}

/// An actor's manifest without what its release says: its name, version and package
fn grants(manifest: &str) -> Result<String, String> {
    let mut m: toml_edit::DocumentMut = manifest.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    for said in ["name", "version", "package"] {
        m.remove(said);
    }
    Ok(m.to_string().trim_start().to_string())
}

async fn ls(app: &App, args: &Args) -> Result<(), Failed> {
    #[derive(serde::Serialize)]
    struct Listed {
        #[serde(flatten)]
        packs: Packs,
        releases: Vec<Release>,
        tags: Vec<Tag>,
    }
    let mut ntwks = app.ntwks().await?;
    ntwks.retain(|p| p.here);
    ntwks.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    if args.ntwk.is_some() {
        let one = find_ntwk(&ntwks, args.ntwk.as_deref())?.id.clone();
        ntwks.retain(|p| p.id == one);
    }
    let wanted = args.words.first();
    let mut all = Vec::new();
    for mut packs in ntwks {
        let mut releases = app.releases(&packs.id).await?;
        releases.retain(|r| wanted.is_none_or(|w| r.pack == *w));
        let mut tags = app.tags(&packs.id).await?;
        tags.retain(|t| wanted.is_none_or(|w| t.pack == *w));
        packs.publishers.retain(|p| wanted.is_none_or(|w| p.pack == *w));
        all.push(Listed { packs, releases, tags });
    }
    print(args.json, &all, || {
        for l in &all {
            print_packs(&l.packs);
            l.releases.iter().for_each(print_release);
            l.tags.iter().for_each(print_tag);
        }
    })
    .map_err(Failed::from)
}

async fn get(app: &App, args: &Args, now: impl Fn(String)) -> Result<(), Failed> {
    let name = &args.words[0];
    let ntwk = match &args.ntwk {
        Some(_) => find_ntwk(&app.ntwks().await?, args.ntwk.as_deref())?.id.clone(),
        None => String::new(),
    };
    let release = loop {
        let f = app.fetch(&ntwk, name).await?;
        if let Some(r) = f.release {
            break r;
        }
        now(format!("{} of {}'s {} pieces are here: the next get goes on from there", f.have, name, f.pieces));
        sleep(POLL).await;
    };
    if let Some(out) = &args.out {
        std::fs::write(out, app.bytes(&release).await?).map_err(|e| format!("{out}: {e}"))?;
    }
    print(args.json, &release, || print_release(&release)).map_err(Failed::from)
}

// ── answers ─────────────────────────────────────────────────────────────────

fn print(json: bool, v: &(impl serde::Serialize + ?Sized), table: impl FnOnce()) -> Result<(), String> {
    if json {
        println!("{}", serde_json::to_string_pretty(v).map_err(|e| e.to_string())?);
    } else {
        table();
    }
    Ok(())
}

/// Others' words on one line, as this terminal should have them: nothing that moves its cursor
fn line(x: &str) -> String {
    x.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

fn print_packs(p: &Packs) {
    println!("{}  {}  by {}", line(&p.name), p.id, p.author);
    if p.quorum > 0 {
        println!("  tags are final at {} of {} members: {}", p.quorum, p.members.len(), p.members.iter().map(|m| &m[..8]).collect::<Vec<_>>().join(", "));
    }
    for x in &p.publishers {
        println!("  publisher of {}: {}", x.pack, x.key);
    }
}

fn print_tag(t: &Tag) {
    println!("  pack:{}:{}  is {}  {}  pack:sha256:{}  by {}", t.pack, t.tag, t.version, if t.is_final { "final" } else { "not final" }, t.hash, &t.author[..8]);
}

fn print_release(r: &Release) {
    let clash = if r.clashes { "  (released as different things at once: get it by its hash)" } else { "" };
    // the day, in UTC, that its author says
    let on = when(r.time).map(|t| format!("  {}", t.split('T').next().unwrap_or(""))).unwrap_or_default();
    println!("  pack:{}@{}  {}  pack:sha256:{}  by {}{on}{clash}", r.pack, r.version, r.kind, r.hash, &r.author[..8]);
    if !r.description.is_empty() {
        println!("    {}", line(&r.description));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_command_means_and_what_it_cannot() {
        let a = parse("publish", &["counter.wasm", "--as", "runner", "--name", "counter", "--version", "1.2.0", "--manifest", "m.toml", "--in", "mine"]).unwrap();
        assert_eq!((a.identity, a.name.as_deref(), a.version.as_deref()), (Some(Identity::Runner), Some("counter"), Some("1.2.0")));
        assert_eq!((a.manifest.as_deref(), a.ntwk.as_deref(), a.words), (Some("m.toml"), Some("mine"), vec!["counter.wasm".to_string()]));
        assert_eq!(a.description, None);
        let a = parse("publish", &["a.wasm", "--name", "a", "--version", "1", "--description", ""]).unwrap();
        assert_eq!(a.description.as_deref(), Some(""), "none from now on, which isn't the same as not saying");
        let a = parse("get", &["pack:counter@1.2.0", "-o", "c.wasm", "--timeout", "5"]).unwrap();
        assert_eq!((a.out.as_deref(), a.timeout), (Some("c.wasm"), Duration::from_secs(5)));
        let k = "ab".repeat(32);
        let a = parse("new", &["ours", "--member", &k, "--member", &k.to_uppercase(), "--quorum", "2"]).unwrap();
        assert_eq!((a.members, a.quorum), (vec![k.clone(), k], 2));
        assert!(parse("me", &["--node"]).unwrap().node && parse("tag", &["a", "latest", "1"]).is_ok());
        for (command, args) in [
            ("tag", vec!["a", "latest"]),
            ("new", vec!["ours", "--member", "me"]),
            ("new", vec!["ours", "--quorum", "0"]),
            ("ls", vec!["--node"]),
            ("me", vec!["x"]),
            ("new", vec![]),
            ("new", vec!["mine", "--in", "x"]),
            ("ls", vec!["a", "b"]),
            ("get", vec![]),
            ("get", vec!["pack:a@1", "-o"]),
            ("publish", vec!["a.wasm", "--name", "a"]),
            ("publish", vec!["a.wasm", "--name", "a", "--version", "1", "--description"]),
            ("tag", vec!["a", "latest", "1", "--description", "x"]),
            ("publish", vec!["a.wasm", "--name", "a", "--version", "1", "--as", "me"]),
            ("publisher", vec!["a"]),
            ("remove", vec!["a", "b", "-o", "c"]),
            ("ls", vec!["--timeout", "0"]),
        ] {
            assert!(parse(command, &args).is_err(), "{command} {args:?}");
        }
    }

    #[test]
    fn a_manifest_loses_what_the_release_says_and_nothing_else() {
        let m = "# the counter\nname = \"counter\"\nversion = \"9\"\npackage = \"counter.wasm\"\ninitial_state = \"x\"\n\n# it's called\n[[handler]]\ntype = \"rpc\"\nname = \"kept\"\n";
        let got = grants(m).unwrap();
        assert!(got.starts_with("initial_state = \"x\"\n"), "{got}");
        assert!(got.ends_with("\n# it's called\n[[handler]]\ntype = \"rpc\"\nname = \"kept\"\n"), "{got}");
        assert!(grants("name = ").is_err());
    }
}
