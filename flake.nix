{
  description = "pack-registry: packs, distributed as a ntwk";

  inputs = {
    # Its packages: the wasms the core is composed with and ntwk-host embeds. The same revision as
    # ntwk-host and ntwk-syncer in Cargo.lock: tools/update-deps.sh moves both
    ntwk.url = "github:colinrozzi/ntwk";

    # the same Rust as ntwk's
    nixpkgs.follows = "ntwk/nixpkgs";

    # What runs the app on a machine: only the tests use it
    keeper.url = "github:colinrozzi/keeper";

    # An app of its own, whose packs CI releases with ours (.#packs): `nix flake update tickets` takes the newest
    tickets.url = "github:colinrozzi/ntwk-tickets";
  };

  outputs = { self, nixpkgs, ntwk, keeper, tickets, ... }:
    let
      inherit (nixpkgs) lib;
      eachSystem = f: lib.genAttrs (lib.attrNames ntwk.packages) (system:
        f nixpkgs.legacyPackages.${system} ntwk.packages.${system} system);

      # What's wrong if Cargo.lock and flake.lock have different ntwks, or ""
      mismatch =
        let
          source = (lib.findFirst (p: p.name == "ntwk-host") { } (lib.importTOML ./Cargo.lock).package).source or "";
          crates = lib.last (lib.splitString "#" source);
          wasms = ntwk.rev or "a local checkout";
        in
        lib.optionalString (crates != wasms) ''
          two different ntwks: tools/update-deps.sh takes the newest for both
            Cargo.lock (ntwk-host, ntwk-syncer): ${if source == "" then "a local checkout (tools/local-deps.sh is on: use ./build.sh)" else crates}
            flake.lock (its wasms): ${wasms}'';

      vendored = lockFile: { inherit lockFile; allowBuiltinFetchGit = true; };
    in
    {
      packages = eachSystem (pkgs: ntwkPkgs: system:
        let
          # One of the actors, built as build.sh does. The core's and the gateway's manifests are for the root, which has them
          # built in; bytes/ is for the core
          wasm = dir: pkgs.stdenv.mkDerivation {
            name = "packs-${dir}";
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [ (./. + "/${dir}") ./core/manifest.toml ./gateway/manifest.toml ./bytes ];
            };
            sourceRoot = "source/${dir}";
            cargoDeps = pkgs.rustPlatform.importCargoLock (vendored (./. + "/${dir}/Cargo.lock"));
            nativeBuildInputs = with pkgs; [ cargo rustc lld rustPlatform.cargoSetupHook ];
            buildPhase = ''
              runHook preBuild
              cargo build --release --offline --locked --target wasm32-unknown-unknown --target-dir target
              runHook postBuild
            '';
            installPhase = ''
              runHook preInstall
              install -Dm644 -t $out target/wasm32-unknown-unknown/release/*.wasm
              runHook postInstall
            '';
            # the wasm as cargo made it
            dontFixup = true;
          };
          wasms = ntwkPkgs.default;

          # Cargo.toml or Cargo.lock without this package's version, which no dependency has a part in: a new
          # version alone leaves host-deps as it is
          unversioned = file: lib.replaceStrings
            [ "name = \"pack-registry\"\nversion = \"${(lib.importTOML ./Cargo.toml).package.version}\"" ]
            [ "name = \"pack-registry\"\nversion = \"0.0.0\"" ]
            (lib.readFile file);
          hostVendor = pkgs.rustPlatform.importCargoLock {
            lockFileContents = unversioned ./Cargo.lock;
            allowBuiltinFetchGit = true;
          };
        in
        rec {
          # The app without its host, for another to run it (a keeper): its root, packs-app.wasm; the
          # packages that spawns, each by its file's name; and the manifest its node runs with, which
          # its setup takes. No binary, so no check that Cargo.lock has the same ntwk
          app = pkgs.runCommand "packs-app" { nativeBuildInputs = [ ntwkPkgs.ntwk-compose ]; } ''
            mkdir $out
            cp ${wasm "app"}/packs_app.wasm $out/packs-app.wasm
            cp ${wasms}/ntwk-node.wasm $out/
            cp ${ntwk}/node/manifest.toml $out/ntwk-node.toml
            ntwk-compose -o $out/packs-core.wasm ${wasm "core"}/packs_core.wasm \
              ${wasm "rules"}/packs_rules.wasm ${wasms}/ntwk-sync.wasm ${wasms}/ntwk-peers.wasm ${wasms}/ntwk-causal.wasm ${wasms}/ntwk-client.wasm \
              ${wasms}/ntwk-accepting.wasm ${wasms}/ntwk-quorum.wasm
            ntwk-compose -o $out/packs-gateway.wasm ${wasm "gateway"}/packs_gateway.wasm ${wasm "reads"}/packs_reads.wasm
          '';

          # What the host and its tests depend on, compiled as `cargo test --release` does in the dev shell:
          # target.tar.zst, and the config.toml with which cargo takes the same sources. It changes with
          # Cargo.toml, Cargo.lock and ntwk's wasms, not with the code here. tools/ci-target.sh puts it in place
          host-deps = pkgs.stdenv.mkDerivation {
            name = "pack-registry-host-deps";
            dontUnpack = true;
            # as the dev shell's, so cargo finds nothing to do again there
            nativeBuildInputs = with pkgs; [ cargo rustc lld pkg-config zstd ];
            buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
            NTWK_WASMS = "${wasms}";
            cargoToml = unversioned ./Cargo.toml;
            cargoLock = unversioned ./Cargo.lock;
            passAsFile = [ "cargoToml" "cargoLock" ];
            buildPhase = ''
              runHook preBuild
              # A build script can name a file that another crate made, by its path here, and cargo then looks
              # whether that is still there: so target/ is made where it stays
              export CARGO_HOME=$PWD/cargo-home CARGO_TARGET_DIR=$out/target
              mkdir -p $CARGO_HOME src bytes/src
              sed 's|^directory = .*|directory = "${hostVendor}"|' ${hostVendor}/.cargo/config.toml > $CARGO_HOME/config.toml
              cp $cargoTomlPath Cargo.toml
              cp $cargoLockPath Cargo.lock
              cp ${./bytes/Cargo.toml} bytes/Cargo.toml
              touch src/lib.rs bytes/src/lib.rs
              echo 'fn main() {}' > src/main.rs
              cargo test --release --no-run --offline --locked
              # the empty crates standing in for this repo's own: only the dependencies stay
              cargo clean --release --offline -p pack-registry -p packs-bytes
              runHook postBuild
            '';
            installPhase = ''
              runHook preInstall
              cp $CARGO_HOME/config.toml $out/
              tar -C $out/target -c release | zstd -T0 -10 -o $out/target.tar.zst
              find $out/target -type f -not -path "*/release/build/*/out/*" -delete
              find $out/target -type d -empty -delete
              runHook postInstall
            '';
            dontFixup = true;
          };

          # What a release has (.github/workflows/release.yml): the app's files, each with its .sha256
          release = pkgs.runCommand "packs-release" { } ''
            install -Dm644 -t $out ${app}/*
            cd $out
            for f in *; do sha256sum $f > $f.sha256; done
          '';

          # What CI releases in the packs ntwk (tools/publish.sh): for each pack a folder, <name>@<version>, with
          # its pack.wasm, a description, and a manifest.toml if it has one. A version is released once, so what
          # isn't this repo's, or has no releases of its own, has its commit in its version. Another app's packs
          # are one more line, and an input
          packs =
            let
              toml = pkgs.formats.toml { };
              ours = (lib.importTOML ./Cargo.toml).package.version;
              of = src: file: "${(lib.importTOML "${src}/${file}").package.version}+${lib.substring 0 12 (src.rev or "local")}";
              # what an app's root is granted, as its examples/keep.toml has it
              grants = src: name: toml.generate "manifest.toml"
                { inherit ((lib.importTOML "${src}/examples/keep.toml").app.${name}) permission_policy handler; };
              pack = dir: name: version: description: manifest: ''
                install -Dm644 ${dir}/${name}.wasm "$out/${name}@${version}/pack.wasm"
                echo ${lib.escapeShellArg description} > "$out/${name}@${version}/description"
              '' + lib.optionalString (manifest != null) ''
                install -Dm644 ${manifest} "$out/${name}@${version}/manifest.toml"
              '';
              node = dir: src: pack dir "ntwk-node" (of src "node/Cargo.toml") "ntwk's node: a store of signed events" "${dir}/ntwk-node.toml";
              tickets-app = tickets.packages.${system}.app;
              tickets-version = of tickets "Cargo.toml";
            in
            pkgs.runCommand "packs" { } (
              node app ntwk
              + pack app "packs-app" ours "pack-registry's root: spawns its node and packs-core" (grants ./. "packs")
              + pack app "packs-core" ours "pack-registry's core: releases, tags, and packs' bytes" null
              + pack app "packs-gateway" ours "serves what a packs node has over HTTP, read-only" null
              # the node its app is built with: the same pack as ours, if that's the same ntwk
              + node tickets-app tickets.inputs.ntwk
              + pack tickets-app "tickets-app" tickets-version "ntwk-tickets' root: spawns its node and tickets-core" (grants tickets "tickets")
              + pack tickets-app "tickets-core" tickets-version "ntwk-tickets' core: tickets and projects" null
            );

          default =
            if mismatch != "" then throw mismatch else
            pkgs.rustPlatform.buildRustPackage {
              pname = "pack-registry";
              version = (lib.importTOML ./Cargo.toml).package.version;
              src = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ./bytes ];
              };
              cargoLock = vendored ./Cargo.lock;
              nativeBuildInputs = [ pkgs.pkg-config ];
              # nixpkgs has aws-lc-sys and zstd-sys use the system's
              buildInputs = [ pkgs.aws-lc pkgs.zstd ];
              # ntwk-host and ntwk-syncer embed the node and the syncer from here
              NTWK_WASMS = "${wasms}";
              # where src/runtime.rs embeds the actors from
              preBuild = ''
                install -Dm644 ${app}/packs-app.wasm app/target/wasm32-unknown-unknown/release/packs_app.wasm
                install -Dm644 -t build ${app}/packs-core.wasm
              '';
              # the tests talk over loopback
              doCheck = false;
              meta.mainProgram = "pack-registry";
            };
        });

      devShells = eachSystem (pkgs: ntwkPkgs: system:
        let
          shell = more: pkgs.mkShell ({
            packages = [ ntwkPkgs.ntwk-compose ] ++ (with pkgs; [ cargo rustc clippy rustfmt lld pkg-config ]);
            buildInputs = [ pkgs.openssl ] ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.libiconv;
            # build.sh stops on this
            NTWK_MISMATCH = mismatch;
            shellHook = ''
              export NTWK_WASMS="''${NTWK_LOCAL_WASMS:-${ntwkPkgs.default}}"
            '';
          } // more);
        in
        rec {
          # what build.sh needs
          default = shell { };

          # and what the tests need besides: a keeper, the app for it, and what CI releases, as nix builds them from here
          test = shell {
            KEEPER = lib.getExe keeper.packages.${system}.default;
            PACKS_APP = "${self.packages.${system}.app}";
            PACKS = "${self.packages.${system}.packs}";
          };

          # and what CI compiles with: tools/ci-target.sh puts the host's dependencies, compiled, in target/, and
          # their sources, for cargo, in $CARGO_HOME
          ci = test.overrideAttrs (old: {
            nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.zstd ];
            HOST_DEPS = "${self.packages.${system}.host-deps}";
            shellHook = old.shellHook + ''
              export CARGO_HOME=$PWD/target/ci-cargo-home
            '';
          });
        });
    };
}
