#!/bin/sh
# Verify a release directory against its SHA256SUMS.txt.
# Usage: verify-release.sh <release-dir> [SHA256SUMS.txt name]
# Checks every listed file exists and hashes match, and warns about
# files present but not listed. Read-only.
set -u

dir=${1:-}
if [ -z "$dir" ] || [ ! -d "$dir" ]; then
  echo "usage: verify-release.sh <release-dir> [sums-file]" >&2
  exit 2
fi
sums_name=${2:-SHA256SUMS.txt}
sums="$dir/$sums_name"
if [ ! -f "$sums" ]; then
  echo "verify-release: $sums not found" >&2
  exit 2
fi

if command -v sha256sum >/dev/null 2>&1; then
  hash_cmd="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
  hash_cmd="shasum -a 256"
else
  echo "verify-release: neither sha256sum nor shasum found" >&2
  exit 2
fi

fail=0
listed=""
while read -r expected name _rest; do
  case "$expected" in ''|'#'*) continue ;; esac
  name=$(printf '%s' "$name" | sed 's/^\*//')
  listed="$listed $name"
  if [ ! -f "$dir/$name" ]; then
    echo "MISSING  $name"
    fail=1
    continue
  fi
  actual=$($hash_cmd "$dir/$name" | awk '{print $1}')
  if [ "$actual" = "$expected" ]; then
    echo "OK       $name"
  else
    echo "MISMATCH $name (expected $expected, got $actual)"
    fail=1
  fi
done < "$sums"

for path in "$dir"/*; do
  [ -f "$path" ] || continue
  base=$(basename "$path")
  [ "$base" = "$sums_name" ] && continue
  case " $listed " in
    *" $base "*) ;;
    *) echo "UNLISTED $base (present but not in $sums_name)"; fail=1 ;;
  esac
done

if [ "$fail" -ne 0 ]; then
  echo "verify-release: FAILED for $dir" >&2
  exit 1
fi
echo "verify-release: all listed assets match $sums_name in $dir"
