# Alta de un cliente de Foreman

Antes de dar por compatible un adaptador nuevo o actualizado, ejecuta el mismo caso con el modelo del CLI oficial y a través de Foreman. Ambos deben satisfacer el contrato por separado. La redacción y el tiempo pueden variar. Si una capacidad del CLI se pierde al pasar por Foreman, guarda una reproducción en la suite y corrige la adaptación.

## Comprobar la instalación

Desde el repositorio, con los adaptadores instalados y los clientes autenticados en el PC, ejecuta

```sh
cargo test --locked --test adapters --test native_acp
cargo build --release --locked
python3 -B tests/cli_contract.py --live --fh target/release/fh
```

La primera prueba detecta los paquetes de `adapters/package.json` que carecen de entrada en la matriz. Usa clientes simulados para permisos, cancelación, servidores independientes, revocación, datos privados, formularios, historial, modelo, esfuerzo, adjuntos y uso del contexto. No requiere las cuentas de los proveedores.

La prueba con `--live` consume cuota de los proveedores y ejecuta los hooks y las herramientas reales de los perfiles. Usa carpetas temporales, una copia de los adaptadores instalados y un MCP local con datos sintéticos. No abre sesiones de trabajo existentes. Comprueba la versión instalada contra el archivo de bloqueo y comprueba los hooks con `fh doctor --adapters`. Para diagnosticar una parte puedes añadir `--solo pagina`, `--solo preguntas` o `--solo continuidad`. La aceptación requiere la ejecución completa con salida cero.

1. **Página de inventario.** El CLI directo y Foreman reciben el mismo encargo, instrucciones y datos por pareja, en directorios separados. El título del encargo llega con el hook. Un comando local lee un lote, la primera herramienta consulta su código y la segunda recibe el HTML y devuelve un recibo exclusivo de esa ejecución. Se comprueban el catálogo, la continuidad HTTP, el orden y número de llamadas, las marcas del comando, el contenido del HTML y el recibo final. La página se guarda en memoria sin publicarla ni ejecutarla. Se imprime el tiempo de cada recorrido.
2. **Pregunta al usuario.** Se abre el adaptador ACP oficial directamente y a través de Foreman con soporte de formularios. En ambos casos el agente debe pedir una sucursal, ofrecer Norte y Sur y devolver la selección que hizo el cliente de prueba. El modo por lotes de un CLI no reproduce la interfaz interactiva. Los casos de cancelación y rechazo se fuerzan aparte con respuestas deterministas en `tests/cases/questions_fh045.rs`.
3. **Continuidad.** El agente ejecuta un comando, el proceso se cierra de golpe y otro retoma el chat. Se comprueba que la acción muestre el comando y que el agente recuerde su resultado.

## Incorporar otro CLI

Añade la versión y el lanzador a la instalación, registra el cliente en el perfil, su catálogo de modelos, su hook y el arranque nativo. Incluye en `tests/cli_contract.py` su entrada en `CLIENTS`, la ejecución directa, el nombre de su función de preguntas en `QUESTIONS` y su configuración ACP. Si el cliente no ofrece esa función, registra la limitación y prepara una comparación explícita de su alternativa antes de darlo de alta. No suprimas el recorrido directo. Documenta los formatos que admite esa versión y comprueba la misma tarea después de actualizarla.

| Contrato | Referencias para adaptar |
| --- | --- |
| Codex | [Modo no interactivo](https://developers.openai.com/codex/noninteractive/), [MCP](https://developers.openai.com/codex/mcp/), [hooks](https://developers.openai.com/codex/hooks/) y [codex-acp](https://github.com/agentclientprotocol/codex-acp). El hook de Foreman devuelve JSON con `hookSpecificOutput`, `hookEventName` y `additionalContext`. |
| Claude Code | [Ejecución programática](https://code.claude.com/docs/en/headless), [MCP](https://code.claude.com/docs/en/mcp), [hooks](https://code.claude.com/docs/en/hooks) y [claude-agent-acp](https://github.com/agentclientprotocol/claude-agent-acp). Foreman aporta contexto en la salida de texto de `UserPromptSubmit`. |
| ACP | [Inicio de sesión](https://agentclientprotocol.com/protocol/session-setup) y [permisos de herramientas](https://agentclientprotocol.com/protocol/tool-calls). Cada adaptador recibe los servidores en `session/new`. Para preguntas se negocia `clientCapabilities.elicitation.form` y se intercambia `elicitation/create` según la versión instalada de ambos adaptadores. |
| MCP | [Transporte HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports). Si el servidor entrega `Mcp-Session-Id`, las operaciones de ese canal conservan el identificador. |
