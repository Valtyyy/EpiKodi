#!/usr/bin/env bash
# Builds the share served by compose.yml: 3 levels deep, ~180 small files,
# one 16 MiB file for reads, one name with accents and brackets.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")" && pwd)/fixtures"
rm -rf "$ROOT"
mkdir -p "$ROOT"
for a in Movies Series Music Docs; do
  for b in A B C; do
    for c in 2019 2020 2021; do
      d="$ROOT/$a/$b/$c"
      mkdir -p "$d"
      for i in 1 2 3 4 5; do
        head -c $((RANDOM * 4 + 1000)) /dev/urandom >"$d/file_${i}.bin"
      done
    done
  done
done
mkdir -p "$ROOT/Movies/big"
head -c $((16 * 1024 * 1024)) /dev/urandom >"$ROOT/Movies/big/big16.bin"
mkdir -p "$ROOT/Docs/accents"
echo hello >"$ROOT/Docs/accents/été film (1080p) [x265].txt"
chmod -R a+rX "$ROOT"
echo "fixtures: $(find "$ROOT" -type f | wc -l) files, $(find "$ROOT" -type d | wc -l) dirs"
