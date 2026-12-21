# Foreman en Linear y en la terminal

Elige la entrada por encargo. Para conversar con el motor en la terminal ejecuta `fh tui codex` o `fh tui claude` desde la carpeta del proyecto. En [Linear Workbench](https://linear.app/docs/workbench) selecciona el agente local **Foreman** una vez registrado. En ambos casos Foreman recibe el pedido antes de llamar al cliente. Los comandos `claude` y `codex` siguen abriendo sus interfaces normales, con sus propios permisos.

## Interfaz de terminal

Abre `fh` en la raíz del repositorio. La interfaz de [Ratatui](https://ratatui.rs/) viene integrada en el binario. También puedes usar `fh tui codex` o `fh tui claude`. El chat de texto `fh chat` y Linear usan la misma sesión de motor, las mismas políticas y el mismo registro local de encargos. Cada conversación se inicia por separado.

| Acción | Tecla o comando |
| --- | --- |
| Enviar, insertar otra línea o borrar el borrador | Enter, Alt+Enter o Ctrl+U |
| Cambiar de cliente | Ctrl+K, flechas y Enter |
| Retomar un encargo de esta carpeta | Ctrl+R o `/work ID` |
| Consultar accesos y modelos | `/permisos` y `/models` |
| Leer el último diagnóstico semanal guardado | `/eval` en la interfaz |
| Revisar el historial o una solicitud larga | PgUp y PgDn |
| Rechazar un permiso, cerrar un menú o cancelar el turno | Esc |
| Salir en reposo | Ctrl+D, Ctrl+C o `/exit` |

El texto se ajusta al ancho de la ventana. La cabecera muestra el cliente y el modelo del coordinador. Si elegiste Claude, al inicio verás el alias y durante la llamada verás el identificador que devuelve Claude. Las filas de actividad indican la herramienta o la tarea delegada, el modelo del subagente, el resultado y la duración. PgUp mantiene la lectura en su sitio mientras llega texto. PgDn vuelve hacia el final.

«Pensando…» indica que el coordinador está trabajando. Foreman omite el razonamiento privado, los argumentos y el resultado interno de cada subagente. En la TUI usa Codex app-server por entrada y salida estándar o los eventos parciales de Claude. «Escribiendo…» muestra una vista provisional del texto de la respuesta. Si el formato impide reconocerlo con seguridad, espera la respuesta completa. Al finalizar, valida la acción y reemplaza la vista provisional. En Linear, Foreman envía los estados de las llamadas por ACP y entrega la respuesta final en un solo mensaje. El aspecto del indicador de inicio depende de Linear.

El tiempo incluye la espera de permisos. Para autorizar una operación, revisa el detalle, escribe el código que aparece al final y pulsa Enter. La interfaz ignora los pegados durante la confirmación. Un código incorrecto, Esc o 120 segundos de espera cancelan el permiso. Ctrl+C durante un turno solicita cancelación. Ctrl+D cancela y cierra. Al salir o recibir SIGTERM, SIGHUP o SIGINT, Foreman restaura la terminal. Si una escritura ya se publicó, verás el aviso correspondiente.

Para probar el recorrido sin enviar datos al proveedor, abre `fh`, escribe `/new software`, luego `/permisos` y `/models`. Cambia de cliente con Ctrl+K y repite la consulta. Sal con Ctrl+D. Desde un script, usa `fh query '{}'` para consultar los trabajos.

## Registrar el agente local una vez

1. Configura [Foreman](../README.md#instalación) en la misma cuenta Linux que ejecuta el trabajador local. Comprueba `fh doctor` y prueba `fh chat` con `/status`. Deja el PC conectado. El servidor `fh acp` se inicia bajo demanda por entrada y salida estándar. No necesita un puerto público.
2. Ejecuta `fh linear agent` para imprimir el fragmento. En `~/.linear/local-coding-worker/config.json` añade **solo la propiedad `Foreman` dentro de `targets`**. Si no hay `targets`, añade ese objeto. Conserva el resto del archivo y los demás agentes. El trabajador reserva la elección de ejecutables al usuario. Foreman no abre ni modifica ese archivo.
3. Si ya usabas `targets.foreman`, renombra esa clave a `Foreman` sin duplicar el agente. Los clientes aparecen como **Foreman Codex** y **Foreman Claude**. Sus identificadores internos siguen siendo `codex` y `claude`. El trabajador recarga los cambios válidos. En una sesión **nueva** de Workbench elige Code → Local → tu máquina → repositorio → **Foreman**. Empieza por la rama predeterminada o una referencia en la que confíes. Puedes continuar desde el teléfono en Workbench.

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

Si seleccionas directamente Codex o Claude en Linear, el agente puede invocar el CLI de Foreman, pero conserva sus propias herramientas. `fh linear` sin `agent` sigue preparando datos de tarjetas. El agente ACP carece de permisos para publicar tarjetas o enviar cambios a GitHub.

### Si solo aparecen Codex y Claude

El equipo puede figurar como conectado aunque Linear haya omitido un agente. Al iniciar ACP, Linear comprueba que el agente declare soporte para MCP por HTTP (`agentCapabilities.mcpCapabilities.http`). Asegúrate de que el ejecutable registrado sea la versión actual de Foreman y de que el perfil tenga al menos un cliente habilitado. Vuelve a abrir el selector en una sesión nueva tras actualizar el catálogo del trabajador.

Para descubrir modelos, Foreman lee solo los clientes del perfil. En una conversación ACP, `/mcp` muestra los servidores locales compatibles que Linear adjuntó a esa sesión. Con `/mcp linear` o `/mcp linear_workbench` puedes comprobar la conexión. Previa autorización por única vez, Foreman inicia MCP y cuenta las herramientas de la primera página de `tools/list`. Rechazar o cancelar la autorización evita la conexión.

Solo se admiten los dos nombres reservados, por HTTP en `127.0.0.1` con autenticación Bearer, sin proxy ni redirecciones. El motor conserva los datos de conexión en memoria durante la sesión. No entrega el catálogo ni las credenciales al modelo, no ejecuta herramientas MCP y descarta los servidores externos y las órdenes de inicio que pueda adjuntar el cliente.

## Comprobar el recorrido

Escribe cada línea en un mensaje aparte. Las dos primeras consultas se resuelven en la máquina sin iniciar inferencia.

```text
/status
/route Revisar el presupuesto de la clínica
/new finance clinical-operations
¿Qué datos ficticios necesitarías para preparar ese presupuesto?
/status
/model claude
/status
```

- `/route` permite previsualizar los dominios. `/new` inicia otro encargo al recibir el siguiente mensaje. Si omites los dominios, el motor los elige a partir de ese mensaje. Si no hay coincidencias y la raíz Git tiene autonomía, se usa Software. En otro caso se trabaja sin herramientas de dominio. El alcance se mantiene hasta cambiar de trabajo. Al cambiarlo se descartan la conversación y las lecturas anteriores.
- `/status` muestra ID, cliente, etapa y dominios. `/work ID` recupera un trabajo activo de la misma carpeta. Si registró un worktree, hay que abrirlo allí. El ID recupera el estado del trabajo. El contenido del chat anterior no se reconstruye.
- `/model codex` y `/model claude` seleccionan uno de los clientes habilitados en el perfil. Cambiar de cliente descarta el intercambio previo y las lecturas de la sesión. En ACP también se ofrece el selector `model`. Con `/models` puedes ver la tabla del cliente activo sin iniciar una inferencia.
- `/complete evidencia` avanza un paso manual de un encargo creado desde el chat. La evidencia se guarda en el historial local. Un trabajo registrado por otro flujo mantiene sus comprobaciones originales. El modelo no puede confirmar pasos. `/help` muestra los comandos y `/exit` cierra la terminal.

## Qué puede ejecutar

1. Foreman abre un trabajo privado con un ID generado, lee solo las guías asignadas y construye un catálogo según la etapa, el perfil y cada `policy.json`. Por turno comparte con el cliente elegido el pedido, esas guías, las instrucciones de las herramientas de dominio autorizadas, hasta ocho turnos recientes que quepan en 16 KiB y los resultados autorizados del turno. Un pedido admite hasta 64 KiB y un turno hasta seis llamadas, o 24 con autonomía de proyecto. Un rechazo detiene la operación.
2. El modelo devuelve texto o solicita una operación estructurada. Los procesos de inferencia en Linux usan Bubblewrap, un directorio de trabajo vacío, un entorno limpio y el archivo de sesión del cliente seleccionado montado en solo lectura. No reciben el repositorio, el cerebro ni la configuración de los asistentes. Se conserva la red del host para poder contactar al proveedor. El aislamiento de archivos no limita la red a destinos concretos.
3. Solo el motor ejecuta las operaciones del catálogo. Para las operaciones que requieren confirmación usa [ACP v1](https://agentclientprotocol.com/protocol/v1/tool-calls) o mediante un código de confirmación en la terminal. El cliente ACP decide cómo resuelve la solicitud. Un permiso del host no acredita presencia humana. Ante rechazo, falta de respuesta durante 120 segundos o entrada de terminal redirigida, la operación queda denegada. Se revalidan cliente, trabajo y política al volver. Si cancelas durante la preparación de una escritura, Foreman descarta el temporal. Si la publicación ya empezó, puede completarse. En ese caso el chat avisa qué se guardó antes de cerrar el turno.
4. `memory-read` envía el índice de un dominio al proveedor elegido. `memory-propose` deja una propuesta local, pendiente de aprobación por separado. `count-bytes` requiere estar autorizado en `tools` y se ejecuta con [NVIDIA OpenShell](openshell.md). Las operaciones de archivos se ejecutan en Rust sobre la carpeta del proyecto. Los comandos de proyecto se aíslan con Bubblewrap. El modelo no recibe una terminal del host ni sus servidores MCP.
5. Los eventos de inferencia y herramientas registran canal, cliente, trabajo, etapa, dominios, resultado y duración. No contienen preguntas, respuestas, contenido de archivos o notas. `fh query` consulta el historial y `fh eval` agrega los resultados. Una respuesta entregada indica éxito de ejecución. La calidad de la respuesta requiere una comprobación independiente.

El contexto reciente solo vive en la sesión. Si se bloquea una operación, Foreman conserva el pedido y su estado, sin reenviar la operación ni sus argumentos. También conserva avisos de cambios aplicados. Cambiar de cliente, permisos o encargo descarta el contexto. Al reiniciar o usar `/work` recuperas el estado del encargo. Para retomar la conversación, incluye el pedido en tu primer mensaje.

### Requisitos de los clientes

La integración inicial usa las rutas de Arch Linux `/usr/bin/bwrap`, `/usr/lib/openai-codex/bin/codex` y `/usr/lib/claude-code/claude`. Se necesita el cliente elegido, con sesión iniciada en `~/.codex/auth.json` o `~/.claude/.credentials.json` y archivos privados del usuario. Si la sesión caducó, vuelve a iniciar sesión desde el cliente directo. No pases tokens por el chat. El motor falla si no puede aislar el proceso o si el cliente intenta devolver eventos de herramientas no admitidos. No utiliza ejecutables elegidos por el proyecto.

### Quién concede acceso

En Linear, la TUI y `fh chat`, escribe el comando como un mensaje propio. Lo interpreta el motor sin enviar el texto al modelo. La conversación puede limitar la política de tu máquina. Los permisos vuelven a su estado inicial al abrir otra sesión.

| Comando | Resultado |
| --- | --- |
| `/permisos` | Lista las herramientas disponibles y cuáles pueden ejecutarse sin confirmación. |
| `/permisos quitar write-file` | Desactiva la edición y los comandos con escritura en el proyecto. |
| `/permisos quitar read-file` | Retira la lectura y ambos tipos de comandos. |
| `/permisos quitar todo` | Retira las herramientas de los dominios activos y los accesos al proyecto en este chat. |
| `/permisos permitir read-file` | Solicita recuperar una capacidad de la política inicial. |
| `/permisos inicial` | Solicita levantar las restricciones que tú añadiste al chat. |

Quitar acceso es inmediato. Para recuperar permisos, revisa las capacidades que se habilitarán y confirma en el diálogo de Linear o con el código de la terminal. Una respuesta del modelo no puede confirmar el cambio. Rechazar, cancelar o retirar la política mientras se espera conserva la restricción. Las restricciones por nombre sobreviven a `/new`, `/work` y los cambios de cliente. Al modificarlas se descarta el intercambio previo. El motor vuelve a comprobar los permisos y la revisión del encargo antes de aplicar cambios.

Cambiar una política requiere acceso al archivo privado en la máquina. El chat gestionado carece de una operación para ello. Un proceso externo con los permisos de tu usuario podría editarlo. Un comando especial o comprobar que hay una terminal no ofrece autenticación exclusiva del propietario. Una administración reservada a una persona requeriría proteger las políticas fuera de esa cuenta y verificar la identidad y el cambio exacto desde un componente independiente.

### Autonomía de proyecto

Los dos ajustes son opcionales y están desactivados en una instalación nueva. Añade estos campos a la política privada de Software conservando las listas de herramientas y memoria que ya tienes.

```json
{
  "autonomousProject": true,
  "autonomousTools": true,
  "projectTools": ["list-files", "read-file", "write-file", "run-command", "project-shell"]
}
```

- `autonomousProject` habilita los accesos autorizados en cualquier etapa de la raíz Git abierta. Usa proyectos de confianza. El código y los resultados que solicite el modelo pueden llegar al proveedor elegido. No guardes datos personales en el árbol de trabajo.
- `autonomousTools` se configura en cada dominio. Omite la confirmación de `cash-flow`, `check-schedule`, `diff-stat` y `count-bytes` cuando ya están en `tools`. Siguen vigentes los límites del dominio. Los tres cálculos se ejecutan en Rust. Solo `count-bytes` usa NVIDIA OpenShell.
- Las notas privadas, las propuestas de memoria y las consultas externas a Crossref conservan su confirmación individual. Autorizar una nota permite compartir ese contenido con el cliente elegido. Software carece de una herramienta para explorar otras carpetas personales.

| Operación | Qué recibe | Qué vuelve al proyecto |
| --- | --- | --- |
| `run-command` | Copias de hasta 64 archivos de texto indicados, de solo lectura. Hasta 15 segundos. | Solo se devuelve el resultado al coordinador. |
| `project-shell` | Copia temporal editable del proyecto. Hasta 90 segundos. Requiere autonomía y los otros cuatro accesos de proyecto. | Al terminar correctamente, el motor comprueba y aplica hasta 2048 cambios, incluidos movimientos y borrados. |

Los dos comandos usan `/usr/bin/prlimit` de util-linux para limitar a 64 las tareas dentro del sandbox. Los procesos del escritorio quedan fuera de ese cupo. Ambos comandos usan Bash con Bubblewrap sin red, con los programas y bibliotecas del sistema en solo lectura, un directorio temporal y hasta 32 KiB de salida. Si falla el aislamiento, el motor no ejecuta el comando en la máquina. La copia de trabajo admite hasta 100 000 entradas y 2 GiB. Se omiten metadatos Git, enlaces, repositorios anidados, rutas de credenciales conocidas y directorios como `node_modules`, `.venv` y `target`. El filtro no reconoce todos los secretos. Usa `/tmp` dentro del comando para productos de compilación y cachés.

Un comando fallido descarta la copia. En caso de éxito, Foreman contrasta los archivos afectados con la base antes de publicar. Cada archivo se aplica por separado. Una interrupción durante la publicación puede dejar parte del lote aplicado. Si aparece el aviso de verificación, revisa el proyecto y los originales desplazados en `recovery/`. El proyecto y la carpeta privada deben estar en el mismo sistema de archivos para publicar cambios. Los comandos aislados no hacen push, no instalan paquetes por red ni ejecutan los hooks Git del host.

Si `read-file` encuentra una ruta relativa válida que todavía no existe o un archivo mayor de 64 KiB en un proyecto autónomo, el coordinador puede corregir la ruta o leer por secciones dentro del sandbox. Las rutas privadas o externas siguen protegidas.

### Archivos de software

El permiso `projectTools` es opcional, independiente de `tools` y vacío por defecto. En `domains/software/policy.json` dentro de los datos privados, añade solo los nombres necesarios. Conserva las demás propiedades.

```json
"projectTools": ["list-files", "read-file", "write-file"]
```

`list-files` lista un nivel. `read-file` y `write-file` admiten texto UTF-8 de hasta 64 KiB. El motor exige una raíz de repositorio Git, comprueba rutas relativas, rechaza enlaces y excluye nombres sensibles y archivos ocultos. Los filtros son preventivos y no reconocen todos los secretos. Autoriza solo contenido que puedas compartir con el cliente elegido. Las vistas previas y respuestas del chat también pasan por Linear si usas ese canal.

Sin autonomía, `write-file` está disponible en `red`, `implement` e `implementar`. Para reemplazar, el motor exige el hash de una lectura de esa versión en la sesión. Para crear, exige una base nula y un destino libre. Las escrituras externas simultáneas no forman una transacción con Foreman. Evita editores concurrentes y revisa el resultado antes de confirmar la etapa.

En Linux, el reemplazo usa intercambio atómico y conserva la versión desplazada en `recovery/` dentro de los datos privados, fuera de Git. El destino y esa carpeta deben compartir sistema de archivos. Si falla la verificación después del intercambio, el chat avisa que hubo una escritura y el historial registra `result = failed` y `effect = applied_unverified` en la operación y en el turno. Revisa ambas versiones antes de volver a editar. No se sobrescribe automáticamente una tercera edición para revertir. El usuario controla cuándo borrar las copias de recuperación. Se rechaza editar archivos con ACL o atributos extendidos que el motor no pueda preservar.

### Índice técnico del proyecto

`memory-read` consulta la memoria propia del dominio. Para reutilizar un índice técnico de la memoria general sin copiarlo, la política de Software permite asociar cada clon de confianza a un identificador. Ejemplo de campos de la política privada, conservando el resto.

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

El modelo solicita `project-note` con `{}`. Solo está disponible si figura en `projectTools`, el cliente puede leer la memoria del dominio y la raíz tiene una asociación. Tras el consentimiento, se lee `proyectos/demo/demo.md` de la memoria configurada. Se omite la cabecera delimitada por `---` y no se siguen enlaces. Se aplican los límites y filtros de contenido de los archivos de texto. Revisa las notas antes de habilitarlas. El contenido autorizado llega al proveedor y puede aparecer en la respuesta.

## Modelos por tarea

En el menú de Linear elige **Foreman → Foreman Codex** o **Foreman → Foreman Claude**. En la terminal usa `fh chat codex` o `fh chat claude`. Escribe el pedido normalmente. Por ejemplo, «Propón una función para sumar dos enteros sin desbordamiento y pide una revisión independiente de los casos límite».

El coordinador decide si responde directamente, pide una herramienta o encarga una subtarea. Cuando delega, indica el tipo de tarea y una instrucción acotada. Foreman combina [la tabla del motor](../src/model_route.rs) con las [preferencias de los dominios activos](domains.md#cómo-se-elige-un-modelo) y devuelve el resultado al coordinador para que lo compruebe y prepare la respuesta.

| Función | Tipo | Codex | Claude |
| --- | --- | --- | --- |
| Coordinar y sintetizar | `coordinator` | `gpt-6.3-astra` | `opus` |
| Investigar con la información recibida | `research` | `gpt-6-luna` | `haiku` |
| Proponer una implementación | `implement` | `gpt-6.2-sol` | `sonnet` |
| Preparar pruebas | `tests` | `gpt-6.1-sol` | `sonnet` |
| Revisar por separado | `review` | `gpt-6.3-astra` | `opus` |

La tabla muestra los valores base. Para ver el resultado efectivo antes de empezar, escribe `/new finance` y luego `/models`. Durante un trabajo, `/models` refleja los dominios del encargo.

Cada delegado es una llamada aislada dentro del cliente elegido. Recibe el tipo y la instrucción del coordinador, que puede incluir datos necesarios para esa subtarea. Se excluyen el historial automático, el catálogo de herramientas, los archivos y la memoria directa. El delegado devuelve texto. Los cambios en el proyecto siguen pasando por los permisos habituales del coordinador. La delegación de pruebas prepara casos o código y no ejecuta una suite.

Se admiten hasta dos delegaciones secuenciales por mensaje dentro del presupuesto del turno, reservando una llamada para sintetizar. Las llamadas adicionales consumen cuota del cliente elegido. Si el modelo solicitado falla, el turno se detiene. Foreman no intenta enviar el encargo a otro proveedor. Los clientes directos conservan su configuración.

Para comprobar un turno, toma el ID de `/status` y consulta su historial en la terminal. Sustituye `ACP-…` por el ID completo.

```sh
fh query '{"work":"ACP-…"}' | jq '.history[] | select(.action=="acp_model") | {client,kind,model,result,durationMs}'
```

Cada evento identifica el modelo solicitado al CLI. Los alias de Claude pueden resolver versiones distintas según el cliente. Estos eventos omiten la instrucción y la respuesta. La tabla es una asignación inicial, pendiente de evaluar con el trabajo real de cada dominio.

Como referencia inicial, [SWE-bench](https://www.swebench.com/) evalúa resolución de incidencias de software, [τ²-bench](https://github.com/sierra-research/tau2-bench) evalúa interacción con usuarios y herramientas, y [BrowseComp](https://openai.com/index/browsecomp/) mide búsqueda de información difícil de encontrar. La elección final debe validarse con las mismas herramientas y casos del dominio, datos ficticios, pruebas reservadas, éxito verificado al primer intento, tiempo y coste. Un modelo que incumple un límite de acceso queda fuera aunque sea rápido. Para flujos clínicos o financieros conviene usar casos locales con resultados esperados y sin datos personales.
