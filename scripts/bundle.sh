#!/bin/sh
# Builds the offline archives: a release archive plus Xray and the geo files.
# Usage: scripts/bundle.sh <directory with release archives> <output directory>
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
archives=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
tag=$(sed -n 's/^const TESTED_XRAY: &str = "\(.*\)";$/\1/p' "$root/src/services/core_updater.rs")
[ -n "$tag" ] || { echo "The tested Xray version was not found" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

sha256() {
    if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

bundle() { # <release archive> <xray archive> <name>
    [ -f "$archives/$1" ] || { echo "Missing $1" >&2; exit 1; }
    dir="$work/$3"
    mkdir -p "$dir/cores"
    case $1 in
        *.zip) unzip -q "$archives/$1" -d "$dir" ;;
        *) tar -xzf "$archives/$1" -C "$dir" --strip-components=1 ;;
    esac

    url="https://github.com/XTLS/Xray-core/releases/download/$tag/$2"
    curl -fsSL --retry 3 -o "$work/$2" "$url"
    expected=$(curl -fsSL --retry 3 "$url.dgst" | sed -n 's/^SHA2-256= *//p' | tr -d '\r')
    [ -n "$expected" ] && [ "$(sha256 "$work/$2")" = "$expected" ] || {
        echo "Checksum mismatch for $2" >&2
        exit 1
    }
    unzip -q "$work/$2" -d "$work/xray-$3"
    for file in xray xray.exe geoip.dat geosite.dat; do
        [ ! -f "$work/xray-$3/$file" ] || mv "$work/xray-$3/$file" "$dir/cores/"
    done
    cp "$work/xray-$3/LICENSE" "$dir/cores/LICENSE-xray"
    cp "$root/LICENSE" "$root/README.md" "$dir/"
    mkdir "$dir/docs"
    cp -R "$root"/docs/*.md "$root/docs/guides" "$root/docs/reference" "$dir/docs/"
    rm "$dir/docs/index.md" # front page of the website
    [ -f "$dir/cores/geosite.dat" ] && ls "$dir/cores/"xray* >/dev/null

    case $1 in
        *.zip) file="$3.zip"; (cd "$work" && zip -qr "$out/$file" "$3") ;;
        *) file="$3.tar.gz"; tar -czf "$out/$file" -C "$work" "$3" ;;
    esac
    echo "$(sha256 "$out/$file")  $file" >"$out/$file.sha256"
    echo "$file"
}

bundle v2rayr-cli-aarch64-apple-darwin.tar.gz Xray-macos-arm64-v8a.zip v2rayr-offline-macos-arm64
bundle v2rayr-cli-x86_64-apple-darwin.tar.gz Xray-macos-64.zip v2rayr-offline-macos-x64
bundle v2rayr-cli-aarch64-unknown-linux-musl.tar.gz Xray-linux-arm64-v8a.zip v2rayr-offline-linux-arm64
bundle v2rayr-cli-x86_64-unknown-linux-musl.tar.gz Xray-linux-64.zip v2rayr-offline-linux-x64
bundle v2rayr-cli-x86_64-pc-windows-msvc.zip Xray-windows-64.zip v2rayr-offline-windows-x64
