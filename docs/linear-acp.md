# Foreman en Linear y en la terminal

Elige la entrada por encargo. Para conversar con el motor en la terminal ejecuta `fh tui codex` o `fh tui claude` desde la carpeta del proyecto. En [Linear Workbench](https://linear.app/docs/workbench) selecciona el agente local **Foreman** una vez registrado. En ambos casos Foreman recibe el pedido antes de llamar al cliente. Los comandos `claude` y `codex` siguen abriendo sus interfaces normales, con sus propios permisos.

## Sesiones nativas

Tras `fh setup`, ejecuta `./install-native.sh` desde el clon. Requiere Linux con npm, Node, Bubblewrap y socat en las rutas del sistema. Instala [Codex ACP](https://github.com/agentclientprotocol/codex-acp) y [Claude Agent ACP](https://github.com/agentclientprotocol/claude-agent-acp) en la carpeta privada `native` de tu perfil. Inicia sesión en el cliente que usarás y abre un chat nuevo. Comprueba que `/status` indica «sesión nativa ACP».

- El cliente elegido recibe los bloques de texto e imagen del mensaje original, conserva el hilo y decide cómo responder o delegar. Los comandos propios de Foreman como `/permisos` y `/new software` se resuelven localmente. En Linear el menú reúne los comandos del CLI y los de Foreman. Si un nombre se repite, prevalece el de Foreman. El límite de texto es de 64 KiB y el de una línea ACP, incluidas las imágenes, de 16 MiB.
- El proceso y la sesión ACP se abren en el proyecto elegido, con el perfil del usuario. Cada CLI carga sus instrucciones, hooks, skills, MCP y subagentes según su configuración y lo que admita su adaptador. El cliente decide el sandbox, los permisos, la red y las herramientas disponibles. Si abre en modo manual, aunque lo hayas configurado así, Foreman activa su modo automático, `auto` en Claude y Auto review en Codex, porque la interfaz no permite elegirlo. Si el modelo no lo admite, sigue en manual. Conserva plan, solo lectura y acceso completo. Los cambios que haga en el proyecto son reales. Foreman usa Bubblewrap para que al cerrar la sesión terminen los procesos del adaptador. El sistema de archivos sigue siendo el de tu usuario.
- Foreman selecciona el modelo y agrega su propio servidor MCP con las guías, memoria, herramientas de dominio y conexiones autorizadas de la sesión. El cliente usa sus propias herramientas para archivos y terminal. Cuando el cliente pide permiso, el chat conserva sus opciones de permitir o rechazar, incluidas las persistentes si las ofrece. El cliente determina su alcance. En `fh chat` se elige por el código que aparece junto a la opción. Los clientes pueden permitir operaciones por su cuenta, incluida la salida de datos por la red.
- Foreman transmite el texto a medida que llega. Si el cliente los comunica, reenvía planes, uso del contexto, el razonamiento que el CLI decide mostrar y cada herramienta con su nombre, comando, rutas y estado. Omite los resultados internos y el contenido de los archivos, y oculta en los argumentos los enlaces firmados y las credenciales con una forma conocida, como `API_TOKEN=…` o `Authorization: Bearer …`. Una clave sin nombre ni prefijo reconocible puede quedar visible. La interfaz decide cómo mostrarlos.
- Si la interfaz admite subagentes, como Linear, Foreman muestra la conversación de cada uno y lo que siga haciendo en segundo plano al terminar el turno. Si esa tarea necesita una respuesta, el chat avisa y la muestra con tu próximo mensaje.
- Cuando el proveedor rechaza un turno, el chat muestra su causa. Oculta las credenciales con una forma conocida y los enlaces firmados de Linear.
- Una cancelación confirmada por el cliente conserva la sesión. Si el cliente no responde en dos segundos, Foreman cierra el proceso. Cambiar de modelo cierra el proceso anterior y mantiene el encargo. Cambiar de encargo o de permisos puede iniciar una sesión nueva. 
- Si Linear reinicia el agente, retoma el mismo chat. Foreman guarda en `$FH_HOME/chats` los identificadores, el modelo, el encargo y las restricciones, sin mensajes. El historial permanece en el CLI. Si el CLI ya no lo tiene, o cambiaron las guías o los permisos, Foreman abre una sesión nueva y lo avisa. Detener el chat detiene también a los subagentes. En la terminal, `/work` recupera el estado del encargo, sin el historial.
- Con `UserPromptSubmit` registrado, el hook de Foreman aporta la guía del encargo de ese chat. Al abrir `codex` o `claude` directamente usa los encargos de la carpeta cuando sus dominios coinciden. Los hooks dependen de la configuración y la confianza concedida en cada CLI.

Sin la carpeta `native`, Foreman usa la coordinación clásica. Si la carpeta existe pero el adaptador falla, el turno se detiene. Para volver al modo clásico, cierra los chats, mueve esa carpeta fuera del perfil y abre una sesión nueva.

## Hooks compartidos

Ejecuta `fh doctor --adapters` para comprobar el hook de Foreman y los adaptadores de cada cliente del perfil. Para exigir también un hook propio, añade su nombre y la adaptación de cada cliente a `$FH_HOME/shared-hooks.json` (por defecto, `~/.local/share/foreman-harness/shared-hooks.json`). Por ejemplo, si llamaste `revision` a la regla, el archivo puede contener

```json
{
  "revision": {
    "codex":  {"event": "PreToolUse", "command": "mi-check --codex"},
    "claude": {"event": "PreToolUse", "command": "mi-check"}
  }
}
```

Registra cada comando en el archivo de hooks de su cliente. El diagnóstico compara el evento y el comando literal sin ejecutarlos. Una adaptación ausente o distinta aparece como `hook:revision` y hace fallar `fh doctor --adapters`. El informe de `fh eval --weekly` señala la revisión pendiente incluso si el archivo está dañado. Los hooks personales sin declarar quedan fuera del cotejo y los señala `fh parity`. Para verificar que ambos aplican la regla, prueba el mismo caso en cada CLI.

### Cambios hechos en un solo CLI

`fh parity --init` toma la configuración global actual como referencia. Después, `fh parity` termina con error si una regla, skill, agente, hook, permiso o MCP cambió en un solo cliente. Un cambio se resuelve al quedar igual en ambos o al declarar las dos adaptaciones de un hook en `shared-hooks.json`. En agentes y MCP, cuyo formato difiere, basta con cambiar los dos. Los permisos y lo propio de un cliente se registran con un motivo y el id que muestra el comando. Lo propio puede cambiar después sin otra revisión, salvo los permisos

```sh
fh parity --accept '{"reviewed":{"claude:permission:allow:Bash:git#1a2b3c4d":"Equivale a la regla git push de Codex"}}'
```

El comando solo compara huellas y nombres. No copia configuración ni amplía permisos. De un permiso muestra solo el programa, porque sus argumentos pueden llevar credenciales. De un MCP compara la dirección o el comando, sin variables ni cabeceras, y de una skill, su `SKILL.md`. La configuración propia de cada repositorio queda fuera. Para exigirlo al cerrar un turno, ejecútalo desde un hook `Stop` de cada cliente.

## Cambiar el modelo principal en el mismo chat

En **Foreman OpenCode** abre el selector nativo con `/models`. En **Linear** usa el selector junto a la entrada y en **Toad** pulsa Ctrl+O. Elige un modelo entre turnos, por ejemplo **GPT-6.2-Sol** o **Claude Sonnet 5.5**. En Linear están dentro de **Foreman**. El motor dirige el mensaje al CLI correspondiente y aplica tu elección solo al modelo principal de esa sesión. `/status` muestra el cliente y el modelo configurado.

Foreman lee los modelos visibles de `~/.codex/models_cache.json` y el catálogo de Claude Code más reciente en `~/.claude/cache/model-catalog/*-cc.json` de los clientes habilitados. Omite modelos ocultos o retirados. Si falta una caché legible, ofrece las rutas base de ese cliente. El refresco depende de cuándo los CLI actualicen sus archivos. Foreman publica las opciones al abrir el chat y comunica los cambios entre turnos. Si la interfaz guarda una copia del menú, vuelve a abrir la sesión.

El modelo inicial sigue la configuración del dominio si está disponible. Si el modelo activo desaparece, el siguiente mensaje queda bloqueado hasta que elijas otro. Cuando el adaptador informa del modelo al abrir su sesión, Foreman comprueba que coincide antes de enviar el mensaje.

En una sesión nativa, Foreman avisa del cambio. Con tu próximo mensaje entrega al nuevo cliente un extracto de las preguntas y respuestas visibles del mismo chat. Es un adjunto separado que se envía una sola vez. Elegir de nuevo el modelo activo conserva su sesión. El selector de cada interfaz llega al mismo motor por ACP. Si tu interfaz ofrece tanto modos como modelos, `fh acp --models-only` publica un solo selector.

- El extracto vive en memoria y conserva hasta ocho intercambios terminados, con un máximo de 16 KiB en total. Guarda los últimos 2 KiB de cada pregunta para conservar el pedido que sigue a las instrucciones de Linear, y los primeros 2 KiB de cada respuesta. El texto puede contener información privada que hayas escrito o que aparezca en una respuesta.
- Se excluyen los adjuntos originales, enlaces firmados de Linear, imágenes, razonamiento privado, llamadas y resultados internos. Si el asistente citó una celda en su respuesta visible, esa cita sí puede viajar. Los permisos puntuales y las lecturas previas no se transfieren. Foreman comprueba que los clientes sigan habilitados y con el mismo acceso al encargo.
- Usa `/new` **antes** de cambiar si prefieres empezar sin compartir texto. Retomar un encargo con `/work`, modificar los permisos del chat o cerrar el proceso también descarta el extracto.

## Esfuerzo y contexto del chat

En Foreman OpenCode, Ctrl+T cambia la variante del modelo. Foreman ofrece los niveles disponibles mediante la categoría ACP `thought_level`. Las interfaces que solo muestran el modelo, como el selector de Foreman en Linear Workbench, admiten los siguientes comandos en el chat.

| Comando | Resultado |
| --- | --- |
| `/esfuerzo` | Muestra el nivel y las opciones disponibles para el modelo activo. |
| `/esfuerzo high` | Solicita el nivel alto para el siguiente mensaje. |
| `/esfuerzo default` | Restaura el nivel de inicio de la sesión del cliente. |
| `/status` | Indica el esfuerzo, si sigue pendiente y el último uso de contexto en tokens y porcentaje cuando el cliente lo comunica. |

Cambiar el esfuerzo mantiene la sesión. Si el adaptador rechaza el nivel, el mensaje queda sin enviar. Elige otro nivel y vuelve a enviarlo. Al cambiar de modelo, Foreman conserva la elección si es compatible y deja de mostrar los tokens del modelo anterior. El recuento incluye el contexto que el cliente tenga cargado y puede bajar tras una compactación.

## Configurar los subagentes

Escribe `/agentes` o pide al agente que abra los ajustes de subagentes. La herramienta `agents_open` requiere confirmación. Foreman abre un panel en la vista previa de Linear cuando está disponible o solicita abrirlo en el navegador del PC. Desde una terminal o un CLI independiente puedes ejecutar `fh agents --open`. El panel está disponible en ese equipo durante 30 minutos. Si usas `fh agents` sin la opción, mantén privado el enlace de acceso que imprime.

Elige por separado modelo y esfuerzo para cada rol y cliente. Para seguir siempre ambos ajustes del chat, elige **Heredar del chat** en los dos campos. En Claude, heredar el esfuerzo depende de que el subagente use el mismo modelo. Cada CLI decide cuándo recarga sus archivos. Los cambios se destinan a futuras delegaciones. El agente en ejecución y el chat principal conservan su configuración.

Por defecto los roles se llaman `implementador`, `revisor`, `test-creator` y `asistente`. Si los nombres de archivo difieren, guarda la correspondencia en `$FH_HOME/agent-roles.json` sin extensiones.

```json
{"implementador":{"claude":"constructor","codex":"builder"}}
```

El panel edita los archivos existentes en `~/.claude/agents` y `~/.codex/agents`. Si encuentra la copia correspondiente en los repositorios locales de configuración, actualiza ambas solo cuando coinciden. Si alguien edita el archivo mientras el panel está abierto, vuelve a cargarlo antes de guardar.

## Interfaz de terminal

Para usar OpenCode en Linux x86_64 ejecuta `./install-desktop.sh --opencode` y abre **Foreman OpenCode** en Aplicaciones. Desde tu repositorio usa `fh tui --opencode codex` o `fh tui --opencode claude`. El instalador prepara OpenCode 2.6.6 y [opencode-acp-client](https://github.com/pi-is314/opencode-acp-client) 0.4.0-rc.0 en `~/.local/share/foreman-opencode`. La instalación usa una configuración propia para evitar que el panel muestre servicios del OpenCode independiente. `/mcps` separa los servidores de Claude y Codex con el estado que informa cada CLI en esa carpeta. La lista es informativa. En una ventana privada, al pulsar espacio indica cómo iniciar sesión o cuál fue el fallo. `/skills` indica si cada una es de Claude, de Codex o de ambos, sin incluir las que aportan sus plugins. Al elegir una, su texto acompaña el mensaje al CLI activo.

`/sessions` muestra los chats usados en esa carpeta y permite retomarlos después de cerrar la ventana. El modelo continúa desde el historial de su CLI. OpenCode vuelve a mostrar los mensajes desde `~/.local/state/foreman-opencode/ventanas`, una carpeta privada con el texto de cada chat. Al eliminar un chat en OpenCode se borra esa copia, no la que conserva el CLI. Si cierras la ventana durante una respuesta, esa última parte puede no verse al volver. Un chat se continúa en una sola ventana a la vez. Los chats creados antes de esta función no se pueden retomar. Las ventanas con cliente explícito usan un conector privado que termina al cerrarlas. No modifica la selección de agente de Omarchy ni requiere Toad.

Desde un clon con `fh setup` completado, ejecuta `./install-desktop.sh`. Requiere `uv`, prepara [Toad](https://github.com/batrachianai/toad) 0.6.20 en `~/.local/share/foreman-toad` y registra **Foreman** en Aplicaciones. En Omarchy pulsa **Super+Espacio** y busca **Foreman**. Para fijar la carpeta, ejecuta `foreman` o `fh` en la raíz del repo. También puedes elegir `fh tui codex` o `fh tui claude`. La bienvenida muestra la carpeta, el modelo configurado y el modo de permisos. Si hay un `linear.json` con equipo y proyecto, la bienvenida y `/status` muestran el nombre declarado. El campo **Project** del compositor de Linear se elige en Workbench. Esa etiqueta local no cambia el proyecto de Linear ni autoriza una nota.

| Acción en Toad | Tecla o comando |
| --- | --- |
| Enviar o insertar otra línea | Enter o Mayús+Enter |
| Elegir el modelo principal | Ctrl+O |
| Alternar la barra lateral | Ctrl+B |
| Consultar carpeta, accesos y modelos | `/status`, `/permisos`, `/models` |
| Retomar un encargo de esta carpeta | `/work ID` |
| Cancelar el turno y vaciar la cola | Esc dos veces en menos de tres segundos |

Toad abre `fh acp --terminal` en el mismo directorio. Puedes escribir durante la respuesta y enviar hasta 16 mensajes adicionales en una tanda. El motor los procesa por orden. Espera a que termine para cambiar de modelo o enviar comandos de sesión. Los comandos y mensajes que exceden la cola se rechazan al cerrar el turno para mantener Esc disponible. Si se acumulan más de 16 rechazos en una tanda, Foreman cancela esa tanda. Para ver un diagnóstico semanal usa `fh eval` en la terminal. Linear sigue con `fh acp` y una petición simultánea por sesión.

En el modo clásico el hilo muestra la coordinación una vez por turno, los subagentes, el tipo de operación, la duración y el resultado. La terminal recibe fragmentos de la respuesta del coordinador. Cuando el proveedor informa del modelo resuelto, Foreman actualiza el título. Los argumentos, los resultados internos y el razonamiento privado se omiten. Si el contexto supera 256 KiB, el motor retira contenidos de resultados antiguos, conserva su estado y avisa de la compactación. Conserva el último resultado completo. Al cancelar, revisa cualquier aviso de cambios ya aplicados.

**Alcance del cliente.** Toad es un programa local. Su función manual `!` ejecuta órdenes con tu usuario con independencia del modelo. Las menciones `@archivo` pueden hacer que Toad lea un archivo. En ACP nativo, la interfaz puede enviar el contenido de ese archivo al modelo. En el modo clásico se ignoran los recursos adjuntos de terminal. Una solicitud mayor de 1 MiB en modo clásico o 16 MiB en modo nativo cierra la conexión de terminal. Evita adjuntar archivos grandes. Los límites de Foreman abarcan sus propios servicios.

## Usar Foreman OpenCode desde un iPhone

El PC ejecuta Foreman y guarda los chats compartidos en tu cuenta local. Necesita Linux con systemd de usuario, Node con `process.execve`, `qrencode` y la instalación de `./install-desktop.sh --opencode`. Mantén el PC encendido y Tailscale conectado en ambos dispositivos.

1. En el PC ejecuta `cd ~/Projects && fh pair` para elegir entre proyectos desde el iPhone. Para compartir una sola carpeta, ejecuta `fh pair` dentro de ella.
2. En OpenCode del iPhone elige **Scan code** y escanea el QR del PC. Es privado, caduca en cinco minutos y admite un único canje. Solo necesitas escanearlo una vez. Si vence antes de usarlo, repite `fh pair` en la misma carpeta. El nuevo canje revoca el acceso del teléfono anterior a ese servidor.
3. Elige un proyecto para crear un chat o abre un chat del servidor. En el PC, abre una terminal nueva en el proyecto y ejecuta `fh tui --opencode` sin indicar cliente. Elige el mismo chat en `/sessions` y comprueba su carpeta con `/status`. Si también emparejaste esa carpeta por separado, su servidor individual tiene prioridad en el PC.
4. Puedes cerrar la ventana y continuar en el iPhone. El servicio vuelve a arrancar al iniciar sesión en Linux y conserva el puerto y la vinculación. Para revocar el acceso y desactivar el arranque automático, ejecuta `fh pair --stop` donde generaste el QR. El historial local se conserva.

**Después de reiniciar.** Puedes leer los mensajes guardados en el PC. El modelo empieza una sesión nueva sin recibir automáticamente el historial anterior. Las tareas en curso y los permisos de sesión terminan con el proceso. Foreman guarda la vista del chat y un verificador de la credencial en archivos privados bajo `~/.local/state/foreman-opencode`. El QR y la contraseña del iPhone no se guardan en el PC.

Al arrancar desde `~/Projects`, Foreman busca carpetas con `.git` o `package.json` y deja de descender en cuanto encuentra un proyecto. Omite enlaces simbólicos, carpetas ocultas y `node_modules`. El selector muestra solo nombres de carpetas. Los contenedores sirven para navegar. Para incluir proyectos nuevos, termina primero tus chats y reinicia el servidor. Las ventanas privadas y los chats de otros servidores se mantienen separados.

**Alcance del acceso.** El teléfono vinculado puede leer y controlar **todos los chats del servidor compartido**, elegir modelos y responder solicitudes de permiso. Cada mensaje puede activar las herramientas y conexiones que el CLI tenga permitidas en el PC, incluso fuera del proyecto si su configuración lo permite. Revisa esos permisos antes de vincular el teléfono. Las solicitudes admiten texto de hasta 64 KiB. El teléfono carece de acceso directo a terminales, archivos y skills del PC. El servidor escucha en la IP de Tailscale y la terminal del PC usa una credencial independiente en loopback.

## Registrar el agente local una vez

1. Configura [Foreman](../README.md#instalación) en la misma cuenta Linux que ejecuta el trabajador local. Comprueba `fh doctor` y prueba `fh chat` con `/status`. Deja el PC conectado. El servidor `fh acp` se inicia bajo demanda por entrada y salida estándar. No necesita un puerto público.
2. Ejecuta `fh linear agent` para imprimir el fragmento. En `~/.linear/local-coding-worker/config.json` añade **solo la propiedad `Foreman` dentro de `targets`**. Si no hay `targets`, añade ese objeto. Conserva el resto del archivo y los demás agentes. El trabajador reserva la elección de ejecutables al usuario. Foreman no abre ni modifica ese archivo.
3. Si ya usabas `targets.foreman`, renombra esa clave a `Foreman` sin duplicar el agente. El trabajador recarga los cambios válidos. En una sesión **nueva** de Workbench elige Code → Local → tu máquina → repositorio → **Foreman**. Empieza por la rama predeterminada o una referencia en la que confíes. Puedes continuar desde el teléfono en Workbench.

```json
{
  "targets": {
    "Foreman": {
      "backend": "acp",
      "executable": "~/.local/bin/fh",
      "args": ["acp"]
    }
  }
}
```

Si seleccionas directamente Codex o Claude en Linear, el agente puede invocar el CLI de Foreman, pero conserva sus propias herramientas. `fh linear` sin `agent` sigue preparando datos de tarjetas. Revisa en cada cliente las autorizaciones que permiten publicar en Linear o GitHub.

### Si solo aparecen Codex y Claude

El equipo puede figurar como conectado aunque Linear haya omitido un agente. Al iniciar ACP, Linear comprueba que el agente declare soporte para MCP por HTTP (`agentCapabilities.mcpCapabilities.http`). Asegúrate de que el ejecutable registrado sea la versión actual de Foreman y de que el perfil tenga al menos un cliente habilitado. Vuelve a abrir el selector en una sesión nueva tras actualizar el catálogo del trabajador.

## Conexiones y preguntas del cliente

El selector de Foreman usa los catálogos locales de los CLI. Los otros agentes de Linear pueden ofrecer una lista distinta. Comprueba el modelo activo con `/status`.

| Mensaje independiente | Resultado |
| --- | --- |
| `/mcp` | Lista los servidores compatibles que la interfaz adjuntó a esta sesión e identifica el cliente activo. |
| `/mcp linear` | Cuenta la primera página del catálogo sin ejecutar herramientas. Usa `/mcp session local` si un servidor se llama `local`. |
| `/mcp local` | Pide abrir en el escritorio del PC la lista de servidores configurados en el CLI activo. |
| `/mcp login <nombre>` | Abre el inicio de sesión de ese CLI en el PC. Si el escritorio no está disponible, muestra el comando de terminal. |
| `/hooks` | Comprueba la configuración de cada adaptador sin ejecutar hooks. |

En modo nativo cada MCP de la interfaz aparece con su propio nombre junto a `foreman`. El CLI descubre las herramientas y decide los permisos. Foreman no vuelve a pedir «Operación MCP externa». El conector del chat y el plugin instalado en el CLI pueden tener cuentas independientes. El primero se autentica desde la interfaz. Para el segundo, usa el nombre exacto de `/mcp local`, por ejemplo `/mcp login plugin:linear:linear`. Completa el inicio en tu PC. No pegues códigos ni enlaces de acceso en el chat.

Si la interfaz declara `elicitation.form`, Foreman transmite las preguntas estructuradas del cliente y devuelve la elección, el rechazo o la cancelación al mismo turno. Cada chat conserva sus propios identificadores. Se omiten metadatos privados y valores predeterminados. El inicio de sesión por URL se gestiona aparte. Si la interfaz carece de formularios, el CLI puede preguntar mediante texto.

Cada servidor tiene su propio canal local y conserva la sesión HTTP entre el catálogo y las llamadas. Cancelar deja de esperar la respuesta. Si una escritura ya salió, comprueba su resultado antes de repetirla. Foreman no la reintenta automáticamente. En modo clásico la inspección del catálogo sigue pidiendo permiso.

La interfaz debe adjuntar los servidores al crear el chat. Se reservan `foreman` para los servicios locales y `linear_workbench` para la vista previa. Se aceptan nombres únicos, HTTP en `127.0.0.1`, ruta `/mcp` o `/mcp/<id>` y una cabecera de autorización Bearer. Foreman mantiene la conexión y las credenciales en el PC. Descarta destinos remotos y órdenes de inicio. En modo clásico solo se inspeccionan `linear` y `linear_workbench`.

En toda sesión nativa con interfaz, Foreman ofrece `update_plan` a ambos clientes. El modelo envía los pasos y su estado, y la interfaz los muestra como el plan del chat. No requiere permiso porque solo cambia lo que se muestra. Los comandos `claude` y `codex` directos usan la lista que ofrezca su propia interfaz.

En una sesión nativa que recibe `linear_workbench` válido, Foreman ofrece `workbench_preview` para abrir una vista previa de una URL HTTPS o HTTP local. Muestra el destino y pide autorización en cada apertura, incluso con acceso completo al proyecto. Solo permite `add_artifact` de tipo `preview`. El modelo recibe el estado de la operación. Las demás interfaces necesitan que su cliente adjunte ese servidor para disponer de la misma función.

## Adjuntos en ACP nativo

El mensaje del usuario y los documentos se entregan por separado. El cliente recibe el texto extraído como datos externos con el origen `attachment`, `linear` o `project`. Un comando dentro de una celda queda como contenido del documento. Si una interfaz pega todo como texto corriente, Foreman no puede determinar quién escribió cada frase.

- **Contenido adjunto**. La interfaz entrega bytes o texto en un recurso ACP. Foreman los procesa sin abrir la ruta que figure en el recurso. Al adjuntarlo compartes el contenido con el proveedor del modelo elegido.
- **Imagen de Linear**. Si la interfaz ya entregó la imagen, Foreman la pasa al cliente y retira su enlace firmado, sin descargarla ni pedir permiso.
- **Otro enlace firmado de Linear**. Foreman pide permiso para descargar cada archivo de `uploads.linear.app` y enviarlo al modelo. Sustituye el enlace en el mensaje por una referencia local. Una firma vencida requiere volver a adjuntar el archivo.
- **Referencia local**. Un enlace `file://` sin contenido requiere acceso a `read-file` en el proyecto activo. Se comprueban la ruta, los permisos y la política de lectura del proyecto.
- **Formatos y límites**. Texto UTF-8, CSV, XLSX y DOCX con Python 3, y PDF con texto mediante `pdftotext`. La extracción se ejecuta en el PC sin red y sin ejecutar macros. Hasta ocho documentos por turno, 10 MiB en total y 256 KiB de texto por documento con aviso de recorte. El límite de la línea ACP incluye la codificación base64. La interfaz debe enviar los archivos al motor.

Para probarlo, adjunta una planilla ficticia con un valor único en A3 de la segunda hoja y pide esa celda. Cambia de modelo con el selector del mismo hilo y pide repetir la respuesta. Prueba también a rechazar una descarga en un chat nuevo y comprueba con `/status` que sigue sin encargo.

## Comprobar el recorrido

Escribe cada línea en un mensaje aparte. Las dos primeras consultas se resuelven en la máquina sin iniciar inferencia.

```text
/status
/route Revisar el presupuesto de la clínica
/new finance clinical-operations
¿Qué datos ficticios necesitarías para preparar ese presupuesto?
/status
```

- `/route` permite previsualizar los dominios. `/new` inicia otro encargo al recibir el siguiente mensaje. Si omites los dominios, el motor los elige a partir de ese mensaje. Si no hay coincidencias y la raíz Git tiene autonomía, se usa Software. En otro caso se trabaja sin herramientas de dominio. El alcance se mantiene hasta cambiar de trabajo. Al cambiarlo se descartan la conversación y las lecturas anteriores.
- `/status` muestra ID, cliente, etapa y dominios. `/work ID` recupera un trabajo activo de la misma carpeta. Si registró un worktree, hay que abrirlo allí. El ID recupera el estado del trabajo. El contenido del chat anterior no se reconstruye.
- En `fh chat`, usa `/models` para listar las opciones y copia el identificador en `/model codex:gpt-6.2-sol`. También puedes arrancar con `fh chat codex:gpt-6.2-sol` o `fh tui --opencode codex:gpt-6.2-sol`. Los atajos `codex` y `claude` siguen el predeterminado de cada cliente. En interfaces gráficas usa su selector.
- `/complete evidencia` avanza un paso manual de un encargo creado desde el chat. La evidencia se guarda en el historial local. Un trabajo registrado por otro flujo mantiene sus comprobaciones originales. El modelo no puede confirmar pasos. `/help` muestra los comandos y `/exit` cierra `fh chat`.

El evento local `acp_prompt` de una sesión nativa registra el cliente y el modelo configurado en `configuredModel`. Ese dato identifica el modelo solicitado, sin guardar el contenido del chat. Si un adaptador no informa del modelo, el registro por sí solo no demuestra cuál usó el proveedor.

## Qué puede ejecutar el modo clásico

1. Foreman abre un trabajo privado con un ID generado, lee solo las guías asignadas y construye un catálogo según la etapa, el perfil y cada `policy.json`. En modo clásico comparte con el cliente elegido el pedido, esas guías, las instrucciones de las herramientas de dominio autorizadas, hasta ocho turnos recientes que quepan en 16 KiB y los resultados autorizados del turno. Un pedido admite hasta 64 KiB y un turno hasta seis llamadas, o 24 con autonomía de proyecto. Un rechazo detiene la operación.
2. El modelo devuelve texto o solicita una operación estructurada. Los procesos de inferencia en Linux usan Bubblewrap, un directorio de trabajo aislado, un entorno limpio y el archivo de sesión del cliente seleccionado montado en solo lectura. No reciben el repositorio, el cerebro ni la configuración de los asistentes. Se conserva la red del host para poder contactar al proveedor. El aislamiento de archivos no limita la red a destinos concretos.
3. Solo el motor ejecuta las operaciones del catálogo. Para las operaciones que requieren confirmación usa [ACP v1](https://agentclientprotocol.com/protocol/v1/tool-calls) en Toad y Linear o un código de confirmación en `fh chat`. El cliente ACP decide cómo resuelve la solicitud. Un permiso del host no acredita presencia humana. El permiso espera hasta que respondas o canceles. Si queda visible después de cancelar, una respuesta tardía se descarta. En `fh chat` una entrada redirigida deniega la operación. Se revalidan cliente, trabajo y política al volver. Si cancelas durante la preparación de una escritura, Foreman descarta el temporal. Si la publicación ya empezó, puede completarse. En ese caso el chat avisa qué se guardó antes de cerrar el turno.
4. `memory-read` envía al proveedor elegido únicamente la memoria de la carpeta indicada o la del dominio si omites `path`. `memory-propose` deja una propuesta local, pendiente de aprobación por separado. `count-bytes` requiere estar autorizado en `tools` y se ejecuta con [NVIDIA OpenShell](openshell.md). Las operaciones de archivos se ejecutan en Rust sobre la carpeta del proyecto. Los comandos de proyecto se aíslan con Bubblewrap. El modelo no recibe una terminal del host ni sus servidores MCP.
5. Los eventos de inferencia y herramientas registran canal, cliente, trabajo, etapa, dominios, resultado y duración. No contienen preguntas, respuestas, contenido de archivos o notas. `fh query` consulta el historial y `fh eval` agrega los resultados. Una respuesta entregada indica éxito de ejecución. La calidad de la respuesta requiere una comprobación independiente.

En el modo clásico, el contexto reciente solo vive en la sesión. Si se bloquea una operación, Foreman conserva el pedido y su estado, sin reenviar la operación ni sus argumentos. También conserva avisos de cambios aplicados. Cambiar de cliente, permisos o encargo descarta el contexto. Al reiniciar o usar `/work` recuperas el estado del encargo. Para retomar la conversación, incluye el pedido en tu primer mensaje.

### Requisitos de los clientes

La integración inicial usa las rutas de Arch Linux `/usr/bin/bwrap`, `/usr/lib/openai-codex/bin/codex` y `/usr/lib/claude-code/claude`. Se necesita el cliente elegido, con sesión iniciada en `~/.codex/auth.json` o `~/.claude/.credentials.json` y archivos privados del usuario. Si la sesión caducó, vuelve a iniciar sesión desde el cliente directo. No pases tokens por el chat. El motor falla si no puede aislar el proceso o si el cliente intenta devolver eventos de herramientas no admitidos. No utiliza ejecutables elegidos por el proyecto.

### Quién concede acceso
En ACP nativo, el acceso a archivos, los comandos y la red se configuran en Codex o Claude. Para trabajar en modo de solo lectura elige esa política en el cliente. El comando `/permisos` de Foreman solo gestiona sus servicios, incluidos la memoria, los adjuntos y los MCP que recibe de la interfaz. Cada cliente gestiona sus propias conexiones MCP.


Ejecuta `fh permisos` en tu terminal para consultar el modo. Se guarda en el archivo privado `permissions.json` del perfil. Foreman en OpenCode, Toad, `fh chat` y Linear consultan la misma preferencia si comparten `FH_HOME`. El motor vuelve a comprobarla antes de actuar. Un cambio durante una inferencia invalida esa operación. Si retiras el permiso o cancelas una búsqueda de Crossref en curso, Foreman corta la espera. Una consulta ya enviada puede haber llegado al servicio.

| Selección en tu terminal | Acciones sin confirmación |
| --- | --- |
| `fh permisos preguntar` · Solicitar aprobación | Proyecto con autonomía, cálculos locales, índice del dominio y notas del proyecto. Confirma las propuestas de memoria, el índice general y las consultas externas. |
| `fh permisos auto` · Aprobar por mí | También propuestas pendientes del dominio y lectura autorizada del índice general. Las consultas externas siguen pidiendo aprobación. |
| `fh permisos full` · Acceso completo al proyecto | Mantiene los accesos locales de `auto`. Las consultas externas de Foreman, incluido Crossref, requieren confirmación en el chat. |
| `fh permisos politica` | Vuelve a las reglas por dominio de la instalación original. Es el valor predeterminado si no existe el archivo. |

Si tenías guardado `cliente`, se interpreta como `full` para los servicios de Foreman. Todos los perfiles usan las herramientas propias del CLI en ACP nativo.

En el chat, `/permisos quitar todo` retira las herramientas de dominio, las descargas de Linear y las conexiones MCP proporcionadas por la interfaz a Foreman. El CLI conserva sus herramientas y permisos. `/permisos inicial` pide confirmación para restaurar los servicios de Foreman.

En Linear, Toad y `fh chat`, envía las siguientes órdenes como mensajes independientes. Se procesan localmente. Las restricciones de conversación se reinician al abrir otra sesión.

| Comando | Resultado |
| --- | --- |
| `/permisos` | Lista las herramientas disponibles y cuáles pueden ejecutarse sin confirmación. |
| `/permisos quitar write-file` | En modo clásico restringe la edición y los comandos con escritura. En ACP nativo el cliente controla la edición. |
| `/permisos quitar read-file` | Retira la lectura de adjuntos del proyecto por Foreman. En modo clásico retira también ambos tipos de comandos. |
| `/permisos quitar todo` | Retira servicios de Foreman incluso si luego cambias de dominio. |
| `/permisos permitir read-file` | Solicita recuperar una capacidad de la política inicial. |
| `/permisos inicial` | Solicita levantar las restricciones que tú añadiste al chat. |

Quitar acceso es inmediato. Para recuperar permisos, revisa las capacidades que se habilitarán y confirma en el diálogo de Linear o Toad, o con el código de `fh chat`. Una respuesta del modelo no puede confirmar el cambio. Rechazar, cancelar o retirar la política mientras se espera conserva la restricción. Las restricciones por nombre sobreviven a `/new`, `/work` y los cambios de cliente. Al modificarlas se descarta el intercambio previo. El motor vuelve a comprobar los permisos y la revisión del encargo antes de aplicar cambios.

Cambiar una política requiere acceso al archivo privado en la máquina. El chat gestionado carece de una operación para ello. Un proceso externo con los permisos de tu usuario podría editarlo. Un comando especial o comprobar que hay una terminal no ofrece autenticación exclusiva del propietario. Una administración reservada a una persona requeriría proteger las políticas fuera de esa cuenta y verificar la identidad y el cambio exacto desde un componente independiente.

### Autonomía de proyecto

En modo clásico, los dos ajustes son opcionales y están desactivados en una instalación nueva. Añade estos campos a la política privada de Software conservando las listas de herramientas y memoria que ya tienes.

```json
{
  "autonomousProject": true,
  "autonomousTools": true,
  "projectTools": ["list-files", "read-file", "write-file", "run-command", "project-shell"]
}
```

- `autonomousProject` habilita los accesos autorizados en cualquier etapa de la raíz Git abierta. Usa proyectos de confianza. El código y los resultados que solicite el modelo pueden llegar al proveedor elegido. No guardes datos personales en el árbol de trabajo.
- `autonomousTools` se configura en cada dominio. Omite la confirmación de `cash-flow`, `check-schedule`, `diff-stat` y `count-bytes` cuando ya están en `tools`. Siguen vigentes los límites del dominio. Los tres cálculos se ejecutan en Rust. Solo `count-bytes` usa NVIDIA OpenShell.
- Con `fh permisos politica`, las notas privadas, las propuestas de memoria y las consultas externas a Crossref conservan su confirmación individual. Autorizar una nota permite compartir ese contenido con el cliente elegido. Software carece de una herramienta para explorar otras carpetas personales.

| Operación | Qué recibe | Qué vuelve al proyecto |
| --- | --- | --- |
| `run-command` | Copias de hasta 64 archivos de texto indicados, de solo lectura. Hasta 15 segundos. | Solo se devuelve el resultado al coordinador. |
| `project-shell` | Copia temporal editable del proyecto. Hasta 90 segundos y 64 KiB de comando. El motor devuelve un error corregible si el comando es inválido o demasiado largo. Requiere autonomía y los otros cuatro accesos de proyecto. | Al terminar correctamente, el motor comprueba y aplica hasta 2048 cambios, incluidos movimientos y borrados. |

Los dos comandos usan `/usr/bin/prlimit` de util-linux para limitar a 64 las tareas dentro del sandbox. Los procesos del escritorio quedan fuera de ese cupo. Ambos comandos usan Bash con Bubblewrap sin red, con los programas y bibliotecas del sistema en solo lectura, un directorio temporal y hasta 32 KiB de salida. Si falla el aislamiento, el motor no ejecuta el comando en la máquina. La copia de trabajo admite hasta 100 000 entradas y 2 GiB. Se omiten metadatos Git, enlaces, repositorios anidados, rutas de credenciales conocidas y directorios como `node_modules`, `.venv` y `target`. El filtro no reconoce todos los secretos. Usa `/tmp` dentro del comando para productos de compilación y cachés.

Un comando fallido descarta la copia. En caso de éxito, Foreman contrasta los archivos afectados con la base antes de publicar. Cada archivo se aplica por separado. Una interrupción durante la publicación puede dejar parte del lote aplicado. Si aparece el aviso de verificación, revisa el proyecto y los originales desplazados en `recovery/`. El proyecto y la carpeta privada deben estar en el mismo sistema de archivos para publicar cambios. Los comandos aislados no hacen push, no instalan paquetes por red ni ejecutan los hooks Git del host.

Si `read-file` encuentra una ruta relativa válida que todavía no existe o un archivo mayor de 64 KiB en un proyecto autónomo, el coordinador puede corregir la ruta o leer por secciones dentro del sandbox. Las rutas privadas o externas siguen protegidas.

### Archivos de software en modo clásico

El permiso `projectTools` es opcional, independiente de `tools` y vacío por defecto. En `domains/software/policy.json` dentro de los datos privados, añade solo los nombres necesarios. Conserva las demás propiedades.

```json
"projectTools": ["list-files", "read-file", "write-file"]
```

`list-files` lista un nivel. `read-file` y `write-file` admiten texto UTF-8 de hasta 64 KiB. El motor exige una raíz de repositorio Git, comprueba rutas relativas, rechaza enlaces y excluye nombres sensibles y archivos ocultos. Los filtros son preventivos y no reconocen todos los secretos. Autoriza solo contenido que puedas compartir con el cliente elegido. Las vistas previas y respuestas del chat también pasan por Linear si usas ese canal.

Sin autonomía, `write-file` está disponible en `red`, `implement` e `implementar`. Para reemplazar, el motor exige el hash de una lectura de esa versión en la sesión. Para crear, exige una base nula y un destino libre. Las escrituras externas simultáneas no forman una transacción con Foreman. Evita editores concurrentes y revisa el resultado antes de confirmar la etapa.

En Linux, el reemplazo usa intercambio atómico y conserva la versión desplazada en `recovery/` dentro de los datos privados, fuera de Git. El destino y esa carpeta deben compartir sistema de archivos. Si falla la verificación después del intercambio, el chat avisa que hubo una escritura y el historial registra `result = failed` y `effect = applied_unverified` en la operación y en el turno. Revisa ambas versiones antes de volver a editar. No se sobrescribe automáticamente una tercera edición para revertir. El usuario controla cuándo borrar las copias de recuperación. Se rechaza editar archivos con ACL o atributos extendidos que el motor no pueda preservar.

### Índice técnico del proyecto

Usa [memoria por carpeta](domains.md#guardar-en-la-carpeta-que-corresponde) para las decisiones de cada flujo. El índice técnico de `project-note` sigue disponible en `$FH_HOME/domains/software/brain/proyectos/demo/` y puede indicar la ruta de la guía sin duplicar las decisiones. La política de Software asocia cada clon de confianza a un identificador. Ejemplo de campos de la política privada, conservando el resto.

```json
{
  "projectTools": ["list-files", "read-file", "project-note"],
  "projectNotes": {
    "/home/usuario/Projects/demo": "demo",
    "/home/usuario/.linear/local-coding-worker/repositories/organizacion/demo": "demo"
  }
}
```

Las claves son rutas absolutas canónicas. Registra por separado los clones que uses en la terminal y en Linear. Los worktrees se reconocen por los enlaces de Git en ambos sentidos. Un nombre de carpeta o un remoto coincidente por sí solos no habilitan la nota. `projectNotes` limita la consulta de notas. Los permisos de archivos se aplican a cualquier repositorio abierto con el dominio Software, solo dentro de su raíz activa.

El coordinador solicita `project-note` con `{}` para leer `demo.md` o con `{"note":"demo-reglas"}` para leer `demo-reglas.md` en la misma carpeta. El cliente debe estar en `memory.readers` y la herramienta en `projectTools`. Si falta la nota, no se busca en el cerebro general. No hay sincronización automática de copias.

Para habilitar la lectura del índice general, añade `"readGeneral": true` al objeto `memory` de cada política elegida. `general-read {}` permite al coordinador consultar exclusivamente `MEMORY.md` de la memoria general. Los delegados solo reciben la tarea enviada por el coordinador. La escritura general sigue en la capa inicial. `memory-propose` deja una propuesta en su propio dominio. Los índices y notas de proyecto omiten la cabecera delimitada por `---`, sin seguir enlaces. Se aplican los filtros y el límite de 64 KiB de los archivos de texto. El contenido autorizado puede llegar al proveedor y aparecer en la respuesta.

En Software puedes autorizar skills personales por nombre. Guarda, por ejemplo, `["codigo","flujo"]` en `domains/software/personal-skills.json` de tu perfil privado. Con permiso de lectura general, `general-read {"skills":true}` lista los nombres y `general-read {"skill":"codigo"}` consulta `skills/codigo/SKILL.md` de la memoria general como texto. La lista vacía o ausente deja todas las skills personales deshabilitadas. Quitar `general-read` revoca también estas lecturas. Foreman no ejecuta los comandos incluidos en los archivos al leerlos.

## Modelos por tarea

En el menú de Linear abre **Foreman** y elige el modelo principal. En la terminal usa `fh chat codex` o `fh chat claude`. Escribe el pedido normalmente. Por ejemplo, «Propón una función para sumar dos enteros sin desbordamiento y pide una revisión independiente de los casos límite».

En una sesión nativa, `/status` muestra el modelo principal configurado y cada cliente gestiona sus subagentes. Las asignaciones de subtareas de la tabla siguiente corresponden a la coordinación clásica.

El coordinador decide si responde directamente, pide una herramienta o encarga una subtarea. Cuando delega, indica el tipo de tarea y una instrucción acotada. Foreman combina [la tabla del motor](../src/model_route.rs) con las [preferencias de los dominios activos](domains.md#cómo-se-elige-un-modelo) y devuelve el resultado al coordinador para que lo compruebe y prepare la respuesta.

| Función | Tipo | Codex | Claude |
| --- | --- | --- | --- |
| Coordinar y sintetizar | `coordinator` | `gpt-6.3-astra` | `opus` |
| Investigar con la información recibida | `research` | `gpt-6-luna` | `haiku` |
| Proponer una implementación | `implement` | `gpt-6.2-sol` | `sonnet` |
| Preparar pruebas | `tests` | `gpt-6.1-sol` | `sonnet` |
| Revisar por separado | `review` | `gpt-6.3-astra` | `opus` |

La tabla muestra los valores base. En el modo clásico de `fh chat`, para ver el resultado efectivo antes de empezar, escribe `/new finance` y luego `/models`. Durante un trabajo, `/models` refleja los dominios del encargo.

Cada delegado es una llamada aislada dentro del cliente elegido. Recibe el tipo y la instrucción del coordinador, que puede incluir datos necesarios para esa subtarea. Se excluyen el historial automático, el catálogo de herramientas, los archivos y la memoria directa. El delegado devuelve texto. Los cambios en el proyecto siguen pasando por los permisos habituales del coordinador. La delegación de pruebas prepara casos o código y no ejecuta una suite.

Se admiten hasta dos delegaciones secuenciales por mensaje dentro del presupuesto del turno, reservando una llamada para sintetizar. Las llamadas adicionales consumen cuota del cliente elegido. Si el modelo solicitado falla, el turno se detiene. Foreman no intenta enviar el encargo a otro proveedor. Los clientes directos conservan su configuración.

Para comprobar un turno, toma el ID de `/status` y consulta su historial en la terminal. Sustituye `ACP-…` por el ID completo.

```sh
fh query '{"work":"ACP-…"}' | jq '.history[] | select(.action=="acp_model") | {client,kind,model,result,durationMs}'
```

Cada evento identifica el modelo solicitado al CLI. Los alias de Claude pueden resolver versiones distintas según el cliente. Estos eventos omiten la instrucción y la respuesta. La tabla es una asignación inicial, pendiente de evaluar con el trabajo real de cada dominio.

Como referencia inicial, [SWE-bench](https://www.swebench.com/) evalúa resolución de incidencias de software, [τ²-bench](https://github.com/sierra-research/tau2-bench) evalúa interacción con usuarios y herramientas, y [BrowseComp](https://openai.com/index/browsecomp/) mide búsqueda de información difícil de encontrar. La elección final debe validarse con las mismas herramientas y casos del dominio, datos ficticios, pruebas reservadas, éxito verificado al primer intento, tiempo y coste. Un modelo que incumple un límite de acceso queda fuera aunque sea rápido. Para flujos clínicos o financieros conviene usar casos locales con resultados esperados y sin datos personales.
