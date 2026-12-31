//! `pack-registry`: packs, distributed as a ntwk. The runtime and what runs in it: src/runtime.rs.
//!
//!   pack-registry keep              a node that stays up, for the commands and other machines to sync with
//!   pack-registry <command> ...     do one thing, and exit once it's done (oneshot.rs)
//!
//! All of it is in `$PACK_REGISTRY_HOME`, or `~/.local/share/pack-registry`: `keep`'s node, packs' bytes, which
//! every node here shares, and a node for each command that runs at once in `spare`. Each signs with your
//! key (`$NTWK_KEYS`, or `~/.local/share/ntwk/keys`). The nodes that stay up list themselves in
//! `$NTWK_PEERS/packs`, where the others find them.

mod oneshot;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use pack_registry::{App, Options};
use tokio::signal::unix::{signal, SignalKind};

const USAGE: &str = "usage: pack-registry keep [--store <address>]
                                            a node that stays up, for the others to sync with. With where a
                                            store-ntwk node on this machine syncs, what's released is kept in that
       pack-registry <command> [options]    one command:
         me [--node]                        your key (or with --as, that identity's), to be let publish by;
                                            with --node, that of the node that stays up here, to be a member by
         new <name> [--member <node's key>]... [--quorum <n>]
                                            start a packs ntwk: you say who may release what in it. A tag in
                                            it is final once n of the members accept it (more than half)
         follow <id>                        have someone else's, by its id
         ls [<pack>]                        what's released, and its tags: final, or not
         publish <file> --name <pack> --version <version> [--manifest <toml>]
                 [--description <one line>]
                                            release an actor's wasm, or a .wisp module. With no description
                                            it keeps that of the pack's last release; an empty one drops it
         tag <pack> <tag> <version>         have pack:<pack>:<tag> name this version from now on, and wait
                                            until it's final
         get <pack:...> [-o <file>]         fetch a pack's bytes, by pack:<name>@<version>, pack:<name>:<tag>
                                            or pack:sha256:<hex>, and write them to a file
         publisher <pack> <key>             let a key release a pack
         remove <pack> <key>                and no longer
       each with [--json], [--timeout <seconds>] (60), and [--as runner|coordinator]: signed by this
       machine's agent runner, or by the session that coordinates your agents. --in <name|id> says which
       packs ntwk, if you have more than one. Exits 0 when done, 1 if it failed, 2 if it was asked
       wrongly, 3 if no other node is up to have what's written (nothing is, then), 124 if it timed out";

fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("PACK_REGISTRY_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/pack-registry")
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    match args.as_slice() {
        ["keep", store @ ..] if matches!(store, [] | ["--store", _]) => match keep(store.get(1).copied().unwrap_or("")).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("pack-registry: {e}");
                ExitCode::FAILURE
            }
        },
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        [command, rest @ ..] if oneshot::COMMANDS.contains(command) => oneshot::main(command, rest).await,
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(oneshot::MISUSED)
        }
    }
}

/// A node and core, up until this is stopped
async fn keep(store: &str) -> Result<(), String> {
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let app = App::run(Options { store: store.to_string(), ..Options::new(home(), ntwk_syncer::free_address()?) }).await?;
    println!("pack-registry keep: syncing on {} (you are {}; data in {})", app.listen(), &app.key()[..16], home().display());
    let gone = async {
        // the root starts its core again if that ends: it's over only if it can't
        let mut misses = 0;
        while misses < 5 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            misses = if app.core().await.is_ok() { 0 } else { misses + 1 };
        }
    };
    tokio::select! {
        r = tokio::signal::ctrl_c() => r.map_err(|e| e.to_string()),
        _ = term.recv() => Ok(()),
        _ = gone => Err("the app has stopped".to_string()),
    }
}
