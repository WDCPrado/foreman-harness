// Una ventana privada con el conector original y las listas de Foreman.
import { install } from './lists.mjs';
import { BridgeServer } from './node_modules/opencode-acp-client/dist/server.js';

install(BridgeServer, process.argv[process.argv.indexOf('--') + 1]);
// El conector solo arranca si es el programa principal o con esta marca.
process.env.OPENCODE_ACP_CLIENT_RUN = '1';
await import('./node_modules/opencode-acp-client/dist/index.js');
delete process.env.OPENCODE_ACP_CLIENT_RUN;
