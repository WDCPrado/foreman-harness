"""Edición local de agentes. Sin servidor, CLI ni dependencias externas."""
import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import tomllib
import uuid


_LABELS = {"asistente": "Asistente", "implementador": "Implementador",
           "revisor": "Revisor", "test-creator": "Creador de pruebas"}
_TOKEN = re.compile(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}\Z")
_LIMIT = 2 * 1024 * 1024


def _public(function):
    def call(*args, **kwargs):
        try:
            return function(*args, **kwargs)
        except PermissionError:
            raise PermissionError("No se permite acceder al agente.") from None
        except (OSError, ValueError, TypeError, KeyError, AttributeError, UnicodeError):
            raise ValueError("No se pudo completar el cambio; revisa los valores y recarga el panel.") from None
    return call


def _token(value):
    if not isinstance(value, str) or not _TOKEN.fullmatch(value) or value in (".", ".."):
        raise ValueError()
    return value


def _name(roles, role, client):
    if role not in _LABELS or client not in ("claude", "codex"):
        raise ValueError()
    name = _token(roles[role][client])
    return name + (".md" if client == "claude" else ".toml")


@contextlib.contextmanager
def _directory(home, parts):
    """Abre cada componente sin seguir enlaces, también en los antecesores."""
    home = Path(home)
    if not home.is_absolute() or ".." in home.parts:
        raise ValueError()
    fd = os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    try:
        for component in (*home.parts[1:], *parts):
            new = os.open(component, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=fd)
            os.close(fd)
            fd = new
        yield fd
    finally:
        os.close(fd)


def _read(fd, name):
    handle = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=fd)
    try:
        info = os.fstat(handle)
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_size > _LIMIT:
            raise ValueError()
        with os.fdopen(handle, "rb", closefd=False) as stream:
            data = stream.read(_LIMIT + 1)
        if len(data) > _LIMIT:
            raise ValueError()
        return data, info
    finally:
        os.close(handle)


def _revision(data):
    return hashlib.sha256(data).hexdigest()


def _parse(data, client):
    text = data.decode("utf-8")
    lines = text.splitlines(keepends=True)
    fields = {}
    values = {}
    if client == "claude":
        if not lines or lines[0].rstrip(" \t\r\n") != "---":
            raise ValueError()
        end = next((i for i in range(1, len(lines)) if lines[i].rstrip(" \t\r\n") == "---"), None)
        if end is None:
            raise ValueError()
        for i in range(1, end):
            match = re.match(r"^(model|effort)\s*:\s*(.*?)\s*$", lines[i])
            if match:
                key, value = match.groups()
                if key in fields:
                    raise ValueError()
                if value.startswith('"'):
                    value = json.loads(value)
                elif value.startswith("'") and value.endswith("'"):
                    value = value[1:-1].replace("''", "'")
                else:
                    value = value.split(" #", 1)[0].strip()
                fields[key] = i
                values[key] = _token(value)
        insertion = end
    else:
        parsed = tomllib.loads(text)
        insertion = 0
        for i, line in enumerate(lines):
            match = re.match(r'^\s*(model|model_reasoning_effort)\s*=', line)
            table = line.lstrip().startswith("[")
            if not match and not table:
                continue
            # A parseable prefix guarantees this is outside a multiline string.
            try:
                tomllib.loads("".join(lines[:i]))
            except tomllib.TOMLDecodeError:
                continue
            if table:
                break
            if match:
                key = match.group(1)
                # Only scalar, single-line assignments are supported.
                single = tomllib.loads(line)
                value = single[key]
                fields[key] = i
                values[key] = _token(value)
        for key in ("model", "model_reasoning_effort"):
            if key in parsed and key not in fields:
                raise ValueError()
    effort_key = "effort" if client == "claude" else "model_reasoning_effort"
    return lines, fields, insertion, values.get("model", "inherit"), values.get(effort_key, "inherit")


def _render(data, client, model, effort):
    lines, fields, insertion, old_model, old_effort = _parse(data, client)
    newline = "\r\n" if b"\r\n" in data else "\n"
    targets = {"model": model, "effort" if client == "claude" else "model_reasoning_effort": effort}
    current = dict(zip(targets, (old_model, old_effort)))
    edits, added = {}, []
    for key, value in targets.items():
        if value == current[key]:
            continue
        keep = value != "inherit" or (client == "claude" and key == "model")
        line = ((f"{key}: {value}" if client == "claude" else f"{key} = {json.dumps(value)}") + newline) if keep else ""
        if key in fields:
            edits[fields[key]] = line
        elif line:
            added.append(line)
    result = []
    for i in range(len(lines) + 1):
        if i == insertion:
            result.extend(added)
        if i < len(lines):
            result.append(edits.get(i, lines[i]))
    output = "".join(result).encode("utf-8")
    _parse(output, client)
    return output


@_public
def snapshot(home, roles, models):
    agents = []
    for role, clients in roles.items():
        for client in clients:
            name = _name(roles, role, client)
            try:
                with _directory(home, ("." + client, "agents")) as fd:
                    data, _ = _read(fd, name)
            except FileNotFoundError:
                continue
            _, _, _, model, effort = _parse(data, client)
            agents.append({"role": role, "client": client, "label": _LABELS[role],
                           "name": name.rsplit(".", 1)[0], "model": model,
                           "effort": effort, "revision": _revision(data)})
    return {"agents": agents, "models": models}


def _validate(models, client, model, effort):
    _token(model)
    _token(effort)
    entries = models[client]
    selected = entries if model == "inherit" else [entry for entry in entries if entry["id"] == model]
    if not selected or (effort != "inherit" and not any(effort in entry["efforts"] for entry in selected)):
        raise ValueError()


def _stage(fd, data, mode):
    name = ".agent-panel-" + uuid.uuid4().hex
    handle = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=fd)
    try:
        with os.fdopen(handle, "wb", closefd=False) as stream:
            stream.write(data)
            stream.flush()
            os.fchmod(handle, stat.S_IMODE(mode))
            os.fsync(handle)
    except BaseException:
        os.unlink(name, dir_fd=fd)
        raise
    finally:
        os.close(handle)
    return name


def _same(fd, name, data, info):
    current, status = _read(fd, name)
    if current != data or (status.st_ino, status.st_dev, status.st_mtime_ns, status.st_ctime_ns) != (info.st_ino, info.st_dev, info.st_mtime_ns, info.st_ctime_ns):
        raise ValueError()


@_public
def update(home, roles, models, change):
    if not isinstance(change, dict) or set(change) != {"role", "client", "model", "effort", "revision"}:
        raise ValueError()
    role, client = change["role"], change["client"]
    name = _name(roles, role, client)
    _validate(models, client, change["model"], change["effort"])
    if not isinstance(change["revision"], str):
        raise ValueError()
    with contextlib.ExitStack() as stack:
        fd = stack.enter_context(_directory(home, ("." + client, "agents")))
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        data, info = _read(fd, name)
        if _revision(data) != change["revision"]:
            raise ValueError()
        output = _render(data, client, change["model"], change["effort"])
        destinations = [(fd, data, info)]
        try:
            mirror = stack.enter_context(_directory(home, ("Projects", "harness", "local-claude-setup" if client == "claude" else "codex-local-setup", "agents")))
        except FileNotFoundError:
            mirror = None
        if mirror is not None:
            fcntl.flock(mirror, fcntl.LOCK_EX | fcntl.LOCK_NB)
            mirrored, mirror_info = _read(mirror, name)
            if mirrored != data:
                raise ValueError()
            destinations.append((mirror, mirrored, mirror_info))
        staged, committed = [], []
        try:
            for directory, original, status in destinations:
                staged.append((directory, _stage(directory, output, status.st_mode)))
            for directory, original, status in destinations:
                _same(directory, name, original, status)
            for (directory, temporary), (_, original, status) in zip(staged, destinations):
                _same(directory, name, original, status)
                os.replace(temporary, name, src_dir_fd=directory, dst_dir_fd=directory)
                committed.append((directory, original, status))
                os.fsync(directory)
        except BaseException:
            for directory, original, status in reversed(committed):
                current, _ = _read(directory, name)
                if current == output:
                    rollback = _stage(directory, original, status.st_mode)
                    try:
                        os.replace(rollback, name, src_dir_fd=directory, dst_dir_fd=directory)
                        os.fsync(directory)
                    finally:
                        try:
                            os.unlink(rollback, dir_fd=directory)
                        except FileNotFoundError:
                            pass
            raise
        finally:
            for directory, temporary in staged:
                try:
                    os.unlink(temporary, dir_fd=directory)
                except FileNotFoundError:
                    pass
    return snapshot(home, roles, models)
