#!/usr/bin/env bash
set -euo pipefail

count=${1:?usage: generate.sh COUNT [DIR] [PREFIX]}
dir=${2:-}
prefix=${3:-entry}

if [ -n "$dir" ]; then
  mkdir -p "$dir"
fi

i=0
while [ "$i" -lt "$count" ]; do
  name=$(printf '%s%08d' "$prefix" "$i")
  if [ -n "$dir" ]; then
    : > "$dir/$name"
  else
    printf '%s\n' "$name"
  fi
  i=$((i + 1))
done
