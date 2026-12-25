#!/bin/bash
# Install Launchkit from the newest GitHub release:
#   curl -fsSL https://raw.githubusercontent.com/afif1400/launchkit/master/install.sh | bash
# Options (after `bash -s --`):
#   --version TAG    install this release tag instead of the newest one
#   --prefix DIR     install under DIR (default: ~/.local)
#   --no-modify-path leave shell profiles alone
#   --uninstall      remove Launchkit from the prefix
set -euo pipefail

REPO=afif1400/launchkit
prefix=$HOME/.local
tag=
action=install
modify_path=true

say() { printf 'launchkit: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

fetch() {
    curl -fsSL --retry 3 -o "$work/$1" "https://github.com/$REPO/releases/download/$tag/$1" < /dev/null \
        || die "could not download $1 from $tag"
}

verify_sha256() {
    expected=$(awk -v f="$1" '$2 == f { print $1 }' "$work/SHA256SUMS")
    [ -n "$expected" ] || die "$1 not listed in SHA256SUMS"
    if command -v shasum > /dev/null 2>&1; then
        actual=$(shasum -a 256 "$work/$1" | awk '{ print $1 }')
    elif command -v sha256sum > /dev/null 2>&1; then
        actual=$(sha256sum "$work/$1" | awk '{ print $1 }')
    else
        die "need shasum or sha256sum to verify download checksum"
    fi
    [ "$actual" = "$expected" ] || die "checksum mismatch for $1 in $tag"
}

detect_asset() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os" in
        Darwin) os_part=darwin ;;
        Linux) os_part=linux ;;
        *) die "unsupported OS: $os (build from source with cargo build --release)" ;;
    esac
    case "$arch" in
        arm64 | aarch64) arch_part=arm64 ;;
        x86_64 | amd64) arch_part=x86_64 ;;
        *) die "unsupported architecture: $arch (build from source with cargo build --release)" ;;
    esac
    printf 'launchkit-%s-%s.tar.gz' "$os_part" "$arch_part"
}

latest_tag() {
    body=$(curl -fsSL "https://api.github.com/repos/$REPO/releases?per_page=20" < /dev/null)
    if command -v python3 > /dev/null 2>&1; then
        printf '%s' "$body" | python3 -c 'import json, sys; print(next((r["tag_name"] for r in json.load(sys.stdin) if not r.get("draft")), ""))'
    else
        printf '%s\n' "$body" | grep -m1 -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' | sed 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/'
    fi
}

# Wrapped in a function so a download cut short by the pipe runs nothing.
main() {
    while [ $# -gt 0 ]; do
        case $1 in
            --version) tag=${2:?--version needs a tag}; shift 2 ;;
            --prefix) prefix=${2:?--prefix needs a directory}; shift 2 ;;
            --no-modify-path) modify_path=false; shift ;;
            --uninstall) action=uninstall; shift ;;
            *) die "unknown option: $1" ;;
        esac
    done

    prefix=${prefix/#\~/$HOME}
    bin=$prefix/bin

    if [ "$action" = uninstall ]; then
        if [ -f "$bin/launchkit" ]; then
            rm -f "$bin/launchkit"
            say "removed $bin/launchkit"
        else
            say "not installed at $bin/launchkit"
        fi
        exit 0
    fi

    asset=$(detect_asset)
    if [ -z "$tag" ]; then
        tag=$(latest_tag)
    fi
    [ -n "$tag" ] || die "no published release found in $REPO"

    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT

    say "downloading $tag ($asset)"
    fetch SHA256SUMS
    fetch "$asset"
    verify_sha256 "$asset"

    mkdir -p "$bin"
    tar -xzf "$work/$asset" -C "$work" launchkit
    install -m 0755 "$work/launchkit" "$bin/launchkit"

    case ":$PATH:" in
        *":$bin:"*) ;;
        *)
            line="export PATH=\"$bin:\$PATH\""
            case ${SHELL##*/} in
                zsh) profile=$HOME/.zshrc ;;
                bash)
                    if [ -f "$HOME/.bashrc" ]; then
                        profile=$HOME/.bashrc
                    else
                        profile=$HOME/.bash_profile
                    fi
                    ;;
                *) profile= ;;
            esac
            if $modify_path && [ -n "$profile" ]; then
                grep -qxF "$line" "$profile" 2> /dev/null || {
                    printf '\n%s\n' "$line" >> "$profile"
                    say "added $bin to PATH in $profile"
                }
                say "open a new terminal or run: $line"
            else
                say "add $bin to PATH: $line"
            fi
            ;;
    esac

    say "installed $("$bin/launchkit" --version) to $bin/launchkit"
    say "next: cd your-app && launchkit init --yes && launchkit review ."
}

main "$@"
