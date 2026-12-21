# Aislar una herramienta con NVIDIA OpenShell

Foreman decide qué herramientas acepta un dominio. [NVIDIA OpenShell](https://docs.nvidia.com/openshell/) ejecuta la operación autorizada dentro de un entorno desechable. La memoria, los guiones de prueba y la evaluación siguen en la máquina de Foreman.

Esta integración es opcional. El motor funciona sin Docker ni OpenShell para gestionar encargos, guías y memoria. Si falta el aislamiento, `fh run` rechaza `count-bytes`. Nunca intenta el mismo comando directamente en el host. Las [herramientas de dominio](domains.md) son funciones de Rust con controles propios y funcionan sin OpenShell.

## Alcance comprobado

La primera herramienta registrada, `count-bytes`, cuenta los bytes UTF-8 de un texto de hasta 64 KiB. Es una prueba de extremo a extremo que tiene una respuesta exacta. Foreman compara el resultado con el tamaño que calcula en Rust.

1. El CLI comprueba que el trabajo esté en curso, tenga asignado ese dominio y la política autorice la herramienta. Rechaza argumentos adicionales, incluido un comando alternativo.
2. El adaptador valida el ejecutable contra la huella fijada en [sandbox.rs](../src/sandbox.rs) y exige un gateway local llamado `foreman` con mTLS en `https://127.0.0.1:17670`. Al iniciar el cliente solo pasa `HOME` y un `PATH` acotado.
3. Solicita una imagen de BusyBox fijada por digest. La [política](../src/openshell.yaml) exige Landlock, UID y GID 1500, rutas de lectura explícitas, escritura en `/tmp` y ninguna regla de salida a la red. El gateway necesita descargar imágenes durante el aprovisionamiento. El encargo no monta la carpeta de trabajo ni la memoria.
4. Ejecuta `/bin/wc -c` sin cargar perfiles, sin proveedores automáticos y con el texto por entrada estándar. El motor pide eliminar el entorno también ante error. Si falla la limpieza, conserva el nombre en el mensaje de error para recuperarlo.
5. El evento de Foreman registra operación, trabajo, dominio autorizado, etapa, cliente, duración y resultado. No añade texto de entrada ni salida al historial.

El gateway y Docker forman parte de la base de confianza de esta máquina. Otros programas con tus permisos de usuario pueden acceder al sistema por su cuenta. El adaptador solo aísla las llamadas a `fh run`. No encierra por sí mismo al asistente, a los hooks, a las pruebas del proyecto ni a un conector MCP.

## Instalación local probada

Linux x86_64, Docker en funcionamiento, Landlock, systemd de usuario, `curl`, `tar` y `sha256sum`. Esta versión del adaptador usa los tres artefactos de [OpenShell v0.1.12](https://github.com/ai-openshell/openshell/releases/tag/v0.1.12). Las [instrucciones generales de NVIDIA](https://docs.nvidia.com/openshell/latest/about/installation.md) describen otras distribuciones. Para actualizar, verifica los artefactos oficiales, cambia la huella fijada en el adaptador y repite las pruebas. Un binario distinto queda bloqueado.

Desde la raíz del proyecto, en una cuenta sin otra instalación de OpenShell ni servicio en el mismo puerto, ejecuta en Bash el siguiente bloque. Conserva una instalación existente y revisa sus rutas antes de adaptar estos pasos.

```bash
(
  set -eu
  umask 077
  docker info >/dev/null
  base="$HOME/.local/libexec/foreman-openshell"
  test ! -e "$base"
  test ! -e "$HOME/.local/bin/openshell"
  test ! -e "$HOME/.config/openshell"
  test ! -e "$HOME/.config/systemd/user/fh-openshell.service"
  dir="$(mktemp -d)"
  url=https://github.com/ai-openshell/openshell/releases/download/v0.1.12
  (
    cd "$dir"
    for file in openshell-x86_64-unknown-linux-musl.tar.gz \
                openshell-gateway-x86_64-unknown-linux-gnu.tar.gz \
                openshell-driver-docker-x86_64-unknown-linux-gnu.tar.gz
    do
      curl -fsSL "$url/$file" -o "$file"
    done
    sha256sum -c <<'SHA'
c7a405a031cd2900d04a6489980a01653b6adac003b821dba0d5cc0e46240b5d  openshell-x86_64-unknown-linux-musl.tar.gz
7bc66d05fce1f374f5d1b3a03b85ffb3feeb89a90c3caec60fed597b7577b6b5  openshell-gateway-x86_64-unknown-linux-gnu.tar.gz
ac78851c1913aebde0fa952266f8cdd77515b67941ed3abaa165e81fd4733efc  openshell-driver-docker-x86_64-unknown-linux-gnu.tar.gz
SHA
    for file in *.tar.gz; do tar -xzf "$file"; done
    mkdir -p "$base" "$HOME/.local/bin" "$HOME/.config/systemd/user"
    install -m 755 openshell openshell-gateway openshell-driver-docker "$base/"
    ln -s "$base/openshell" "$HOME/.local/bin/openshell"
  )
  install -m 600 systemd/fh-openshell.service "$HOME/.config/systemd/user/"
  systemctl --user daemon-reload
  systemctl --user enable --now fh-openshell.service
  "$HOME/.local/bin/openshell" gateway add --name foreman --local https://127.0.0.1:17670
)
openshell status
```

Comprueba que el estado muestre `Connected` y `Authenticated (mTLS transport)`. El primer inicio puede tardar unos segundos. Si falla, revisa `journalctl --user -u fh-openshell.service -n 30`. No compartas certificados, claves ni logs privados. La unidad se inicia con el gestor de usuario. Dejar el equipo encendido no garantiza que ese gestor sobreviva al cierre de sesión.

## Prueba con un permiso explícito

Usa un ID libre. Empieza con una instalación de Software sin herramientas autorizadas.

```sh
fh domain init '{"id":"software"}'
fh execute '{"action":"create","work":"CHECK-1","title":"Comprobar aislamiento","domains":["software"]}'
fh execute '{"action":"start","work":"CHECK-1"}'
printf '%s\n' '{"work":"CHECK-1","domain":"software","tool":"count-bytes","input":{"text":"café"}}' | fh run
```

La primera ejecución debe devolver `Herramienta no autorizada`. En el directorio privado, edita únicamente la lista `tools` de `domains/software/policy.json` para incluir `"count-bytes"`. Conserva sus permisos 0600 y las reglas de memoria. Repite el último comando. Debe devolver `"bytes": 5` y `"sandbox": "openshell"`. Los ejemplos solo usan texto ficticio. Para datos sensibles usa un productor local que escriba directamente en la entrada estándar sin pegar el contenido en el historial.

```sh
fh eval
openshell sandbox list
```

El informe debe indicar dos pruebas superadas, una cadena vacía y una cadena multibyte. La eliminación puede tardar unos segundos. Si el motor avisa que no pudo confirmarla, comprueba el nombre exacto en la lista y usa `openshell sandbox delete NOMBRE` solo para ese entorno. Para retirar el permiso quita `count-bytes` de la lista. El servicio se puede detener con `systemctl --user disable --now fh-openshell.service`.

## Añadir otra herramienta

Registra el identificador y la validación de sus entradas en el adaptador de Rust. Fija el ejecutable y sus argumentos, define los permisos mínimos y añade casos con salida conocida, fallo y denegación. Comprueba que la limpieza y la privacidad se conservan. Solo después habilítala en la política del dominio. Escribir un nombre nuevo en el JSON de permisos nunca instala ni ejecuta código.
