#!/bin/sh
# Build Telchar's own tmux for one release target (D92): the tmux that
# hosts background sessions, run on a private socket with Telchar's own
# config, never the user's tmux.
#
#   scripts/build-tmux.sh TARGET OUT
#
# TARGET is one of the release targets:
#
#   aarch64-apple-darwin, x86_64-apple-darwin   clang with Xcode's SDK;
#                                                libevent and jemalloc linked
#                                                in, the system's ncurses
#   aarch64-unknown-linux-musl,
#   x86_64-unknown-linux-musl                   zig cc: fully static, with
#                                                libevent and ncurses linked in
#
# The binary goes to OUT/tmux, stripped. Sources are downloaded once into
# dist/tmux-src and checked against the pinned SHA-256 sums below; a
# mismatch stops the build. Builds go in dist/tmux-build/TARGET.
#
# Licences (listed in THIRD-PARTY-NOTICES): tmux ISC, libevent BSD-3-Clause,
# ncurses MIT-style (X11), jemalloc BSD-2-Clause.
set -eu

die() { printf 'build-tmux: error: %s\n' "$*" >&2; exit 1; }
say() { printf '== %s\n' "$*" >&2; }

[ $# -eq 2 ] || die "usage: $0 TARGET OUT"
target="$1"
mkdir -p "$2"
out="$(cd "$2" && pwd)"

TMUX_VERSION=3.8
TMUX_SHA256=e79c699c7e949dccd0a4a125e17b8d1261e311b16979dbc8eb34542f3966d82e
LIBEVENT_VERSION=2.1.13-stable
LIBEVENT_SHA256=f7e9383b8c0baa81b687e5b5eecc01beefaf1b19b64151d95ed61647fe7a315c
NCURSES_VERSION=6.5
NCURSES_SHA256=136d91bc269a9a5785e5f9e980bc76ab57428f604ce3e5a5a90cebc767971cc6
JEMALLOC_VERSION=5.3.0
JEMALLOC_SHA256=2db82d1e7119df3e71b7640219b6dfe84789bc0537983c3b7ac4f7189aecfeaa

root="$(cd "$(dirname "$0")/.." && pwd)"
src="$root/dist/tmux-src"
build="$root/dist/tmux-build/$target"
jobs="$(sysctl -n hw.ncpu 2>/dev/null || nproc 2>/dev/null || echo 4)"

case "$target" in
    aarch64-apple-darwin) os=mac arch=arm64 host=aarch64-apple-darwin ;;
    x86_64-apple-darwin) os=mac arch=x86_64 host=x86_64-apple-darwin ;;
    aarch64-unknown-linux-musl) os=linux arch=aarch64 host=aarch64-linux-musl ;;
    x86_64-unknown-linux-musl) os=linux arch=x86_64 host=x86_64-linux-musl ;;
    *) die "unknown target: $target" ;;
esac

sha256() { shasum -a 256 "$1" 2>/dev/null | cut -d' ' -f1 || sha256sum "$1" | cut -d' ' -f1; }

# Download $2 to $src/$1 once, and check it against $3.
fetch() {
    mkdir -p "$src"
    if [ ! -f "$src/$1" ]; then
        say "downloading $1"
        curl -fsSL --proto '=https' -o "$src/$1.part" "$2" || die "downloading $2"
        mv "$src/$1.part" "$src/$1"
    fi
    got="$(sha256 "$src/$1")"
    [ "$got" = "$3" ] || die "$1: SHA-256 is $got, expected $3"
}

fetch "tmux-$TMUX_VERSION.tar.gz" \
    "https://github.com/tmux/tmux/releases/download/$TMUX_VERSION/tmux-$TMUX_VERSION.tar.gz" "$TMUX_SHA256"
fetch "libevent-$LIBEVENT_VERSION.tar.gz" \
    "https://github.com/libevent/libevent/releases/download/release-$LIBEVENT_VERSION/libevent-$LIBEVENT_VERSION.tar.gz" "$LIBEVENT_SHA256"
if [ "$os" = mac ]; then
    fetch "jemalloc-$JEMALLOC_VERSION.tar.bz2" \
        "https://github.com/jemalloc/jemalloc/releases/download/$JEMALLOC_VERSION/jemalloc-$JEMALLOC_VERSION.tar.bz2" "$JEMALLOC_SHA256"
else
    fetch "ncurses-$NCURSES_VERSION.tar.gz" \
        "https://ftp.gnu.org/gnu/ncurses/ncurses-$NCURSES_VERSION.tar.gz" "$NCURSES_SHA256"
fi

rm -rf "$build"
mkdir -p "$build/prefix" "$out"
cd "$build"
prefix="$build/prefix"
log="$build/log"
run() { "$@" >>"$log" 2>&1 || { tail -40 "$log" >&2; die "failed: $*"; }; }

if [ "$os" = mac ]; then
    export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
    export CC=clang CFLAGS="-O2 -arch $arch"
    build_triple=""
else
    command -v zig >/dev/null || die "zig is needed for the Linux targets (brew install zig)"
    export CC="zig cc -target $host" AR="zig ar" RANLIB="zig ranlib" CFLAGS="-O2"
    build_triple="$(uname -m | sed 's/arm64/aarch64/')-apple-darwin"
fi

# ./configure for this target (cross-compiling: --host, and --build when
# zig compiles for Linux from this Mac).
conf() {
    if [ -n "$build_triple" ]; then
        run ./configure --host="$host" --build="$build_triple" "$@"
    else
        run ./configure --host="$host" "$@"
    fi
}

say "libevent $LIBEVENT_VERSION ($target)"
tar xzf "$src/libevent-$LIBEVENT_VERSION.tar.gz"
(cd "libevent-$LIBEVENT_VERSION" &&
    conf --prefix="$prefix" --disable-shared --enable-static \
        --disable-openssl --disable-samples --disable-libevent-regress &&
    run make -j"$jobs" && run make install)

jemalloc=no
if [ "$os" = mac ]; then
    # tmux recommends jemalloc on macOS (calloc doesn't always zero).
    say "jemalloc $JEMALLOC_VERSION ($target)"
    tar xjf "$src/jemalloc-$JEMALLOC_VERSION.tar.bz2"
    (cd "jemalloc-$JEMALLOC_VERSION" &&
        conf --prefix="$prefix" --disable-shared --enable-static \
            --disable-cxx --disable-doc &&
        run make -j"$jobs" build_lib_static &&
        run make install_lib_static install_include)
    jemalloc=yes
    export JEMALLOC_CFLAGS="-I$prefix/include" JEMALLOC_LIBS="$prefix/lib/libjemalloc.a"
else
    say "ncurses $NCURSES_VERSION ($target)"
    tar xzf "$src/ncurses-$NCURSES_VERSION.tar.gz"
    (cd "ncurses-$NCURSES_VERSION" &&
        conf BUILD_CC=cc --prefix="$prefix" \
            --without-cxx --without-cxx-binding --without-ada --without-progs \
            --without-tests --without-manpages --without-debug \
            --disable-shared --enable-static --enable-widec --disable-db-install \
            --with-terminfo-dirs=/etc/terminfo:/lib/terminfo:/usr/share/terminfo:/usr/lib/terminfo \
            --with-default-terminfo-dir=/usr/share/terminfo &&
        run make -j"$jobs" && run make install)
    # tmux's configure links its checks against -lncurses.
    ln -sf libncursesw.a "$prefix/lib/libncurses.a"
    ln -sf libncursesw.a "$prefix/lib/libtinfo.a"
    # -s: stripped as it's linked (zig's objcopy can't strip ELF).
    export LDFLAGS="-L$prefix/lib -static -s" CPPFLAGS="-I$prefix/include -I$prefix/include/ncursesw"
fi

say "tmux $TMUX_VERSION ($target)"
tar xzf "$src/tmux-$TMUX_VERSION.tar.gz"
(cd "tmux-$TMUX_VERSION" &&
    conf --prefix="$build/out" --disable-utf8proc --enable-jemalloc="$jemalloc" \
        LIBEVENT_CFLAGS="-I$prefix/include" LIBEVENT_LIBS="$prefix/lib/libevent_core.a" &&
    run make -j"$jobs")

cp "tmux-$TMUX_VERSION/tmux" "$out/tmux"
if [ "$os" = mac ]; then
    strip -x "$out/tmux" || die "stripping tmux"
fi
chmod 755 "$out/tmux"

# What it links: only the system's libraries on macOS, nothing on Linux.
if [ "$os" = mac ]; then
    if otool -L "$out/tmux" | tail -n +2 | grep -v -e '^\s*/usr/lib/' -e '^\s*/System/' >&2; then
        die "tmux links a library outside the system"
    fi
    case "$(uname -m)" in
        arm64) [ "$arch" = arm64 ] && "$out/tmux" -V >&2 ;;
        x86_64) [ "$arch" = x86_64 ] && "$out/tmux" -V >&2 ;;
    esac
else
    file "$out/tmux" | grep -q "statically linked" || die "tmux isn't statically linked"
    if file "$out/tmux" | grep -q "with debug_info"; then
        die "tmux wasn't stripped"
    fi
fi
say "built $out/tmux ($(sha256 "$out/tmux"))"
