#!/usr/bin/env bash
set -euo pipefail
root="${ML_ROOT:-${HOME}/MemoryLibrary}"
umask 077
mkdir -p "$root"/{sources,normalized,trees,packs,catalog,reports}
chmod 700 "$root" "$root"/{sources,normalized,trees,packs,catalog,reports}
printf 'initialized %s\n' "$root"
