// Una ventana privada con el conector original, las listas y los chats de Foreman.
import { homedir } from 'node:os';
import { join } from 'node:path';
import { keepChats } from './chats.mjs';
import { install } from './lists.mjs';
import { projectMessage } from './node_modules/opencode-acp-client/dist/project.js';
import { BridgeServer } from './node_modules/opencode-acp-client/dist/server.js';
import { formatSkillBlock } from './node_modules/opencode-acp-client/dist/skills.js';

// El conector asocia cada chat a la orden exacta del agente. El cliente inicial
// va por el entorno para que un cambio de modelo no oculte los chats anteriores.
const terminal = process.argv.indexOf('--terminal');
if (terminal > 0 && process.argv[terminal + 1]?.startsWith('--') === false) {
  [process.env.FH_ACP_CLIENT] = process.argv.splice(terminal + 1, 1);
}
install(BridgeServer, process.argv[process.argv.indexOf('--') + 1], formatSkillBlock);
try {
  keepChats(BridgeServer, projectMessage, join(homedir(), '.local/state/foreman-opencode/ventanas'));
} catch (error) {
  // La ventana sirve igual. Solo no se podrá volver a sus chats.
  console.error(error.message);
}
// El conector solo arranca si es el programa principal o con esta marca.
process.env.OPENCODE_ACP_CLIENT_RUN = '1';
await import('./node_modules/opencode-acp-client/dist/index.js');
delete process.env.OPENCODE_ACP_CLIENT_RUN;
