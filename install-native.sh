#!/usr/bin/env bash
# Instala únicamente los adaptadores. Las cuentas siguen en sus CLI.
set -euo pipefail
umask 077
data="${FH_HOME:-${XDG_DATA_HOME:-$HOME/.local/share}/foreman-harness}"
fail() { printf '%s\n' "$1" >&2; exit 1; }
[[ "$data" == /* && -d "$data" && -f "$data/profile.json" && -O "$data" &&
   "$(realpath -- "$data")" == "$data" && "$(stat -c %a -- "$data")" == 700 ]] ||
  fail 'Primero ejecuta fh setup en una carpeta privada sin enlaces.'
command -v npm >/dev/null || fail 'Falta npm.'
for runtime in /usr/bin/{bwrap,node,socat}; do
  [[ -x "$runtime" ]] || fail "Falta $runtime."
done
cd -- "$(dirname -- "$0")"
if [[ -e "$data/native" || -L "$data/native" ]]; then
  if [[ ! -L "$data/native" && -f "$data/native/.foreman" ]] &&
    cmp -s adapters/package-lock.json "$data/native/package-lock.json" &&
    [[ -x "$data/native/bin/codex-acp" && -x "$data/native/bin/claude-agent-acp" ]]; then
    printf 'Los adaptadores ya están instalados.\n'
    exit 0
  fi
  fail 'Ya existe native. Muévelo a otra carpeta antes de reinstalar.'
fi
stage="$(mktemp -d "$data/.adapters.XXXXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
cp adapters/package{,-lock}.json "$stage/"
npm ci --prefix "$stage" --ignore-scripts --omit=optional --no-audit --no-fund
mkdir "$stage/bin"
for adapter in codex-acp claude-agent-acp; do
  entry="node_modules/@agentclientprotocol/$adapter/dist/index.js"
  [[ -f "$stage/$entry" ]] || fail "Falta $entry."
  printf '#!/bin/sh\nexec /usr/bin/node "$(dirname "$0")/../%s" "$@"\n' "$entry" > "$stage/bin/$adapter"
  chmod 755 "$stage/bin/$adapter"
done
touch "$stage/.foreman"
mv -T --no-clobber -- "$stage" "$data/native"
[[ ! -d "$stage" ]] || fail 'Otra instalación creó native.'
trap - EXIT
printf 'Adaptadores instalados. Abre un chat nuevo y comprueba /status.\n'
