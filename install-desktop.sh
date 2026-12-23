#!/usr/bin/env bash
# Instala un cliente de terminal del usuario sin modificar la configuración de Linear.
set -euo pipefail
umask 077
cd -- "$(dirname -- "$0")"
bin="$HOME/.local/bin"
fail() { printf '%s\n' "$1" >&2; exit 1; }

[[ -x "$bin/fh" ]] || fail 'Instala Foreman con fh setup antes de instalar la interfaz.'
if (( $# == 0 )); then
  name=Foreman
  command_line=foreman
  icon_name=foreman
  env_dir="$HOME/.local/share/foreman-toad"
elif [[ $# == 1 && $1 == --opencode ]]; then
  name='Foreman OpenCode'
  command_line='fh tui --opencode'
  icon_name=foreman-opencode
  env_dir="$HOME/.local/share/foreman-opencode"
else
  fail 'Uso: ./install-desktop.sh [--opencode]'
fi
desktop="$HOME/.local/share/applications/$name.desktop"
icon="$HOME/.local/share/icons/hicolor/256x256/apps/$icon_name.png"
for path in "$desktop" "$icon" "$env_dir"; do
  [[ ! -L "$path" ]] || fail "No se reemplazan enlaces en $path"
  [[ ! -e "$path" || -f "$env_dir/.foreman" ]] || fail "Ya existe $path sin marca de Foreman."
done

if (( $# )); then
  [[ "$(uname -sm)" == 'Linux x86_64' ]] || fail 'La instalación privada de OpenCode requiere Linux x86_64.'
  command -v npm >/dev/null || fail 'Instala npm para preparar OpenCode.'
  if [[ ! -d "$env_dir" ]]; then
    mkdir -p "$HOME/.local/share"
    stage="$(mktemp -d "$HOME/.local/share/.foreman-opencode.XXXXXXXX")"
    trap 'rm -rf -- "$stage"' EXIT
    cp adapters/opencode/package{,-lock}.json "$stage/"
    npm ci --prefix "$stage" --ignore-scripts --no-audit --no-fund
    [[ -x "$stage/node_modules/.bin/oc-acp-client" ]] || fail 'Falta el cliente ACP.'
    "$stage/node_modules/@opencode/cli-linux-x64/bin/opencode" --version
    touch "$stage/.foreman"
    mv -T --no-clobber -- "$stage" "$env_dir"
    [[ ! -d "$stage" ]] || fail 'Otra instalación creó el destino.'
    trap - EXIT
  fi
  cmp -s adapters/opencode/package-lock.json "$env_dir/package-lock.json" &&
    [[ -x "$env_dir/node_modules/.bin/oc-acp-client" &&
       -x "$env_dir/node_modules/@opencode/cli-linux-x64/bin/opencode" ]] ||
    fail 'Mueve la instalación anterior de foreman-opencode antes de reinstalar.'
  install -m 600 adapters/opencode/{device,history,service,projects,mobile,shared,lists,chats,standalone}.mjs "$env_dir/"
else
  command -v uv >/dev/null || fail 'Instala uv para preparar Toad.'
  if [[ -e "$bin/foreman" || -L "$bin/foreman" ]]; then
    [[ $(readlink -- "$bin/foreman") == fh ]] || fail 'Ya existe otro ejecutable llamado foreman.'
  fi
  mkdir -p "$env_dir"
  touch "$env_dir/.foreman"
  if [[ ! -x "$env_dir/bin/python" ]]; then
    uv venv --python 3.14 --allow-existing "$env_dir"
  fi
  uv pip install --python "$env_dir/bin/python" 'batrachian-toad==0.6.20'
  "$env_dir/bin/toad" acp --help >/dev/null
  [[ -L "$bin/foreman" ]] || ln -s fh "$bin/foreman"
fi

if command -v omarchy-tui-install >/dev/null && command -v xdg-terminal-exec >/dev/null; then
  omarchy-tui-install "$name" "$command_line" tile "$PWD/docs/brand/icon.png"
  if command -v desktop-file-edit >/dev/null; then
    desktop-file-edit --set-key=Comment --set-value="Abrir el chat de Foreman en la terminal" "$desktop"
  fi
else
  install -Dm644 docs/brand/icon.png "$icon"
  mkdir -p "$(dirname "$desktop")"
  cat >"$desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=$name
Exec=$command_line
Terminal=true
Icon=$icon_name
Categories=Development;
DESKTOP
fi
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$desktop"; fi
printf 'Busca %s en Aplicaciones o ejecuta %s desde tu repositorio.\n' "$name" "$command_line"
