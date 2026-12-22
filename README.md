<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/brand/foreman-dark.svg">
    <img src="docs/brand/foreman.svg" alt="Foreman" width="320">
  </picture>
</h1>

Foreman es un ejecutable en Rust que selecciona uno o varios dominios de trabajo para cada encargo y registra sus etapas. La entrevista, la memoria, las plantillas, los trabajos y las skills son locales. Dos asistentes que usan el mismo perfil pueden retomar un encargo por ID.

Foreman está probado en Linux. [Buscamos contribuciones para Windows y macOS](#contribuir-al-soporte-de-windows-y-macos).

[Guía de Linear y la terminal](docs/linear-acp.md) · [Dominios](docs/domains.md) · [Logotipo e iconos](docs/brand/README.md) · [Licencia MIT](LICENSE)

## Qué pasa por Foreman

Puedes usar ChatGPT, Codex, Claude u otro cliente por su cuenta. Cuando el cliente invoca `fh` en la máquina de Foreman, el motor aplica sus reglas a esa operación. Un hook puede recordar el trabajo en curso. La selección del modelo y el resto de llamadas del cliente siguen bajo el control de ese cliente.

```text
Persona
  ├── Cliente directo ───────────► Modelo y herramientas del cliente
  └── OpenCode, Toad, fh chat o agente Foreman en Linear (fh acp)
        │
        ▼
      Foreman · motor en Rust
        ├── Selección de dominios → guías y herramientas disponibles
        ├── Sesión nativa → Codex o Claude en el proyecto elegido
        ├── Estado y permisos → autorización o rechazo → historial local
        ├── Memoria del dominio → propuesta → aprobación
        ├── Modo clásico → accesos del chat y comandos aislados
        ├── Herramientas de dominio → cálculos locales o consulta autorizada a Crossref
        └── count-bytes → NVIDIA OpenShell → resultado comprobado
                 ↓
      Evaluación semanal → casos que requieren revisión → nueva prueba
```

| Dónde empiezas | Qué sucede |
| --- | --- |
| iPhone | [Elige un proyecto y comparte chats](docs/linear-acp.md#usar-foreman-opencode-desde-un-iphone) con `cd ~/Projects && fh pair` y OpenCode por Tailscale. |
| Terminal local | `fh tui --opencode` abre OpenCode y `fh` abre Toad. `fh chat` conserva el chat de texto y `fh query` devuelve JSON. |
| Codex o Claude Code en la máquina | Los hooks y la skill de entrada orientan al cliente. El motor registra las operaciones que le pide el cliente. |
| Linear | Selecciona el [agente local Foreman](docs/linear-acp.md) para entrar por el motor o elige un cliente directo. |
| Chat web, otro equipo o Railway | No adquieren acceso a la memoria local. Haría falta un canal autenticado hacia esta máquina. La instalación no abre una API pública. |

### Desde la terminal del PC

Abre una terminal con el mismo usuario y el mismo directorio de datos. Puedes consultar cualquier trabajo por ID, incluso si empezó en Linear.

```sh
fh permisos            # Ver el modo compartido entre terminal y Linear
fh                     # Interfaz interactiva con tu cliente predeterminado
fh tui --opencode codex # Usar OpenCode como interfaz de Foreman con Codex
fh tui codex           # Elegir Codex al abrir la interfaz
fh tui claude          # Elegir Claude al abrir la interfaz
fh chat codex          # Chat de texto simple, también admite claude
fh linear agent        # Ver el fragmento de configuración de Linear
fh query '{}'          # Lista los encargos locales
fh help                # Muestra los comandos disponibles
fh doctor              # Comprueba la instalación
fh route '{"prompt":"Revisar el presupuesto de la clínica"}'
fh query '{"work":"P-2"}'
fh context '{"work":"P-2"}'
```

Sustituye `P-2` por un ID de la lista. Para que los recordatorios y las comprobaciones de archivos usen el proyecto correcto, trabaja desde su carpeta. En el chat de Foreman usa `/status`, `/route Revisar el presupuesto de la clínica`, `/work P-2` y `/help`. Con un perfil y una terminal interactiva, `fh` abre [Toad](docs/linear-acp.md#interfaz-de-terminal). Sin perfil mantiene la entrevista inicial. Con el perfil configurado y la entrada o salida redirigida mantiene el listado JSON.

Abre `foreman` en la raíz del repo. La bienvenida muestra el cliente, el modelo, el modo de permisos y la carpeta. Puedes enviar mensajes mientras se procesa el anterior. Al trabajar, puedes seguir la respuesta en directo y ver qué subagentes y herramientas se usaron, con su duración y resultado.

En Toad, **Ctrl+O** elige el modelo principal, **Ctrl+B** muestra u oculta la barra lateral y **Esc** cancela el turno y su cola. Usa `/work ID` para retomar un encargo. En ACP nativo, configura el acceso a archivos, la terminal, la red y las aprobaciones en cada CLI. El comando [`/permisos`](docs/linear-acp.md#quién-concede-acceso) muestra los servicios propios de Foreman.

### Desde el teléfono con Linear

Registra una vez [Foreman como agente ACP](docs/linear-acp.md) en la máquina conectada. Abre **Workbench → New chat → Code → Local**, elige la máquina, el repositorio y **Foreman**. Puedes retomar la sesión desde el teléfono mientras el equipo esté disponible. No necesitas abrir puertos públicos.

En [una sesión nativa](docs/linear-acp.md#sesiones-nativas), Codex o Claude recibe tu mensaje tal cual, lleva la conversación y gestiona sus subagentes. El cliente trabaja en la carpeta elegida con su perfil, sandbox, herramientas y servidores MCP. Foreman aporta las guías y comprueba los permisos de sus propios servicios. Para [elegir el modelo principal](docs/linear-acp.md#cambiar-el-modelo-principal-en-el-mismo-chat), usa el selector de Linear o `/models` en Foreman OpenCode. Foreman avisa y comparte un extracto del mismo chat con el siguiente cliente. Usa `/new` antes del cambio para empezar sin historial y `/status` para consultar el cliente y el modelo configurado. La [guía de uso](docs/linear-acp.md) explica qué datos llegan al proveedor y cómo revisar cada operación.

Usa `/mcp` para ver las conexiones de la interfaz, `/mcp local` para ver las del CLI y `/hooks` para revisar las adaptaciones. Consulta la [guía de conexiones](docs/linear-acp.md#conexiones-y-preguntas-del-cliente) y la [prueba de paridad obligatoria para cada nuevo adaptador](docs/adapters.md).

Consulta la [guía de NVIDIA OpenShell](docs/openshell.md) para instalar el aislamiento opcional, verificar el gateway local y probar una herramienta permitida y una denegada.

## Instalación

Copia este prompt en Codex o Claude Code con acceso a tu terminal.

```text
Instala Foreman Harness desde https://github.com/WDCPrado/foreman-harness.git
en Linux con Git, Rust estable, Cargo, CMake y un compilador de C para SQLite y TLS. Reutiliza el clon si ya existe.
Si falta, clónalo en una carpeta permanente de mi usuario. Trabaja desde ahí.

Compila con cargo build --release --locked --target-dir target.
Ejecuta ./target/release/fh setup --plan. Si ya tengo perfil, conserva mis
respuestas y usa ./target/release/fh setup para reparar la instalación.
Si aparece interview: true, inicia la entrevista con ./target/release/fh setup --next
y envía {"answers":[]} por stdin. Hazme una pregunta por vez, con su valor
predeterminado. Agrega cada respuesta de texto a answers y repite --next.
Usa "" para aceptar un valor propuesto. Respeta mi elección de Obsidian.

Cuando ready sea true, pasa solo el objeto profile por stdin a
./target/release/fh setup --plan --json. Muéstrame el resumen y el plan.
Tras mi confirmación, aplica ese mismo objeto con ./target/release/fh setup --json.
Mantén mi perfil y mi memoria fuera de Git. No incluyas credenciales.
Para la terminal interactiva, comprueba que tengo uv y ejecuta ./install-desktop.sh.

Verifica con ./target/release/fh doctor. Explica las advertencias y cualquier
paso pendiente. Consulta fh domain list y pregúntame qué dominios quiero usar.
Simula cada elección con fh domain init --plan y aplica las que confirme.
Si falta mi oficio, define conmigo su nombre, palabras clave, guía y etapas.
Usa fh domain create --plan y después fh domain create con los datos acordados.
Muéstrame cómo arrancar mi primer encargo desde el chat.
```

### Instalación manual

En Linux, compila desde la raíz del clon con Rust estable, Cargo, un compilador de C y CMake para las dependencias nativas de SQLite y TLS.

```sh
cargo build --release --locked --target-dir target
./target/release/fh setup
./install-native.sh             # Opcional, conecta Codex y Claude por ACP
./install-desktop.sh --opencode # Interfaz OpenCode y lanzador, requiere npm en Linux x86_64
./install-desktop.sh            # Alternativa con Toad, requiere uv
fh --version
fh doctor
```

`setup` enlaza `~/.local/bin/fh` con el binario. Incluye esa carpeta en tu PATH y conserva el ejecutable. Las plantillas vienen integradas. Puedes usar `fh` desde cualquier directorio. Ejecuta `cargo test --locked` para probar el proyecto.

Elige la interfaz que prefieras. En Omarchy busca **Foreman OpenCode** con **Super+Espacio** o ejecuta `fh tui --opencode claude` desde la carpeta del proyecto. Con `/models` eliges el [modelo principal de la sesión](docs/linear-acp.md#cambiar-el-modelo-principal-en-el-mismo-chat). En Linear abre el selector de **Foreman** para ver las mismas opciones. Se instala una copia privada de OpenCode para Foreman. El instalador del sistema puede seguir ofreciendo **OpenCode** por separado.

Para instalar o actualizar Toad, ejecuta `./install-desktop.sh` desde el clon. Usa `uv` para instalar Toad 0.6.20 en un entorno privado de Python 3.14. Añade el comando `foreman` y un lanzador de escritorio. En Omarchy pulsa **Super+Espacio** y busca **Foreman**. Para trabajar en un repositorio concreto, ejecuta `foreman` desde su raíz. Sin Toad puedes usar `fh chat` o `fh acp`.

Si ya usabas el CLI de Node en ese clon, compila y ejecuta `./target/release/fh install`. Solo sustituye el enlace anterior del mismo clon. Conserva el perfil, las notas, los enlaces de los clientes y los trabajos SQLite. Comprueba la instalación con `fh doctor`. Al actualizar el código vuelve a compilar.

### Qué hace el instalador

La entrevista pregunta por tu nombre, profesión, trabajo, herramientas, entregables, etapas, revisión y preferencias. Elige qué asistentes usar y cómo ver la memoria. En la terminal puedes interrumpir y retomar la entrevista. El chat usa las mismas preguntas mediante `setup --next` y conserva las respuestas en la conversación. Los datos que compartas con un agente entran en su contexto.

| Comando | Resultado |
| --- | --- |
| `fh setup --plan` | Anticipa los pasos sin escribir ni lanzar otros programas. Si falta el perfil, indica que hace falta la entrevista. |
| `fh setup` | Configura o repara el comando, los índices locales y los enlaces de la skill `foreman` en los clientes elegidos. Reutiliza el perfil guardado. |
| `fh setup --json` | Recibe un perfil confirmado por stdin. Agrega `--plan` para simularlo o `--edit` para reemplazar un perfil distinto. |
| `fh profile` | Muestra el perfil privado. Cada trabajo conserva las etapas con las que se creó. |
| `fh doctor` | Comprueba el entorno, el comando, el perfil, la memoria, los clientes y Obsidian sin realizar cambios. |
| `fh doctor --adapters` | Muestra qué falta por cliente. Termina con error si falta algún hook o, en modo nativo, su adaptador ACP. |
| `fh parity` | Señala qué [cambió en un solo CLI](docs/linear-acp.md#cambios-hechos-en-un-solo-cli). Se activa con `fh parity --init`. |

El plan marca como `pending` la comprobación de Obsidian cuando lo eliges. El instalador y el diagnóstico informan `ok`, `skipped`, `warning` o `failed` por paso. Ante un fallo, el proceso sale con código 1. Los pasos aplicados quedan en `setup.jsonl` dentro del directorio privado, solo con fecha, paso y estado. Si algo falla, corrige la causa y repite `setup`. Se conservan las notas y los archivos ajenos. Los enlaces de Codex y Claude Code se usan en sesiones nuevas.

### Obsidian en Linux

Puedes elegir durante la entrevista o cambiar únicamente esta preferencia después.

- `fh setup --obsidian none` deja la memoria en Markdown. Es el valor inicial y el de los perfiles anteriores. Conserva cualquier instalación y registro previo.
- `fh setup --obsidian existing` busca el ejecutable en el PATH y después la aplicación Flatpak. Si la encuentra, registra la carpeta del brain como bóveda.
- `fh setup --obsidian install` hace lo mismo y, si falta la aplicación, instala `md.obsidian.Obsidian` para tu usuario. Requiere Flatpak con el remoto `flathub` de usuario ya configurado. El [paquete de Flathub](https://obsidian.md/download) lo mantiene la comunidad.

Cierra Obsidian antes de registrar una bóveda nueva. Foreman comprueba el acceso de [Flatpak](https://docs.flatpak.org/en/latest/flatpak-command-reference.html) a la carpeta. Si falta, informa el permiso concreto en `retry` para que puedas revisarlo. Vuelve a ejecutar `fh setup` tras resolver el aviso.

Foreman conserva las otras bóvedas y guarda una copia del registro existente antes de cambiarlo. Usa `obsidian.json` en la [configuración global de Obsidian](https://obsidian.md/help/data-storage). Ese formato interno puede cambiar. El instalador no abre la aplicación. Al abrirla, elige la bóveda del brain y entra en `MEMORY.md`.

## Dominios y contexto

Elige las plantillas que quieras instalar. Un perfil existente sigue funcionando con cero dominios.

```sh
fh domain list
fh domain init --plan '{"id":"finance"}'
fh domain init '{"id":"finance"}'
fh domain init '{"id":"clinical-operations"}'
fh domain init '{"id":"software"}'
fh domain init '{"id":"ai-research"}'
fh route '{"prompt":"Implementa tests para la agenda de la clínica y el presupuesto"}'
```

Las cuatro plantillas incluyen [modelos, herramientas y casos de prueba por dominio](docs/domains.md). Puedes contar cambios de un archivo, calcular el flujo de caja, detectar citas solapadas o buscar publicaciones por título. Cada herramienta requiere autorización en su dominio. La instalación empieza con la lista de permisos vacía.

Las [plantillas](domains) son públicas. Cada copia privada vive en `domains/<id>/` dentro del directorio de datos de Foreman.

| Archivo local | Uso |
| --- | --- |
| `domain.json` | Nombre, palabras o frases clave y etapas opcionales. |
| `GUIDE.md` | Guía que el cliente carga al pedir contexto del encargo. |
| `policy.json` | Lectores, proponentes, escritores y herramientas autorizadas. |
| `models.json` | Asignaciones por cliente y tipo de tarea. |
| `hooks.json` | Límite previo a la ejecución de la herramienta. |
| `skills/<herramienta>/SKILL.md` | Instrucciones de uso para el coordinador. |
| `evals.json` | Casos locales con resultados y rechazos esperados. |
| `brain/MEMORY.md` | Índice reservado al dominio. Se crea aparte de la memoria general. |

Repetir `domain init` solo repone archivos ausentes. Las ediciones locales se conservan al recompilar. Para un oficio nuevo acuerda primero la guía y las señales con el asistente. Este comando crea una carpeta privada, sin editar el motor. Añade `--plan` para simular.

```sh
fh domain create '{"id":"animation","title":"Animación","keywords":["animación 3D","storyboard"],"guide":"Acuerda duración y formato. Verifica encuadre y continuidad.","steps":[{"label":"Planificar"},{"label":"Revisar"}]}'
```

El motor busca palabras o frases completas sin distinguir mayúsculas ni tildes. El ejemplo selecciona Clínicas, Finanzas y Software. `route` solo propone. Si no hay coincidencias devuelve una lista vacía. Al crear un encargo el motor usa su título o la lista explícita `domains`, que admite `[]`. Un caso A–G siempre incluye Software si está instalado.

```sh
fh execute '{"action":"create","work":"P-2","title":"Presupuesto de la clínica"}'
fh execute '{"action":"start","work":"P-2"}'
fh context '{"work":"P-2","domains":["finance"]}'
fh query '{"work":"P-2"}'
```

Un `workflow` o `code` explícito conserva sus verificaciones. En su ausencia, un dominio único con etapas aporta el flujo. Para varios dominios o si faltan etapas se conserva la secuencia del perfil. Para ajustar la selección durante el trabajo usa `fh execute` con `action` igual a `domains`, el ID `work`, el `step` actual y la lista `domains`. Queda registrado sin cambiar la etapa ni reescribir el historial.

Con [los índices por carpeta](docs/domains.md#contexto-por-carpeta), `fh context` devuelve las guías asignadas y permite seleccionar una ruta concreta con `path`. Puedes acotar la lista. Pedir otra guía o una memoria se rechaza. `fh remember` es solo para la memoria general. Los límites se aplican en el CLI. El usuario local sigue controlando sus archivos, los permisos de los clientes y los cambios en la selección. El motor comprueba la presencia de evidencia declarada, sin evaluar la veracidad de esa declaración.

## Un encargo de diseño

Ejemplo con un perfil que tiene una etapa llamada «Bocetar». Al crear una plantilla, cada paso puede referenciar un ID de tu perfil o definir una etapa propia. Una plantilla nueva recibe otro nombre si cambia el contenido.

```sh
fh workflow add '{"name":"impresion","steps":["bocetar",{"label":"Entregar","tools":["PDF"],"extensions":["pdf"]}]}'
fh workflow list
fh execute '{"work":"P-1","action":"create","title":"Cartel","workflow":"impresion"}'
fh execute '{"work":"P-1","action":"start"}'
fh query '{"work":"P-1"}'
fh execute '{"work":"P-1","action":"complete","step":"bocetar","evidence":"Boceto aprobado en la revisión 2"}'
fh execute '{"work":"P-1","action":"artifact","step":"entregar","file":"cartel.pdf"}'
```

Ejecuta el último paso cuando exista un PDF bajo la carpeta donde creaste el encargo. Se comprueban ubicación, extensión y tamaño. El historial guarda el SHA-256 y el tamaño. La revisión visual sigue a cargo de una persona. El cierre local no envía archivos al cliente.

## Uso desde agentes

`fh help` detalla las acciones. Los comandos admiten un objeto JSON por stdin, recomendado para datos privados. Las herramientas por etapa orientan al agente y Foreman valida cada acción del flujo al ejecutarla. Las consultas devuelven JSON por stdout. Revisa también el código de salida y los errores en stderr. Evita secretos y datos de clientes en entradas, títulos y notas.

- `fh query '{}'` lista los trabajos. Con `work` muestra estado, etapa, herramientas, acciones disponibles, sugerencias e historial. Cada ID debe ser único en el perfil.
- `fh execute` valida la transición y registra resultado, duración, sesión cuando se conoce y evidencia. Las notas humanas se identifican como declaradas. Una acción fuera de orden se registra como bloqueada. Una segunda sesión que modifica el mismo trabajo obliga a consultar de nuevo.
- `decision` y `block` registran contexto sin avanzar. `reopen` permite volver a un paso anterior antes del cierre. Incluye `step`, `to` y `evidence`.
- `fh hook` recuerda en cada mensaje los encargos abiertos de la carpeta actual, con su etapa y acciones, o pide registrar el pedido si no hay ninguno. No necesita Git: compara con la carpeta donde se creó el encargo. Regístralo como hook `UserPromptSubmit` con `fh hook` en Claude Code y con `fh hook --codex` en Codex. Cuando recibe `prompt` y no hay encargos abiertos, sugiere dominios sin repetir el pedido. Con trabajos abiertos recuerda los dominios ya elegidos. Con los adaptadores nativos instalados y un único dominio claro, añade su guía al contexto del cliente habilitado. Las notas se consultan por separado. Un error del recordatorio no bloquea al cliente.
- Al abrir Codex o Claude directamente, sus permisos y hooks siguen a cargo del cliente. Para compartir el hilo, leer adjuntos y usar los MCP que ofrece la interfaz, abre [una sesión ACP de Foreman](docs/linear-acp.md#sesiones-nativas).

## Software opcional

Un perfil `software` puede escoger en `create` un `code` de A a G en lugar de su plantilla general. A es un ajuste pequeño, B un bug, C reglas, D y E cambios de pantalla, F una funcionalidad completa y G investigación. G no requiere PR. Los casos A–F observan el trabajo y el PR existentes.

1. Desde la raíz del proyecto, si hay `linear.json` con `team` y `project`, busca la tarjeta antes de crear. `fh linear` recibe `action:create`, `title`, `description`, `type` y `criteria` (2–5 textos) y prepara los argumentos de `save_issue` en Todo. Para iniciar recibe `action:start`, `work` y la lectura pendiente en `card`. Usa el conector autenticado para enviar los argumentos y releer. Pasa los campos `id`, `team`, `project` y `status` de esa lectura en `card` a cada `fh execute`. El CLI valida la concordancia de los campos aportados. El conector sigue siendo responsable de la autenticidad de la lectura.
2. El agente prepara el entorno. Ejecuta `workspace` dentro de la rama terminada en el ID en minúsculas y adjunta evidencia del entorno. La base predeterminada es `origin/development`. Foreman comprueba la rama y registra el ancestro común.
3. En B, C y F, usa `test` con `files` para las etapas `red` y `tests`. Ese adaptador requiere Node.js 24 o superior en el proyecto de destino. Úsalo solo en proyectos de confianza con pruebas de `node:test` compatibles con `--test-isolation=none`. Una aserción fallida permite avanzar en rojo. Un fallo de arranque, una prueba omitida o un archivo vacío requieren revisión. En verde incluye los archivos de la etapa roja. Se registra una huella de los cambios respecto de la base, incluidos archivos nuevos sin ignorar.
4. El contrato, la implementación y la revisión se documentan con `complete` y `evidence`. Tras la revisión, el agente publica por el flujo del proyecto. `sync` usa `gh` autenticado para consultar la rama, base, commit, referencia Closes y checks. El merge o cierre de GitHub determina el resultado. Linear mantiene sus automatizaciones de In Review y Done. `fh sync`, sin argumentos, cierra como Done o Canceled los trabajos cuyo PR ya se mergeó o cerró, aunque el worktree ya no exista. Puedes ejecutarlo con un timer.

## Memoria y mejora

El directorio privado predeterminado es `~/.local/share/foreman-harness`, o `$XDG_DATA_HOME/foreman-harness`. Puedes elegir otro directorio dedicado fuera de Git con `FH_HOME` absoluto. Usa permisos 0700 para la carpeta y 0600 para archivos de datos. El índice `brain/MEMORY.md` enlaza cinco secciones con sus propios índices. Las carpetas son `contextos`, `proyectos`, `decisiones`, `tecnicas` y `forma-de-trabajo`.

```sh
fh remember '{"section":"decisiones","title":"Formato de entrega","note":"Entregar el cartel en PDF."}'
fh brain check
```

Con `section` o `title`, Foreman crea una nota fechada y la enlaza desde la sección. Con solo `note` agrega una línea al índice principal. `fh brain check` detecta índices ausentes, enlaces rotos y notas sin enlazar. Una nota suelta genera un aviso en `doctor` y se conserva al reinstalar.

Si seleccionas otra carpeta de memoria local con `brainPath`, su índice queda conectado para lectura y sigue utilizando su propio mecanismo de guardado. En ese caso `fh brain check` verifica solo la presencia de `MEMORY.md`. Ningún comando del núcleo publica memoria.

```sh
fh skill create '{"name":"revisar-cartel","description":"Revisar artes finales antes de imprimir un cartel.","steps":["Compara el tamaño con la orden.","Verifica el sangrado y las fuentes."]}'
# Prepara primero los ejemplos descritos en docs/evals.md
fh eval --trial < casos-cartel.json
fh skill link '{"name":"revisar-cartel"}'
fh improve
```

Una misma acción bloqueada o fallida en la misma etapa de dos trabajos distintos genera una propuesta local. Al probar, aprobar y enlazar la propuesta aparece una pauta preventiva para el cliente seleccionado. La siguiente ejecución registra la sugerencia disponible y el resultado. Las propuestas usan instrucciones predefinidas, sin copiar los errores. Lee el archivo indicado por `fh improve` y comprueba la mejora con [una prueba por cliente](docs/evals.md) antes de usar `fh skill adopt` con su `name`. El enlace a los clientes se pide por separado con `fh skill link`. Las skills existentes se conservan.

### Memoria y permisos por dominio

Cada dominio tiene una carpeta propia. Pueden participar varios clientes en el mismo dominio y varios dominios en un encargo. Las guías se leen al pedir `fh context`. La memoria requiere otra solicitud explícita para cada dominio asignado al trabajo en curso.

```text
<directorio privado>/
├── profile.json
├── flow.sqlite
├── brain/                    memoria general, o carpeta local separada por brainPath
├── domains/<id>/
│   ├── domain.json           clasificación y etapas
│   ├── GUIDE.md              instrucciones a pedido
│   ├── policy.json           permisos de memoria y herramientas
│   ├── models.json           asignaciones por cliente y tarea
│   ├── hooks.json            controles de entrada
│   ├── skills/               instrucciones de las herramientas
│   ├── evals.json            casos de ejemplo
│   ├── proposals/            propuestas locales, al recibir la primera
│   └── brain/MEMORY.md       conocimiento confirmado de ese dominio
├── skills/                   skills instaladas por el motor
├── skill-drafts/             propuestas que requieren revisión
└── evaluation.json           último informe semanal
```

Ejemplo de política privada para permitir lectura y propuestas de los dos clientes y pedir confirmación adicional al aprobar desde la terminal.

```json
{
  "memory": {
    "readers": ["cli", "codex", "claude"],
    "proposers": ["cli", "codex", "claude"],
    "writers": ["cli"],
    "confirmCli": true
  },
  "tools": []
}
```

Las plantillas instalan esas listas sin el campo opcional `confirmCli`. Con `true`, la terminal muestra la propuesta y pide escribir un código breve antes de añadirla. Sin ese campo, el permiso de escritura permite automatizar la aprobación. La categoría del cliente se deduce de `CODEX_THREAD_ID`, `CLAUDE_CODE_SESSION_ID` o `CLAUDECODE`. Sin esas variables la categoría es `cli`. Esta clasificación es operativa y no autentica a una persona. Un proceso con los mismos permisos del usuario puede actuar fuera del CLI. No concedas acceso directo a las carpetas privadas a ejecutores que no controles.

Con el trabajo `P-2` del ejemplo anterior, prueba una propuesta de Finanzas y revisa su contenido antes de aprobar.

```sh
printf '%s\n' '{"work":"P-2","domain":"finance","note":"Registrar la moneda junto a cada importe."}' | fh memory propose
fh memory read '{"work":"P-2","domain":"finance"}'
fh memory approve '{"work":"P-2","domain":"finance","id":"REEMPLAZA_CON_EL_ID_DEVUELTO"}'
fh memory read '{"work":"P-2","domain":"finance"}'
```

Para un flujo concreto, pasa el mismo `path` a `read` y a `propose`. Por ejemplo, `finance/cierre` selecciona solo la memoria de la carpeta de cierre si existe en el [mapa del dominio](docs/domains.md). Sin ese campo se usa la memoria común de Finanzas.

La propuesta permanece en el directorio privado. Aprobar dos veces no duplica el contenido. Una política ausente o inválida bloquea el acceso. Tras actualizar, repite `fh domain init` para cada dominio antiguo. También repara dominios personalizados que conservan su manifiesto y su guía. El diagnóstico marca las políticas dañadas para que puedas revisarlas. Las notas y el perfil se guardan solo en esta máquina. Planifica un respaldo privado si perder el disco es un riesgo.

### Cómo saber si una mejora funciona

`fh eval` agrupa los últimos siete días por dominio, acción y etapa. Compara con los siete días anteriores. Los encargos sin dominio se agrupan en `_general`. Para cada grupo, `firstPassRate` es la cantidad de trabajos cuyo primer intento salió bien dividida por la cantidad de trabajos con intentos en la ventana. Tres reintentos de un trabajo cuentan como un trabajo. Dos trabajos distintos con fallos o bloqueos sugieren revisión.

- **Flujo y skills.** El informe compara primeros intentos con y sin una sugerencia registrada, revisa la estructura de las skills locales y señala regresiones. La diferencia es observacional. Puede cambiar porque variaron las tareas. Un archivo válido no demuestra que la instrucción mejore resultados.
- **Hooks y herramientas.** Se prueba el formato del recordatorio de Codex y de Claude con un encargo ficticio. El campo `adapters` indica qué falta en cada cliente habilitado. Comprueba la configuración de `UserPromptSubmit`, los [hooks compartidos declarados](docs/linear-acp.md#hooks-compartidos) y los adaptadores ACP instalados. Es una inspección estática. Para comprobar que los clientes cargan las reglas hay que abrirlos. Cada especialidad autorizada ejecuta [casos locales con salidas conocidas](docs/domains.md#skills-controles-y-evaluación). La prueba de `count-bytes` usa OpenShell si está autorizado. Una política defectuosa se informa sin detener las demás.
- **Decisión.** Reproduce el fallo con un caso pequeño. Si el resultado esperado es exacto, usa una herramienta o una validación. Si se repite un procedimiento que requiere criterio, prueba una skill. Un hook sirve cuando la comprobación depende de un evento del cliente. Prueba el cambio con el mismo caso y con otro que antes funcionaba. Si falla, conserva la versión anterior y ajusta el borrador. Retira una pieza solo tras comprobar que no empeora los casos que cubría.

`fh eval --weekly` reemplaza el informe local de forma atómica, con permisos 0600. Repite con modelos las [pruebas registradas](docs/evals.md), actualiza los índices y ajusta las ayudas según el resultado de cada cliente. Solo gestiona los enlaces de skills que ya publicaste con Foreman. El historial de trabajo puede contener las evidencias que declaraste. Las operaciones de memoria y de herramientas registran metadatos sin copiar sus entradas al evento. Los informes agregados omiten notas, identificadores de encargo, argumentos y errores libres.

Para habilitar el diagnóstico en Linux con systemd de usuario y la ubicación predeterminada de `fh`, ejecuta desde el repositorio lo siguiente. Si usas un `FH_HOME` personalizado, configura esa variable también en la unidad de usuario.

```sh
mkdir -p ~/.config/systemd/user
install -m 600 systemd/fh-eval.service systemd/fh-eval.timer ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now fh-eval.timer
systemctl --user start fh-eval.service
systemctl --user list-timers fh-eval.timer
```

## Contribuir al soporte de Windows y macOS

Hay dos adaptaciones pendientes. Puedes elegir una y abrir un [pull request a `main`](https://github.com/WDCPrado/foreman-harness/compare). Si encuentras algo que ya funciona, incluye la prueba que lo demuestra.

- [ ] **Windows nativo.** Haz que `fh` se pueda ejecutar desde PowerShell sin depender de WSL. Revisa las rutas con espacios, los permisos del directorio privado y los enlaces de las skills.
- [ ] **macOS.** Comprueba la instalación desde una sesión nueva de zsh. Revisa que `fh` esté en el PATH y que funcionen las rutas de datos, los permisos y los enlaces de las skills.

Para empezar, consulta [el instalador](src/setup.rs), [Obsidian](src/obsidian.rs), [el almacenamiento](src/private.rs), [los enlaces de las skills](src/skills.rs) y [el CLI](src/main.rs).

### Cómo probar la adaptación

1. Instala Foreman en el sistema elegido con un perfil de prueba. Ejecuta `fh setup` y `fh doctor`.
2. Abre otra terminal, crea un trabajo con `fh execute` y recupera su estado con `fh query`. Repite la instalación y comprueba que conserva el perfil y el historial.
3. Verifica que la memoria quede fuera de Git y que el asistente elegido reconozca la skill `foreman`.
4. Ejecuta `cargo test --locked` y actualiza el prompt y las instrucciones de instalación para esa plataforma.

Incluye en el PR las versiones del sistema y de Rust, la terminal y el asistente que usaste, los resultados de las pruebas y cualquier limitación pendiente. Omite los datos de tu perfil y de tu memoria.
