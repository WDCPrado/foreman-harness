#!/usr/bin/env bash
# Instala un cliente de terminal del usuario sin modificar la configuración de Linear.
set -euo pipefail
umask 077
cd -- "$(dirname -- "$0")"
bin="$HOME/.local/bin"
fail() { printf '%s\n' "$1" >&2; exit 1; }

[[ -x "$bin/fh" ]] || fail 'Instala Foreman con fh setup antes de instalar la interfaz.'
(( $# == 0 )) || fail 'Uso: ./install-desktop.sh'
name=Foreman
command_line=foreman
icon_name=foreman
env_dir="$HOME/.local/share/foreman-toad"
desktop="$HOME/.local/share/applications/$name.desktop"
icon="$HOME/.local/share/icons/hicolor/256x256/apps/$icon_name.png"
for path in "$desktop" "$icon" "$env_dir"; do
  [[ ! -L "$path" ]] || fail "No se reemplazan enlaces en $path"
  [[ ! -e "$path" || -f "$env_dir/.foreman" ]] || fail "Ya existe $path sin marca de Foreman."
done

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
