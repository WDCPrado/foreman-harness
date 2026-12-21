// Una unidad por carpeta y perfil. Nunca se incluyen claves ni códigos en la unidad.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync, unlinkSync, renameSync } from 'node:fs';
import { basename, join } from 'node:path';
import { homedir } from 'node:os';

function escape(value) {
  if (!value || /[\x00-\x1f\x7f]/.test(value)) throw Error('Ruta de servicio inválida.');
  return value.replaceAll('%', '%%');
}

function quote(value) {
  return '"' + escape(value).replaceAll('\\', '\\\\').replaceAll('"', '\\"') + '"';
}

export function serviceText(name, directory, command) {
  if (!/^fh-opencode-[a-f0-9]{20}$/.test(name) || directory.trim() !== directory || directory.endsWith('\\')) {
    throw Error('Nombre o carpeta del servicio inválido.');
  }
  // El prefijo : desactiva la expansión de variables en ExecStart.
  return `[Unit]
Description=Foreman OpenCode
StartLimitIntervalSec=0

[Service]
Type=exec
WorkingDirectory=${escape(directory)}
Environment=${quote('HOME=' + homedir())}
${process.env.FH_HOME ? 'Environment=' + quote('FH_HOME=' + process.env.FH_HOME) : 'UnsetEnvironment=FH_HOME'}
ExecStart=:${command.map(quote).join(' ')}
RuntimeDirectory=${name}
RuntimeDirectoryMode=0700
UMask=0077
Restart=always
RestartSec=8
TimeoutStopSec=15

[Install]
WantedBy=default.target
`;
}

function systemctl(...args) {
  execFileSync('systemctl', ['--user', ...args], {stdio: ['ignore','ignore','inherit']});
}

export function enableService(folder, name, directory, command) {
  const path = join(folder, name + '.service');
  const contents = serviceText(name, directory, command);
  if (!existsSync(path) || readFileSync(path, 'utf8') !== contents) {
    const temporary = path + '.' + process.pid;
    writeFileSync(temporary, contents, {mode: 0o600, flag: 'wx'});
    renameSync(temporary, path);
  }
  systemctl('enable', '--now', '--quiet', path);
}

export function disableService(folder, name) {
  const path = join(folder, name + '.service');
  if (existsSync(path)) {
    systemctl('disable', '--now', '--quiet', basename(path));
    unlinkSync(path);
  } else {
    // Compatibilidad con el servicio transitorio anterior y con un segundo --stop.
    const load = execFileSync('systemctl', ['--user', 'show', name + '.service', '-p', 'LoadState', '--value']);
    if (load.toString().trim() !== 'not-found') systemctl('stop', name + '.service');
  }
}
