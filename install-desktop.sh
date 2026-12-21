#!/usr/bin/env bash
# Instala el cliente de terminal del usuario sin modificar la configuración de Linear.
set -euo pipefail
umask 077
cd -- "$(dirname -- "$0")"
bin="$HOME/.local/bin"
env_dir="$HOME/.local/share/foreman-toad"
desktop="$HOME/.local/share/applications/Foreman.desktop"
icon="$HOME/.local/share/icons/hicolor/256x256/apps/foreman.png"
fail() { printf '%s\n' "$1" >&2; exit 1; }

[[ -x "$bin/fh" ]] || fail 'Instala Foreman con fh setup antes de instalar la interfaz.'
command -v uv >/dev/null || fail 'Instala uv para preparar Toad.'
if [[ -e "$bin/foreman" || -L "$bin/foreman" ]]; then
  [[ $(readlink -- "$bin/foreman") == fh ]] || fail 'Ya existe otro ejecutable llamado foreman.'
fi
for path in "$desktop" "$icon" "$env_dir"; do
  [[ ! -L "$path" ]] || fail "No se reemplazan enlaces en $path"
  [[ ! -e "$path" || -f "$env_dir/.foreman" ]] || fail "Ya existe $path sin marca de Foreman."
done
mkdir -p "$env_dir"
touch "$env_dir/.foreman"
if [[ ! -x "$env_dir/bin/python" ]]; then
  uv venv --python 3.14 --allow-existing "$env_dir"
fi
uv pip install --python "$env_dir/bin/python" 'batrachian-toad==0.6.20'
"$env_dir/bin/toad" acp --help >/dev/null
[[ -L "$bin/foreman" ]] || ln -s fh "$bin/foreman"

if command -v omarchy-tui-install >/dev/null && command -v xdg-terminal-exec >/dev/null; then
  omarchy-tui-install Foreman foreman tile "$PWD/docs/brand/icon.png"
else
  install -Dm644 docs/brand/icon.png "$icon"
  mkdir -p "$(dirname "$desktop")"
  cat >"$desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Foreman
Exec=foreman
Terminal=true
Icon=foreman
Categories=Development;
DESKTOP
fi
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$desktop"; fi
printf 'Foreman instalado. Busca Foreman en Aplicaciones o ejecuta foreman desde tu repositorio.\n'
