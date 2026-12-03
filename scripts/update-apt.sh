#!/bin/sh
# Build a published release's .deb packages and add them to reka18's apt
# repository.
#
#   scripts/update-apt.sh vX.Y.Z APT_CHECKOUT
#
# APT_CHECKOUT is a clone of reka18/apt. ship-release.sh clones it and runs
# this; the checkout's scripts/publish.sh uploads the packages and the
# signed index to that repository's `stable` release. Nothing is committed.
#
# The packages hold the released Linux binaries, nothing rebuilt: this
# downloads the published release's SHA256SUMS, its minisign signature and
# the two Linux tarballs, and refuses unless the signature verifies with a
# key in crates/telchar/src/release_key.pub, its trusted comment names this
# version, and each tarball matches SHA256SUMS. cargo-deb then packages each
# binary with the tag's own crates/telchar/Cargo.toml
# ([package.metadata.deb]) and files, this checks that each package holds
# exactly the released binary, and the apt checkout's scripts/publish.sh
# adds them and signs the index (gpg asks for the apt key's passphrase, if
# gpg-agent doesn't have it from ship-release.sh's pre-flight).
#
# The packages' file dates are the tag's commit time (SOURCE_DATE_EPOCH), so
# running this again for the same release makes the same packages, which
# publish.sh accepts as already published.
#
# Environment (optional):
#   TELCHAR_REPO   GitHub repo (default reka18/telchar-code)
set -eu

die() { printf 'update-apt: error: %s\n' "$*" >&2; exit 1; }
say() { printf 'update-apt: %s\n' "$*" >&2; }

[ $# -eq 2 ] || die "usage: scripts/update-apt.sh vX.Y.Z APT_CHECKOUT"
tag=$1
case "$tag" in
    *[!0-9A-Za-z.+-]*) die "tag must look like v0.2.0, not '$tag'" ;;
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) die "tag must look like v0.2.0, not '$tag'" ;;
esac
version=${tag#v}
apt=$(cd "$2" 2>/dev/null && pwd) || die "no such directory: $2"
[ -x "$apt/scripts/publish.sh" ] || die "$apt is not a checkout of the apt repository (no scripts/publish.sh)"

root=$(cd "$(dirname "$0")/.." && pwd)
repo=${TELCHAR_REPO:-reka18/telchar-code}
pubfile="$root/crates/telchar/src/release_key.pub"
targets="x86_64-unknown-linux-musl aarch64-unknown-linux-musl"

command -v gh >/dev/null || die "gh not found (brew install gh)"
command -v minisign >/dev/null || die "minisign not found (brew install minisign)"
command -v cargo >/dev/null || die "cargo not found"
cargo deb --version >/dev/null 2>&1 || die "cargo-deb not found (cargo install --locked cargo-deb)"
keys=$(grep '^RW' "$pubfile" 2>/dev/null || true)
[ -n "$keys" ] || die "no key in crates/telchar/src/release_key.pub"
git -C "$root" rev-parse -q --verify "refs/tags/$tag" >/dev/null || die "no tag $tag here (git fetch --tags)"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM

# ---------------------------------------------------------------- the release

draft=$(gh release view "$tag" --repo "$repo" --json isDraft --jq .isDraft) \
    || die "gh cannot see release $tag on $repo"
[ "$draft" = false ] || die "$tag is still a draft: publish it first (ship-release.sh)"

mkdir "$work/dl"
gh release download "$tag" --repo "$repo" --dir "$work/dl" \
    --pattern SHA256SUMS --pattern SHA256SUMS.minisig \
    --pattern "telchar-${version}-*-linux-musl.tar.gz" >/dev/null \
    || die "cannot download $tag's assets"
sums="$work/dl/SHA256SUMS"
if [ ! -f "$sums" ] || [ ! -f "${sums}.minisig" ]; then
    die "$tag has no SHA256SUMS or SHA256SUMS.minisig"
fi

comment=""
verified=""
for k in $keys; do
    if comment=$(minisign -V -Q -P "$k" -m "$sums" -x "${sums}.minisig" 2>/dev/null); then
        verified=$k
        break
    fi
done
[ -n "$verified" ] || die "$tag's SHA256SUMS signature doesn't verify with any key in crates/telchar/src/release_key.pub"
case "$comment" in
    "telchar ${version} SHA256SUMS "*) ;;
    *) die "unexpected trusted comment: $comment" ;;
esac
say "SHA256SUMS verified with $verified"

# ---------------------------------------------------------------- packages

src="$work/src"
mkdir "$src"
git -C "$root" archive --format=tar "$tag" | tar -x -C "$src"
manifest="$src/crates/telchar/Cargo.toml"
if ! grep -q '^\[package\.metadata\.deb\]' "$manifest" 2>/dev/null; then
    die "$tag's crates/telchar/Cargo.toml has no [package.metadata.deb]: that release predates apt packaging"
fi
# Same packages on every run for this tag (see the top).
SOURCE_DATE_EPOCH=$(git -C "$root" log -1 --format=%ct "$tag") || die "cannot read $tag's commit time"
export SOURCE_DATE_EPOCH
# cargo-deb looks for the binaries in the tag's own target folder, not in
# one set for this Mac.
CARGO_TARGET_DIR="$src/target"
export CARGO_TARGET_DIR
# cargo-deb writes a pre-release version as Debian does: 1.0.0-rc.1 is 1.0.0~rc.1.
debversion="$(printf '%s' "$version" | sed 's/-/~/')-1"

mkdir "$work/debs"
for t in $targets; do
    case "$t" in
        x86_64-*) arch=amd64 ;;
        aarch64-*) arch=arm64 ;;
    esac
    tarball="telchar-${version}-${t}.tar.gz"
    [ -f "$work/dl/$tarball" ] || die "$tag has no $tarball"
    want=$(awk -v f="$tarball" '$2 == f || $2 == "*" f { print $1 }' "$sums")
    [ -n "$want" ] || die "SHA256SUMS has no line for $tarball"
    got=$(shasum -a 256 "$work/dl/$tarball" | awk '{print $1}')
    [ "$got" = "$want" ] || die "$tarball doesn't match SHA256SUMS"

    bin="$src/target/$t/release"
    mkdir -p "$bin"
    if ! tar -xzOf "$work/dl/$tarball" "telchar-${version}-${t}/telchar" > "$bin/telchar" 2>/dev/null \
        || [ ! -s "$bin/telchar" ]; then
        die "$tarball has no telchar-${version}-${t}/telchar"
    fi
    chmod 755 "$bin/telchar"
    # Telchar's own tmux (D92), packaged at /usr/libexec/telchar/tmux.
    if ! tar -xzOf "$work/dl/$tarball" "telchar-${version}-${t}/libexec/telchar/tmux" > "$bin/tmux" 2>/dev/null \
        || [ ! -s "$bin/tmux" ]; then
        die "$tarball has no telchar-${version}-${t}/libexec/telchar/tmux"
    fi
    chmod 755 "$bin/tmux"
    out="$work/deb-$t"
    mkdir "$out"
    cargo deb --manifest-path "$manifest" --target "$t" --no-build --no-strip \
        --offline -Z xz -o "$out/" >/dev/null || die "cargo deb failed for $t"
    set -- "$out"/*.deb
    if [ $# -ne 1 ] || [ ! -f "$1" ]; then
        die "cargo deb made no single package for $t"
    fi
    deb=$1
    [ "${deb##*/}" = "telchar_${debversion}_${arch}.deb" ] \
        || die "cargo deb made ${deb##*/}, not telchar_${debversion}_${arch}.deb"
    # The package must hold exactly the released binary.
    inside=$(ar -p "$deb" data.tar.xz | tar -xJOf - ./usr/bin/telchar | shasum -a 256 | awk '{print $1}')
    [ "$inside" = "$(shasum -a 256 "$bin/telchar" | awk '{print $1}')" ] \
        || die "${deb##*/} doesn't hold the released binary"
    inside=$(ar -p "$deb" data.tar.xz | tar -xJOf - ./usr/libexec/telchar/tmux | shasum -a 256 | awk '{print $1}')
    [ "$inside" = "$(shasum -a 256 "$bin/tmux" | awk '{print $1}')" ] \
        || die "${deb##*/} doesn't hold the released tmux"
    mv "$deb" "$work/debs/"
    say "built ${deb##*/}"
done

"$apt/scripts/publish.sh" "$work/debs"/*.deb
