#!/usr/bin/env bash
# Build crisp-translate with alignment and offline translation (`--features full`) and pack
# it with the libraries it needs:
#
#   scripts/package-translate.sh OUT.tar.gz [RUST_TARGET]
#
# For Linux and macOS, with CrispEmbed and CrispASR (and their submodules) next to this
# repository. BUILD_DIR (default target/package) keeps the compiled libraries.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$(cd "$(dirname "${1:?usage: $0 OUT.tar.gz [RUST_TARGET]}")" && pwd)/$(basename "$1")"
target="${2:-$(rustc -vV | sed -n 's/^host: //p')}"
embed="${CRISPEMBED_SOURCE:-$root/../CrispEmbed}"
asr="${CRISPASR_SOURCE:-$root/../CrispASR}"
build="${BUILD_DIR:-$root/target/package}"
mkdir -p "$build"
build="$(cd "$build" && pwd)"

# GGML_NATIVE would compile for the processor of this machine, not for that of the user.
common=(-DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF -DGGML_BLAS=OFF)
case "$(uname -s)" in
Darwin)
    export MACOSX_DEPLOYMENT_TARGET=12.0
    common+=(-DCMAKE_OSX_DEPLOYMENT_TARGET=12.0)
    beside=@loader_path rpath=@executable_path/lib
    exports="-Wl,-exported_symbol,_crispembed_* -Wl,-exported_symbol,_ocr_*"
    ;;
*)
    beside='$ORIGIN' rpath='$ORIGIN/lib'
    printf '{ global: crispembed_*; ocr_*; local: *; };\n' >"$build/crispembed.map"
    exports="-Wl,--version-script=$build/crispembed.map"
    ;;
esac

# Both libraries contain ggml and some shared sources, in different versions and under the
# same names. So CrispEmbed gets its ggml built in and shows only its own C functions;
# CrispASR comes with its ggml libraries.
cmake -S "$embed" -B "$build/embed" "${common[@]}" -DCRISPEMBED_BUILD_SHARED=ON \
    -DBUILD_SHARED_LIBS=OFF -DCMAKE_POSITION_INDEPENDENT_CODE=ON "-DCMAKE_SHARED_LINKER_FLAGS=$exports"
cmake --build "$build/embed" --target crispembed-shared --parallel "${JOBS:-4}"
cmake -S "$asr" -B "$build/asr" "${common[@]}" -DBUILD_SHARED_LIBS=ON \
    -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON "-DCMAKE_INSTALL_RPATH=$beside" \
    -DCRISPASR_BUILD_TESTS=OFF -DCRISPASR_BUILD_EXAMPLES=OFF -DCRISPASR_BUILD_SERVER=OFF \
    -DCRISPASR_OPUS=OFF -DCRISPASR_AMR=OFF
cmake --build "$build/asr" --target crispasr-lib --parallel "${JOBS:-4}"

(
    cd "$root/translate"
    CRISPEMBED_SYS_LIB_DIR="$build/embed" CRISPASR_SYS_LIB_DIR="$build/asr" \
        RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-rpath,$rpath" \
        cargo build --release --target "$target" -p crisp-translate-cli --features full
)
binary="${CARGO_TARGET_DIR:-$root/translate/target}/$target/release/crisp-translate"

stage="$build/stage"
rm -rf "$stage"
mkdir -p "$stage/lib" "$stage/licenses/CrispEmbed" "$stage/licenses/CrispASR"
cp "$binary" "$root/README.md" "$root/LICENSE" "$stage/"
cp -R "$embed/LICENSE" "$embed"/NOTICE* "$embed/licenses" "$stage/licenses/CrispEmbed/"
cp "$asr/LICENSE" "$asr/THIRD_PARTY_NOTICES.txt" "$stage/licenses/CrispASR/"
cp "$asr/ggml/LICENSE" "$stage/licenses/ggml-LICENSE"

needs() { # the names of the libraries that a file asks for
    if [ "$(uname -s)" = Darwin ]; then
        otool -L "$1" | sed -n '2,$s/^[[:space:]]*\(.*\) (compatibility.*/\1/p' | sed 's#.*/##'
    else
        readelf -d "$1" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p'
    fi
}
add() { # copy those that were built here, and what they ask for in turn
    local name found
    for name in $(needs "$1"); do
        if [ -e "$stage/lib/$name" ]; then continue; fi
        found="$(find "$build/embed" "$build/asr" -name "$name" | head -n 1)"
        if [ -z "$found" ]; then continue; fi # from the system
        cp -L "$found" "$stage/lib/$name"
        add "$stage/lib/$name"
    done
}
add "$stage/crisp-translate"
tar -czf "$out" -C "$stage" .

# Start it as a user would: unpacked somewhere else, without the folder of the build.
check="$(mktemp -d)"
mv "$build" "$build.away"
trap 'mv "$build.away" "$build"; rm -rf "$check"' EXIT
tar -xzf "$out" -C "$check"
env -i "$check/crisp-translate" --version
ls -l "$check" "$check/lib"
echo "Packed $out"
