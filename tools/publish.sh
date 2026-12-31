#!/bin/sh
# Release packs from a machine that's gone in a minute, as CI's is, and wait until they can be had without it:
#
#   nix build .#packs && tools/publish.sh result <packs ntwk's id> <gateway's url>
#
# The folder has one for each pack, <name>@<version>, as .#packs makes it. It signs as whoever $NTWK_KEYS says, and
# syncs with the nodes listed in $NTWK_PEERS/packs, one of which has to have the packs ntwk. A pack that's
# released already, as the same thing, is only offered again: so when it failed half way, run it again.
# $PACK_REGISTRY is the command, if it isn't the one built here.
set -eu
[ $# -eq 3 ] || { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2; }
packs=$1 ntwk=$2 gateway=${3%/}
registry=${PACK_REGISTRY:-$(dirname "$0")/../target/release/pack-registry}
got=$(mktemp)

# A node that stays up meanwhile: a command's is gone before anyone has fetched the bytes
"$registry" keep > /dev/null &
keep=$!
trap 'kill $keep 2>/dev/null || true; rm -f "$got"' EXIT
echo "releasing as $("$registry" me)"
tries=0
while :; do
    code=0
    "$registry" follow "$ntwk" || code=$?
    [ $code -ne 0 ] || break
    tries=$((tries + 1))
    # 3: that node isn't up yet
    [ $code -eq 3 ] && [ $tries -lt 30 ] || { echo "publish: no node that it reaches has $ntwk" >&2; exit 1; }
    sleep 1
done

# All of them, though one is refused: then what's to be let is said at once
refused=
for p in "$packs"/*@*; do
    name=$(basename "$p") manifest=
    [ ! -f "$p/manifest.toml" ] || manifest=$p/manifest.toml
    "$registry" publish "$p/pack.wasm" --in "$ntwk" --name "${name%%@*}" --version "${name#*@}" \
        --description "$(cat "$p/description")" ${manifest:+--manifest "$manifest"} || refused="$refused $name"
done
[ -z "$refused" ] || { echo "publish: not released:$refused" >&2; exit 1; }

# The gateway's node fetches what it hasn't got, and keeps it
for p in "$packs"/*@*; do
    url="$gateway/pack/$(basename "$p")?in=$ntwk"
    tries=0
    until curl -fsS --max-time 60 -o "$got" "$url"; do
        tries=$((tries + 1))
        [ $tries -lt 60 ] || { echo "publish: it's released, but $url doesn't have it" >&2; exit 1; }
        sleep 1
    done
    cmp "$p/pack.wasm" "$got" || { echo "publish: $url is something else" >&2; exit 1; }
    echo "ok: $url"
done
