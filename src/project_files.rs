//! Local project files only. The caller owns policy, active-session checks and ACP consent.
//! Linux openat2 pins relative paths without links or mount crossings (no fallback).
//! Preview inspects metadata only; hashes and existing contents are checked after consent.
//! Edits reject all xattrs/ACLs instead of silently dropping them. Replacement exchanges
//! inodes and validates the displaced original. A detected race leaves BOTH versions:
//! the destination and a private `home/recovery/.fh-displaced-*` file, never an
//! automatic rollback over another writer. Clean replacements retain the displaced
//! base too: recovery files require explicit human cleanup, never automatic deletion.
//! Errors intentionally expose no local paths.
//! This is not a transaction against hostile renames or writers holding old descriptors;
//! a crash after exchange may also leave a displaced file. Keep the project trusted.
use crate::safe::Publication;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, Metadata},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::Path,
};

const MAX_TEXT: usize = 64 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_SCAN: usize = 4096;
const DENIED: &str = "Operación de archivos rechazada";

/// Describe the requested operation using syntax and metadata only, before consent.
pub fn preview(root: &Path, tool: &str, input: &Value) -> Result<String> {
    guarded(|| {
        let request = Request::parse(tool, input)?;
        let project = Project::open(root)?;
        project.validate(&request)?;
        Ok(match request.text {
            Some(text) => format!(
                "write-file {}\nContenido propuesto (JSON):\n{}\nBase sha256: {}",
                json!(request.path),
                json!(text),
                input["sha256"]
            ),
            None => format!("{} {}", tool, json!(request.path)),
        })
    })
}

/// Execute only after the caller has obtained explicit consent for this exact input.
/// `home` must already exist, be canonical, owned by this uid with mode 0700,
/// outside Git and disjoint from the project. Writes create/use `home/recovery`
/// (0700) on the same filesystem; no cross-device fallback or automatic cleanup.
pub fn execute_checked(
    root: &Path,
    tool: &str,
    input: &Value,
    home: &Path,
    publication: &mut Publication<'_>,
) -> Result<Value> {
    guarded(|| {
        let request = Request::parse(tool, input)?;
        let project = Project::open(root)?;
        match tool {
            "list-files" => project.list(request.path),
            "read-file" => {
                let (parent, name) = project.parent(request.path)?;
                let (text, _) = read_text(&parent, &name)?;
                Ok(json!({"sha256": digest(&text), "text": text}))
            }
            "write-file" => {
                let recovery = recovery_directory(root, home)?;
                project.write(&request, &recovery, publication)
            }
            _ => bail!(DENIED),
        }
    })
}

// Do not leak absolute paths, OS errors, rejected contents or credential fragments.
// Solo la vista previa de una lectura con ruta válida distingue estos casos.
// El resto, incluidos enlaces, metadatos inseguros y secretos, falla cerrado.
#[derive(Debug)]
pub enum ReadIssue {
    Missing,
    TooLarge,
}
impl std::fmt::Display for ReadIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(DENIED)
    }
}
impl std::error::Error for ReadIssue {}

fn guarded<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    operation().map_err(|e| {
        if e.is::<ReadIssue>() {
            e
        } else {
            anyhow::anyhow!(DENIED)
        }
    })
}

struct Request<'a> {
    tool: &'a str,
    path: &'a str,
    text: Option<&'a str>,
    base: Option<&'a str>,
}
impl<'a> Request<'a> {
    fn parse(tool: &'a str, input: &'a Value) -> Result<Self> {
        ensure!(
            matches!(tool, "list-files" | "read-file" | "write-file"),
            DENIED
        );
        let object = input.as_object().ok_or_else(|| anyhow::anyhow!(DENIED))?;
        let keys: &[&str] = if tool == "write-file" {
            &["path", "text", "sha256"]
        } else {
            &["path"]
        };
        ensure!(
            object.len() == keys.len() && keys.iter().all(|key| object.contains_key(*key)),
            DENIED
        );
        let path = input["path"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!(DENIED))?;
        ensure!(path.len() <= 4096, DENIED);
        ensure!(
            (path == "." && tool == "list-files") || valid_path(path),
            DENIED
        );
        let (text, base) = if tool == "write-file" {
            let text = input["text"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!(DENIED))?;
            check_text(text)?;
            let base = if input["sha256"].is_null() {
                None
            } else {
                let hash = input["sha256"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!(DENIED))?;
                ensure!(
                    hash.len() == 64
                        && hash
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                    DENIED
                );
                Some(hash)
            };
            (Some(text), base)
        } else {
            (None, None)
        };
        Ok(Self {
            tool,
            path,
            text,
            base,
        })
    }
}

fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.split('/').all(allowed_name)
}

// Deliberately conservative: configuration, memory, runtime and credential paths
// are not part of this adapter's editable project surface (including Foreman's).
fn allowed_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.len() > 255
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("");
    let reserved = [
        "memory",
        "memory_tests",
        "brain",
        "domain_memory",
        "engine",
        "motor",
        "settings",
        "config",
        "configuration",
        "credentials",
        "credential",
        "secrets",
        "secret",
        "private",
        "policy",
        "profile",
        "flow",
        "safe",
        "sandbox",
        "setup",
        "domains",
        "evaluation",
        "skills",
        "obsidian",
        "workflows",
        "software",
        "project_files",
        "acp",
        "foreman",
        "foreman-harness",
        "foreman-brain",
        "node_modules",
        "target",
        "vendor",
        "proc",
        "sys",
        "dev",
        "run",
        "etc",
        "home",
        "root",
        "auth",
        "state",
        "runtime",
        "notes",
        "notas",
        "keys",
        "id_dsa",
        "id_ecdsa",
        "id_rsa",
        "id_ed25519",
        "known_hosts",
        "authorized_keys",
        "netrc",
        "keychain",
    ];
    !reserved.contains(&stem)
        && !stem.split(['-', '_']).any(|part| reserved.contains(&part))
        && !lower.contains("secret")
        && !lower.contains("credential")
        && !lower.contains("password")
        && !lower.contains("token")
        && !lower.split(['.', '-', '_']).any(|part| part == "env")
        && ![
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".keystore",
            ".sqlite",
            ".db",
            ".env",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn check_text(text: &str) -> Result<()> {
    ensure!(text.len() <= MAX_TEXT, DENIED);
    check_content(text)
}

pub fn check_content(text: &str) -> Result<()> {
    ensure!(
        !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')),
        DENIED
    );
    check_sensitive(text)
}

pub fn check_sensitive(text: &str) -> Result<()> {
    let lower = text.to_ascii_lowercase();
    ensure!(
        ![
            "private key",
            "openssh private",
            "password",
            "passwd",
            "secret",
            "credential",
            "api_key",
            "apikey",
            "api-key",
            "token",
            "sk-",
            "access_token",
            "access-token",
            "authorization:",
            "bearer ",
            "ghp_",
            "github_pat_",
            "sk-proj-",
            "sk-ant-",
            "akia"
        ]
        .iter()
        .any(|s| lower.contains(s)),
        DENIED
    );
    // Reject URL userinfo, regardless of scheme or variable name. Deliberately
    // conservative (also rejects user-only URLs); percent-encoded userinfo included.
    ensure!(
        !lower.split("://").skip(1).any(|tail| {
            let authority = tail
                .split(['/', '?', '#', '\n', '\r', '\t', ' ', '\"'])
                .next()
                .unwrap_or("");
            authority.contains('@') || authority.contains("%40")
        }),
        DENIED
    );
    Ok(())
}
fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn open_root_at(parent: &File, name: &str, flags: i32) -> Result<File> {
    let name = CString::new(name)?;
    // SAFETY: valid C string, live directory descriptor, owned returned descriptor.
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}
// Linux >=5.6 is required. Fail closed when openat2 or its resolution flags
// are unavailable; st_dev cannot detect same-filesystem bind mounts.
fn open_at(parent: &File, name: &str, flags: i32) -> Result<File> {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    let name = CString::new(name)?;
    let nonblock = if flags & libc::O_PATH == 0 {
        libc::O_NONBLOCK
    } else {
        0
    };
    let how = OpenHow {
        flags: (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | nonblock) as u64,
        mode: 0,
        resolve: 0x01 | 0x04 | 0x08, // NO_XDEV | NO_SYMLINKS | BENEATH
    };
    // SAFETY: live descriptor and valid C string/struct pointers and size.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent.as_raw_fd(),
            name.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_fd(fd as i32) })
}

fn no_xattrs(file: &File) -> Result<()> {
    // SAFETY: size zero queries the required length; no memory is dereferenced.
    let size = unsafe { libc::flistxattr(file.as_raw_fd(), std::ptr::null_mut(), 0) };
    ensure!(size == 0, DENIED); // includes POSIX ACLs, capabilities, labels, errors
    Ok(())
}

fn exchange(recovery: &File, a: &str, parent: &File, b: &str) -> Result<()> {
    let a = CString::new(a)?;
    let b = CString::new(b)?;
    // SAFETY: live directory descriptor, valid C strings; neither path is followed.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            recovery.as_raw_fd(),
            a.as_ptr(),
            parent.as_raw_fd(),
            b.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    ensure!(result == 0, DENIED);
    Ok(())
}

// Recovery is deliberately explicit; never discover or read real account state.
fn recovery_directory(root: &Path, home: &Path) -> Result<File> {
    ensure!(
        home.is_absolute() && home.canonicalize()?.as_os_str() == home.as_os_str(),
        DENIED
    );
    ensure!(!home.starts_with(root) && !root.starts_with(home), DENIED);
    let mut dir = File::open("/")?;
    no_git_ancestor(&dir)?;
    for component in home.components().skip(1) {
        let name = component
            .as_os_str()
            .to_str()
            .ok_or_else(|| anyhow::anyhow!(DENIED))?;
        dir = open_root_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        no_git_ancestor(&dir)?;
    }
    no_nested_git(&dir)?; // FH_HOME rejects even an empty .git marker.
    private_dir(&dir)?;
    let name = CString::new("recovery")?;
    // SAFETY: live directory descriptor and NUL-terminated literal.
    let created = unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700) };
    if created != 0 {
        ensure!(
            std::io::Error::last_os_error().kind() == std::io::ErrorKind::AlreadyExists,
            DENIED
        );
    }
    let recovery = open_at(&dir, "recovery", libc::O_RDONLY | libc::O_DIRECTORY)?;
    private_dir(&recovery)?;
    no_nested_git(&recovery)?;
    dir.sync_all()?;
    Ok(recovery)
}
// Match private storage's ancestor rule: a .git file or .git/HEAD
// denotes a repository. Empty ancestor markers may be synthetic mounts, but
// symlinks and special files never receive that exception.
fn no_git_ancestor(dir: &File) -> Result<()> {
    if let Some(marker) = stat_at(dir, ".git")? {
        ensure!(marker.st_mode & libc::S_IFMT == libc::S_IFDIR, DENIED);
        let git = open_root_at(dir, ".git", libc::O_RDONLY | libc::O_DIRECTORY)?;
        let meta = git.metadata()?;
        ensure!(
            meta.ino() == marker.st_ino && meta.dev() == marker.st_dev,
            DENIED
        );
        ensure!(stat_at(&git, "HEAD")?.is_none(), DENIED);
    }
    Ok(())
}
fn private_dir(dir: &File) -> Result<()> {
    let meta = dir.metadata()?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o7777 == 0o700 && meta.uid() == unsafe { libc::geteuid() },
        DENIED
    );
    no_xattrs(dir)
}

#[cfg(test)]
type CommitHook = Option<(&'static str, Box<dyn FnOnce()>)>;
#[cfg(test)]
thread_local! {
    static COMMIT_HOOK: std::cell::RefCell<CommitHook> = std::cell::RefCell::new(None);
}
#[cfg(test)]
pub(crate) fn on_commit(phase: &'static str, f: impl FnOnce() + 'static) {
    COMMIT_HOOK.with(|slot| *slot.borrow_mut() = Some((phase, Box::new(f))));
}
#[cfg(test)]
pub(crate) fn commit_hook(phase: &str) {
    let hook = COMMIT_HOOK.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|(name, _)| *name == phase) {
            slot.take()
        } else {
            None
        }
    });
    if let Some((_, hook)) = hook {
        hook();
    }
}

fn stat_at(parent: &File, name: &str) -> Result<Option<libc::stat>> {
    let name = CString::new(name)?;
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: initialized on success; pointers and descriptor remain live.
    let result = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        return Ok(Some(unsafe { stat.assume_init() }));
    }
    let error = std::io::Error::last_os_error();
    if error.kind() == std::io::ErrorKind::NotFound {
        Ok(None)
    } else {
        Err(error.into())
    }
}
fn no_nested_git(dir: &File) -> Result<()> {
    ensure!(stat_at(dir, ".git")?.is_none(), DENIED);
    Ok(())
}
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
fn regular(meta: &Metadata) -> Result<()> {
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o7000 == 0,
        DENIED
    );
    Ok(())
}
// Mismos filtros y descriptores que read-file. Solo el extractor de adjuntos
// puede consumir bytes no UTF-8 y no se registra una base de escritura.
pub fn attachment(root: &Path, id: (u64, u64), path: &str) -> Result<Vec<u8>> {
    guarded(|| {
        let input = json!({"path":path});
        let request = Request::parse("read-file", &input)?;
        let project = Project::open(root)?;
        let dir = project.root.metadata()?;
        ensure!((dir.dev(), dir.ino()) == id, DENIED);
        let (parent, name) = project.parent(request.path)?;
        let (bytes, _) = read_bytes(&parent, &name, crate::attachments::LIMIT)?;
        Ok(bytes)
    })
}

fn read_text(parent: &File, name: &str) -> Result<(String, Metadata)> {
    let (bytes, after) = read_bytes(parent, name, MAX_TEXT)?;
    let text = String::from_utf8(bytes)?;
    check_text(&text)?;
    Ok((text, after))
}

fn read_bytes(parent: &File, name: &str, limit: usize) -> Result<(Vec<u8>, Metadata)> {
    let mut file = open_at(parent, name, libc::O_RDONLY)?;
    let before = file.metadata()?;
    regular(&before)?;
    ensure!(before.dev() == parent.metadata()?.dev(), DENIED);
    ensure!(before.len() <= limit as u64, DENIED);
    let mut bytes = Vec::new();
    (&mut file).take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, DENIED);
    let after = file.metadata()?;
    ensure!(
        same_file(&before, &after)
            && before.len() == after.len()
            && before.mtime() == after.mtime()
            && before.mtime_nsec() == after.mtime_nsec()
            && before.ctime() == after.ctime()
            && before.ctime_nsec() == after.ctime_nsec(),
        DENIED
    );
    regular(&after)?;
    Ok((bytes, after))
}

struct Project {
    root: File,
}
impl Drop for Project {
    fn drop(&mut self) {
        // Explicit unlock: a concurrently forked child may briefly inherit this
        // open description before CLOEXEC, even after all our copies are closed.
        unsafe {
            libc::flock(self.root.as_raw_fd(), libc::LOCK_UN);
        }
    }
}
impl Project {
    fn inspect(root: &Path) -> Result<Self> {
        ensure!(
            cfg!(target_os = "linux") && root.is_absolute() && root.parent().is_some(),
            DENIED
        );
        ensure!(root.canonicalize()?.as_os_str() == root.as_os_str(), DENIED);
        // A repository marker must never turn Foreman's state or the whole home
        // into an editable project. Do not read any personal configuration.
        if let Some(home) = std::env::var_os("HOME") {
            ensure!(root != Path::new(&home), DENIED);
        }
        if let Some(state) = std::env::var_os("FH_HOME") {
            let state = Path::new(&state);
            ensure!(
                state.is_absolute() && !root.starts_with(state) && !state.starts_with(root),
                DENIED
            );
        }
        // Walk from / instead of opening a multi-component path with O_NOFOLLOW.
        let mut dir = File::open("/")?;
        for component in root.components().skip(1) {
            let name = component
                .as_os_str()
                .to_str()
                .ok_or_else(|| anyhow::anyhow!(DENIED))?;
            ensure!(name != "." && name != "..", DENIED);
            dir = open_root_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
        }
        let marker = stat_at(&dir, ".git")?.ok_or_else(|| anyhow::anyhow!(DENIED))?;
        let kind = marker.st_mode & libc::S_IFMT;
        ensure!(
            kind == libc::S_IFDIR || (kind == libc::S_IFREG && marker.st_nlink == 1),
            DENIED
        );
        Ok(Self { root: dir })
    }

    fn open(root: &Path) -> Result<Self> {
        let project = Self::inspect(root)?;
        // Serialize this adapter's operations; other editors need not honor flock.
        ensure!(
            unsafe { libc::flock(project.root.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            DENIED
        );
        Ok(project)
    }
    fn directory(&self, path: &str) -> Result<File> {
        let mut dir = self.root.try_clone()?;
        if path != "." {
            for part in path.split('/') {
                dir = open_at(&dir, part, libc::O_RDONLY | libc::O_DIRECTORY)?;
                ensure!(dir.metadata()?.dev() == self.root.metadata()?.dev(), DENIED);
                no_nested_git(&dir)?;
            }
        }
        Ok(dir)
    }
    fn parent(&self, path: &str) -> Result<(File, String)> {
        let (dir, name) = path.rsplit_once('/').unwrap_or((".", path));
        Ok((self.directory(dir)?, name.to_owned()))
    }
    fn validate(&self, request: &Request<'_>) -> Result<()> {
        if request.tool == "list-files" {
            self.directory(request.path)?;
            return Ok(());
        }
        let (parent, name) = match self.parent(request.path) {
            Err(e)
                if request.tool == "read-file"
                    && e.downcast_ref::<std::io::Error>()
                        .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Err(ReadIssue::Missing.into())
            }
            result => result?,
        };
        if stat_at(&parent, &name)?.is_none() {
            if request.tool == "read-file" {
                return Err(ReadIssue::Missing.into());
            }
            ensure!(
                request.tool == "write-file" && request.base.is_none(),
                DENIED
            );
        } else {
            let file = open_at(&parent, &name, libc::O_PATH)?;
            let meta = file.metadata()?;
            regular(&meta)?;
            if request.tool == "read-file" && meta.len() > MAX_TEXT as u64 {
                return Err(ReadIssue::TooLarge.into());
            }
            ensure!(meta.len() <= MAX_TEXT as u64, DENIED);
            ensure!(
                request.tool != "write-file" || request.base.is_some(),
                DENIED
            );
        }
        Ok(())
    }
    fn base(&self, parent: &File, name: &str, base: Option<&str>) -> Result<Option<Metadata>> {
        if stat_at(parent, name)?.is_none() {
            ensure!(base.is_none(), DENIED);
            Ok(None)
        } else {
            let expected = base.ok_or_else(|| anyhow::anyhow!(DENIED))?;
            let file = open_at(parent, name, libc::O_RDONLY)?;
            no_xattrs(&file)?;
            let (text, meta) = read_text(parent, name)?;
            ensure!(same_file(&file.metadata()?, &meta), DENIED);
            no_xattrs(&file)?;
            ensure!(digest(&text) == expected, DENIED);
            Ok(Some(meta))
        }
    }
    fn list(&self, path: &str) -> Result<Value> {
        let dir = self.directory(path)?;
        let mut files = Vec::new();
        let mut truncated = false;
        // /proc/self/fd refers to our pinned descriptor, never to user input.
        for (index, entry) in
            fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))?.enumerate()
        {
            if index == MAX_SCAN {
                truncated = true;
                break;
            }
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !allowed_name(name) {
                continue;
            }
            let Some(meta) = stat_at(&dir, name)? else {
                continue;
            };
            let kind = meta.st_mode & libc::S_IFMT;
            let kind = if kind == libc::S_IFDIR {
                let child = open_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
                if no_nested_git(&child).is_err() {
                    continue;
                }
                "directory"
            } else if kind == libc::S_IFREG && meta.st_nlink == 1 {
                // Metadata only: unknown binary/credential contents are handled
                // by read-file AFTER its separate consent, never by listing.
                let file = open_at(&dir, name, libc::O_PATH)?;
                let meta = file.metadata()?;
                if regular(&meta).is_err() || meta.len() > MAX_TEXT as u64 {
                    continue;
                }
                "file"
            } else {
                continue;
            };
            if files.len() == MAX_ENTRIES {
                truncated = true;
                break;
            }
            files.push(json!({"path": if path == "." { name.to_owned() } else { format!("{path}/{name}") }, "type": kind}));
        }
        files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        Ok(json!({"files": files, "truncated": truncated}))
    }
    fn write(
        &self,
        request: &Request<'_>,
        recovery_dir: &File,
        publication: &mut Publication<'_>,
    ) -> Result<Value> {
        let (parent, name) = self.parent(request.path)?;
        let original = self.base(&parent, &name, request.base)?;
        let text = request.text.ok_or_else(|| anyhow::anyhow!(DENIED))?;
        ensure!(
            parent.metadata()?.dev() == recovery_dir.metadata()?.dev(),
            DENIED
        );
        let recovery_path = format!("/proc/self/fd/{}", recovery_dir.as_raw_fd());
        let mut stage = tempfile::Builder::new()
            .prefix(".fh-displaced-")
            .tempfile_in(&recovery_path)?;
        no_xattrs(stage.as_file())?;
        stage.write_all(text.as_bytes())?;
        stage.as_file().set_permissions(fs::Permissions::from_mode(
            original.as_ref().map_or(0o600, |m| m.mode() & 0o777),
        ))?;
        if let Some(meta) = &original {
            // Preserve ownership as well as mode; fail before replacement if denied.
            ensure!(
                unsafe { libc::fchown(stage.as_file().as_raw_fd(), meta.uid(), meta.gid()) } == 0,
                DENIED
            );
            stage
                .as_file()
                .set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777))?;
        }
        stage.as_file().sync_all()?;
        let (current_parent, _) = self.parent(request.path)?;
        ensure!(
            same_file(&parent.metadata()?, &current_parent.metadata()?),
            DENIED
        );
        let current = self.base(&parent, &name, request.base)?;
        ensure!(
            match (&original, &current) {
                (Some(a), Some(b)) => same_file(a, b) && a.mode() == b.mode(),
                (None, None) => true,
                _ => false,
            },
            DENIED
        );
        let destination = Path::new(&format!("/proc/self/fd/{}", parent.as_raw_fd())).join(&name);
        if let Some(original) = original {
            // Disarm automatic deletion BEFORE exchange: on every later error the
            // displaced inode survives. Never roll back over a possible third writer.
            let recovery_name = stage
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| anyhow::anyhow!(DENIED))?
                .to_owned();
            #[cfg(test)]
            commit_hook("before-exchange");
            // El temporal solo queda desarmado tras autorizar la publicación.
            let proposed = publication.publish(|| {
                let (proposed, _) = stage.keep().map_err(|_| anyhow::anyhow!(DENIED))?;
                exchange(recovery_dir, &recovery_name, &parent, &name)?;
                Ok(proposed)
            })?;
            parent.sync_all()?;
            recovery_dir.sync_all()?;
            #[cfg(test)]
            commit_hook("after-exchange");
            let displaced = self
                .base(recovery_dir, &recovery_name, request.base)?
                .ok_or_else(|| anyhow::anyhow!(DENIED))?;
            ensure!(
                same_file(&original, &displaced)
                    && original.mode() == displaced.mode()
                    && original.uid() == displaced.uid()
                    && original.gid() == displaced.gid(),
                DENIED
            );
            // Also check that the destination still denotes our proposed inode.
            let target = open_at(&parent, &name, libc::O_PATH)?;
            ensure!(
                same_file(&proposed.metadata()?, &target.metadata()?),
                DENIED
            );
            let (written, _) = read_text(&parent, &name)?;
            ensure!(digest(&written) == digest(text), DENIED);
            // Retain even a clean base. Deleting it could discard a later write
            // through an old descriptor or a replacement of the recovery name.
        } else {
            #[cfg(test)]
            commit_hook("before-create");
            publication.publish(|| {
                stage
                    .persist_noclobber(destination)
                    .map_err(|_| anyhow::anyhow!(DENIED))?;
                Ok(())
            })?;
            #[cfg(test)]
            commit_hook("after-create");
        }
        parent.sync_all()?;
        recovery_dir.sync_all()?;
        Ok(json!({"path": request.path, "sha256": digest(text)}))
    }
}

#[cfg(test)]
fn execute(root: &Path, tool: &str, input: &Value, home: &Path) -> Result<Value> {
    execute_checked(
        root,
        tool,
        input,
        home,
        &mut Publication::new(&std::sync::atomic::AtomicBool::new(false)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use tempfile::{tempdir, TempDir};

    fn project() -> TempDir {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        dir
    }
    #[test]
    fn las_referencias_de_adjuntos_solo_leen_archivos_regulares_del_proyecto() {
        let dir = project();
        let root = dir.path();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        let id = repository_id(root).unwrap();
        fs::write(root.join("hoja.xlsx"), [0xff, 0x10]).unwrap();
        assert_eq!(attachment(root, id, "hoja.xlsx").unwrap(), [0xff, 0x10]);
        symlink("hoja.xlsx", root.join("enlace.xlsx")).unwrap();
        for path in ["../hoja.xlsx", "enlace.xlsx", ".git/HEAD", "/hoja.xlsx"] {
            assert!(attachment(root, id, path).is_err());
        }
        assert!(attachment(root, (0, 0), "hoja.xlsx").is_err());
    }

    fn private_home() -> TempDir {
        let home = tempdir().unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        home
    }
    thread_local! {
        static HOMES: std::cell::RefCell<std::collections::HashMap<std::path::PathBuf, TempDir>> = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    fn test_home(root: &Path) -> std::path::PathBuf {
        HOMES.with(|homes| {
            homes
                .borrow_mut()
                .entry(root.to_owned())
                .or_insert_with(private_home)
                .path()
                .to_owned()
        })
    }
    fn execute(root: &Path, tool: &str, input: &Value) -> Result<Value> {
        super::execute(root, tool, input, &test_home(root))
    }
    fn read(root: &Path, path: &str) -> Result<Value> {
        execute(root, "read-file", &json!({"path":path}))
    }
    fn write(root: &Path, path: &str, text: &str, base: Value) -> Result<Value> {
        execute(
            root,
            "write-file",
            &json!({"path":path,"text":text,"sha256":base}),
        )
    }
    fn rejected<T: std::fmt::Debug>(result: Result<T>) {
        let error = result.unwrap_err();
        assert_eq!(format!("{error:#}"), DENIED);
    }

    // Decision table from the contract: only ordinary, visible project paths;
    // read <=64KiB; create iff absent+null; replace iff base matches; never follow links.
    #[test]
    fn lee_texto_y_devuelve_sha256_conocido() {
        let dir = project();
        fs::write(dir.path().join("hello.txt"), "hello").unwrap();
        let result = read(dir.path(), "hello.txt").unwrap();
        assert_eq!(
            result,
            json!({"text":"hello", "sha256":"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"})
        );
    }
    #[test]
    fn crea_solo_con_base_nula_y_preserva_permisos_al_reemplazar() {
        let dir = project();
        fs::create_dir(dir.path().join("docs")).unwrap();
        let created = write(dir.path(), "docs/a.txt", "antes", Value::Null).unwrap();
        fs::set_permissions(
            dir.path().join("docs/a.txt"),
            fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        write(
            dir.path(),
            "docs/a.txt",
            "después",
            created["sha256"].clone(),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("docs/a.txt")).unwrap(),
            "después"
        );
        assert_eq!(
            fs::metadata(dir.path().join("docs/a.txt")).unwrap().mode() & 0o777,
            0o640
        );
        assert_eq!(fs::read_dir(dir.path().join("docs")).unwrap().count(), 1);
        assert_eq!(recovery_texts(dir.path()), vec!["antes"]);
    }
    #[test]
    fn base_ausente_nula_o_desactualizada_no_pisa_un_archivo() {
        let dir = project();
        fs::write(dir.path().join("a.txt"), "antes").unwrap();
        let old = read(dir.path(), "a.txt").unwrap()["sha256"].clone();
        fs::write(dir.path().join("a.txt"), "cambio externo").unwrap();
        rejected(write(dir.path(), "a.txt", "nuevo", old));
        rejected(write(dir.path(), "a.txt", "nuevo", Value::Null));
        rejected(execute(
            dir.path(),
            "write-file",
            &json!({"path":"a.txt","text":"nuevo"}),
        ));
        rejected(write(
            dir.path(),
            "missing.txt",
            "nuevo",
            json!("0".repeat(64)),
        ));
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "cambio externo"
        );
    }
    #[test]
    fn preview_incluye_ruta_y_contenido_sin_crear_ni_modificar() {
        let dir = project();
        let input = json!({"path":"a.txt", "text":"línea\nsegunda", "sha256":null});
        let description = preview(dir.path(), "write-file", &input).unwrap();
        assert!(description.contains("a.txt"));
        assert!(description.contains("línea\\nsegunda"));
        assert!(!dir.path().join("a.txt").exists());
        execute(dir.path(), "write-file", &input).unwrap();
        rejected(preview(dir.path(), "write-file", &input));
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "línea\nsegunda"
        );
    }
    #[test]
    fn acepta_exactamente_64k_y_rechaza_un_byte_mas_y_binarios() {
        let dir = project();
        write(dir.path(), "a.txt", &"x".repeat(65_536), Value::Null).unwrap();
        assert_eq!(
            read(dir.path(), "a.txt").unwrap()["text"]
                .as_str()
                .unwrap()
                .len(),
            65_536
        );
        rejected(write(dir.path(), "b.txt", &"é".repeat(32_769), Value::Null));
        for (index, bytes) in [vec![0, 1], vec![255], vec![b'x'; 65_537]]
            .iter()
            .enumerate()
        {
            let name = format!("bad{index}.txt");
            fs::write(dir.path().join(&name), bytes).unwrap();
            rejected(read(dir.path(), &name));
        }
        rejected(write(dir.path(), "nul.txt", "a\0b", Value::Null));
    }
    #[test]
    fn niega_rutas_ocultas_privadas_traversal_y_credenciales_sin_filtrarlas() {
        let dir = project();
        for path in [
            "../other",
            "/etc/passwd",
            "a/../b",
            "a/./b",
            "a//b",
            "a/",
            "",
            ".git/HEAD",
            ".env",
            "docs/.hidden",
            "brain/a",
            "memory.md",
            "settings.json",
            "src/flow.rs",
            "src/project_files.rs",
            "auth",
            "state",
            "runtime",
            "notes",
            "notas",
            "keys",
            "id_dsa",
            "id_ecdsa",
            "id_rsa",
            "keys.pem",
            "credentials.json",
            "secret.txt",
            "config/a",
            "settings-backup/a",
            "memory_index.md",
            "engine-old.rs",
        ] {
            rejected(read(dir.path(), path));
            rejected(write(dir.path(), path, "new", Value::Null));
            rejected(preview(dir.path(), "read-file", &json!({"path":path})));
        }
        fs::write(dir.path().join("innocent.txt"), "password=never-show-this").unwrap();
        rejected(read(dir.path(), "innocent.txt"));
        assert!(preview(dir.path(), "read-file", &json!({"path":"innocent.txt"})).is_ok());
        rejected(write(
            dir.path(),
            "innocent.txt",
            "safe",
            json!(digest("password=never-show-this")),
        ));
        rejected(write(
            dir.path(),
            "another.txt",
            "-----BEGIN RSA PRIVATE KEY-----",
            Value::Null,
        ));
        rejected(write(dir.path(), "another.txt", "api_key=abc", Value::Null));
    }
    #[test]
    fn exige_raiz_canonica_con_git_real() {
        let dir = tempdir().unwrap();
        rejected(execute(dir.path(), "list-files", &json!({"path":"."})));
        let other = project();
        symlink(other.path().join(".git"), dir.path().join(".git")).unwrap();
        rejected(execute(dir.path(), "list-files", &json!({"path":"."})));
        let redundant = format!("{}//", other.path().display());
        rejected(execute(
            Path::new(&redundant),
            "list-files",
            &json!({"path":"."}),
        ));
        let link = dir.path().join("alias");
        symlink(other.path(), &link).unwrap();
        rejected(execute(&link, "list-files", &json!({"path":"."})));
        rejected(execute(Path::new("."), "list-files", &json!({"path":"."})));
    }
    #[test]
    fn acepta_marcador_git_de_worktree_y_niega_git_anidado() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join(".git"), "gitdir: /not/read/by/adapter").unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        fs::write(dir.path().join("nested/.git"), "gitdir: elsewhere").unwrap();
        fs::write(dir.path().join("nested/a.txt"), "x").unwrap();
        rejected(read(dir.path(), "nested/a.txt"));
        rejected(write(dir.path(), "nested/new.txt", "x", Value::Null));
        rejected(execute(dir.path(), "list-files", &json!({"path":"nested"})));
        assert_eq!(
            execute(dir.path(), "list-files", &json!({"path":"."})).unwrap()["files"],
            json!([])
        );
    }
    #[test]
    fn niega_symlinks_hardlinks_directorios_y_fifo_sin_seguirlos() {
        let dir = project();
        let outside = tempdir().unwrap();
        fs::write(outside.path().join("a.txt"), "outside").unwrap();
        symlink(outside.path(), dir.path().join("linked")).unwrap();
        symlink(outside.path().join("a.txt"), dir.path().join("sym.txt")).unwrap();
        fs::write(outside.path().join("hard-source.txt"), "outside").unwrap();
        fs::hard_link(
            outside.path().join("hard-source.txt"),
            dir.path().join("hard.txt"),
        )
        .unwrap();
        let fifo = CString::new(dir.path().join("fifo").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        for path in ["linked/a.txt", "sym.txt", "hard.txt", "fifo", "linked"] {
            rejected(read(dir.path(), path));
            rejected(write(dir.path(), path, "bad", Value::Null));
            rejected(write(dir.path(), path, "bad", json!(digest("outside"))));
        }
        assert_eq!(
            fs::read_to_string(outside.path().join("a.txt")).unwrap(),
            "outside"
        );
        assert_eq!(
            execute(dir.path(), "list-files", &json!({"path":"."})).unwrap()["files"],
            json!([])
        );
    }
    #[test]
    fn no_crea_padres_y_rechaza_tools_o_inputs_ambiguos() {
        let dir = project();
        rejected(write(dir.path(), "missing/a.txt", "x", Value::Null));
        assert!(!dir.path().join("missing").exists());
        rejected(execute(dir.path(), "shell", &json!({"path":"."})));
        rejected(execute(
            dir.path(),
            "read-file",
            &json!({"path":"a", "command":"ls"}),
        ));
        rejected(execute(
            dir.path(),
            "write-file",
            &json!({"path":"a", "text":"x", "sha256":false}),
        ));
        rejected(execute(dir.path(), "read-file", &json!({"path":2})));
    }
    #[test]
    fn lista_no_recursiva_filtrada_y_limitada() {
        let dir = project();
        fs::create_dir(dir.path().join("docs")).unwrap();
        fs::write(dir.path().join("docs/a.txt"), "a").unwrap();
        fs::write(dir.path().join("z.txt"), "z").unwrap();
        fs::write(dir.path().join(".hidden"), "x").unwrap();
        fs::write(dir.path().join("binary"), [0, 255]).unwrap();
        fs::write(dir.path().join("oversize.txt"), vec![b'x'; 65_537]).unwrap();
        fs::write(dir.path().join("innocent.txt"), "password=hidden").unwrap();
        assert_eq!(
            execute(dir.path(), "list-files", &json!({"path":"."})).unwrap(),
            json!({"files":[{"path":"binary", "type":"file"},{"path":"docs", "type":"directory"},{"path":"innocent.txt", "type":"file"},{"path":"z.txt", "type":"file"}], "truncated":false})
        );
        assert_eq!(
            execute(dir.path(), "list-files", &json!({"path":"docs"})).unwrap()["files"],
            json!([{"path":"docs/a.txt","type":"file"}])
        );
        for i in 0..300 {
            fs::write(dir.path().join(format!("a{i}.txt")), "x").unwrap();
        }
        let result = execute(dir.path(), "list-files", &json!({"path":"."})).unwrap();
        assert_eq!(result["files"].as_array().unwrap().len(), 256);
        assert_eq!(result["truncated"], true);
    }
    #[test]
    fn descriptor_no_sigue_un_padre_reemplazado_por_symlink() {
        let dir = project();
        let outside = tempdir().unwrap();
        fs::create_dir(dir.path().join("docs")).unwrap();
        fs::write(dir.path().join("docs/a.txt"), "inside").unwrap();
        fs::write(outside.path().join("a.txt"), "outside").unwrap();
        let project = Project::open(dir.path()).unwrap();
        let (parent, name) = project.parent("docs/a.txt").unwrap();
        fs::rename(dir.path().join("docs"), dir.path().join("moved")).unwrap();
        symlink(outside.path(), dir.path().join("docs")).unwrap();
        assert_eq!(read_text(&parent, &name).unwrap().0, "inside");
        assert!(project.parent("docs/a.txt").is_err());
        assert_eq!(
            fs::read_to_string(outside.path().join("a.txt")).unwrap(),
            "outside"
        );
    }
    #[test]
    fn preview_no_lee_contenido_ni_comprueba_hash_antes_del_consentimiento() {
        let dir = project();
        let path = dir.path().join("ordinary.txt");
        fs::write(&path, "password=must-not-be-read").unwrap();
        let cpath = CString::new(path.to_str().unwrap()).unwrap();
        let notify = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        assert!(notify >= 0);
        let notify = unsafe { File::from_raw_fd(notify) };
        assert!(
            unsafe { libc::inotify_add_watch(notify.as_raw_fd(), cpath.as_ptr(), libc::IN_ACCESS) }
                >= 0
        );
        assert!(preview(dir.path(), "read-file", &json!({"path":"ordinary.txt"})).is_ok());
        let request = json!({"path":"ordinary.txt", "text":"proposed", "sha256":"0".repeat(64)});
        assert!(preview(dir.path(), "write-file", &request).is_ok());
        assert!(preview(dir.path(), "list-files", &json!({"path":"."})).is_ok());
        let listed = execute(dir.path(), "list-files", &json!({"path":"."})).unwrap();
        assert_eq!(
            listed["files"],
            json!([{"path":"ordinary.txt","type":"file"}])
        );
        let mut events = [0u8; 4096];
        let error = (&notify).read(&mut events).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        rejected(execute(dir.path(), "write-file", &request));
        rejected(read(dir.path(), "ordinary.txt"));
        // Validate the observer itself: a real read must produce IN_ACCESS.
        fs::read(&path).unwrap();
        assert!((&notify).read(&mut events).unwrap() > 0);
    }

    #[test]
    fn bloquea_variantes_env_y_credenciales_en_url_sin_filtrarlas() {
        let dir = project();
        for path in [
            "prod.env.local",
            "prod.ENV.LOCAL",
            "prod-env-local",
            "prod_env_backup",
            "env",
            "docs/prod.env.example",
        ] {
            fs::create_dir_all(dir.path().join(path).parent().unwrap()).unwrap();
            fs::write(dir.path().join(path), "ordinary").unwrap();
            rejected(read(dir.path(), path));
            rejected(write(dir.path(), path, "new", Value::Null));
            rejected(preview(dir.path(), "read-file", &json!({"path":path})));
        }
        for text in [
            "DATABASE_URL=postgresql://demo:ejemplo@localhost/db",
            "https://demo:ejemplo@example.com",
            "redis://user%3Apass%40localhost/0",
            "https://demo@host/path",
        ] {
            fs::write(dir.path().join("ordinary.txt"), text).unwrap();
            rejected(read(dir.path(), "ordinary.txt"));
            rejected(write(dir.path(), "new.txt", text, Value::Null));
            rejected(preview(
                dir.path(),
                "write-file",
                &json!({"path":"new.txt", "text":text,"sha256":null}),
            ));
        }
    }

    fn set_xattr(path: &Path, name: &str, value: &[u8]) {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let name = CString::new(name).unwrap();
        assert_eq!(
            unsafe {
                libc::setxattr(
                    path.as_ptr(),
                    name.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                )
            },
            0
        );
    }
    #[test]
    fn rechaza_editar_xattrs_y_acl_sin_perderlos() {
        let dir = project();
        let path = dir.path().join("ordinary.txt");
        fs::write(&path, "original").unwrap();
        let base = read(dir.path(), "ordinary.txt").unwrap()["sha256"].clone();
        set_xattr(&path, "user.foreman-test", b"attribute");
        rejected(write(dir.path(), "ordinary.txt", "new", base));
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        // Linux POSIX ACL xattr: version 2, owner rw, named current uid r,
        // group r, mask r, other none. This is a nontrivial extended ACL.
        let acl_path = dir.path().join("acl.txt");
        fs::write(&acl_path, "original").unwrap();
        let mut acl = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in [
            (1u16, 6u16, u32::MAX),
            (2, 4, unsafe { libc::geteuid() }),
            (4, 4, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ] {
            acl.extend(tag.to_le_bytes());
            acl.extend(perm.to_le_bytes());
            acl.extend(id.to_le_bytes());
        }
        set_xattr(&acl_path, "system.posix_acl_access", &acl);
        let before = fs::metadata(&acl_path).unwrap();
        rejected(write(
            dir.path(),
            "acl.txt",
            "new",
            json!(digest("original")),
        ));
        assert_eq!(fs::read_to_string(&acl_path).unwrap(), "original");
        assert!(same_file(&before, &fs::metadata(&acl_path).unwrap()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    fn recovery_texts(root: &Path) -> Vec<String> {
        fs::read_dir(test_home(root).join("recovery"))
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path();
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with(".fh-displaced-")
                    .then(|| fs::read_to_string(path).unwrap())
            })
            .collect()
    }
    #[test]
    fn intercambio_preserva_version_ajena_llegada_tras_la_comprobacion() {
        let dir = project();
        let target = dir.path().join("a.txt");
        fs::write(&target, "base").unwrap();
        let change = target.clone();
        COMMIT_HOOK.with(|slot| {
            *slot.borrow_mut() = Some((
                "before-exchange",
                Box::new(move || {
                    fs::write(change, "external").unwrap();
                }),
            ))
        });
        rejected(write(
            dir.path(),
            "a.txt",
            "proposed",
            json!(digest("base")),
        ));
        assert_eq!(recovery_texts(dir.path()), vec!["external"]);
        assert_eq!(fs::read_to_string(&target).unwrap(), "proposed");
    }
    #[test]
    fn conflicto_no_revierte_sobre_un_tercer_escritor() {
        let dir = project();
        let target = dir.path().join("a.txt");
        fs::write(&target, "base").unwrap();
        let change = target.clone();
        COMMIT_HOOK.with(|slot| {
            *slot.borrow_mut() = Some((
                "before-exchange",
                Box::new(move || {
                    fs::write(&change, "second").unwrap();
                    COMMIT_HOOK.with(|slot| {
                        *slot.borrow_mut() = Some((
                            "after-exchange",
                            Box::new(move || {
                                fs::write(change, "third").unwrap();
                            }),
                        ))
                    });
                }),
            ))
        });
        rejected(write(
            dir.path(),
            "a.txt",
            "proposed",
            json!(digest("base")),
        ));
        assert_eq!(fs::read_to_string(target).unwrap(), "third");
        assert_eq!(recovery_texts(dir.path()), vec!["second"]);
    }
    #[test]
    fn conserva_escrituras_tardias_por_descriptor_anterior() {
        let dir = project();
        let target = dir.path().join("a.txt");
        fs::write(&target, "base").unwrap();
        let mut old = fs::OpenOptions::new().write(true).open(&target).unwrap();
        write(dir.path(), "a.txt", "proposed", json!(digest("base"))).unwrap();
        old.set_len(0).unwrap();
        old.write_all(b"late external").unwrap();
        assert_eq!(fs::read_to_string(target).unwrap(), "proposed");
        assert_eq!(recovery_texts(dir.path()), vec!["late external"]);
    }
    #[test]
    fn openat2_rechaza_montajes_incluso_bind_del_mismo_dispositivo() {
        const CHILD_ROOT: &str = "FH_TEST_BIND_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = Path::new(&root);
            let source = root.join("source");
            let mounted = root.join("mounted");
            let file_mount = root.join("mounted.txt");
            let csource = CString::new(source.to_str().unwrap()).unwrap();
            let cmounted = CString::new(mounted.to_str().unwrap()).unwrap();
            assert_eq!(
                unsafe {
                    libc::mount(
                        csource.as_ptr(),
                        cmounted.as_ptr(),
                        std::ptr::null(),
                        libc::MS_BIND,
                        std::ptr::null(),
                    )
                },
                0
            );
            let cfile = CString::new(source.join("a.txt").to_str().unwrap()).unwrap();
            let ctarget = CString::new(file_mount.to_str().unwrap()).unwrap();
            assert_eq!(
                unsafe {
                    libc::mount(
                        cfile.as_ptr(),
                        ctarget.as_ptr(),
                        std::ptr::null(),
                        libc::MS_BIND,
                        std::ptr::null(),
                    )
                },
                0
            );
            assert_eq!(
                fs::metadata(&source).unwrap().dev(),
                fs::metadata(&mounted).unwrap().dev()
            );
            rejected(read(root, "mounted/a.txt"));
            rejected(read(root, "mounted.txt"));
            rejected(preview(root, "read-file", &json!({"path":"mounted.txt"})));
            rejected(write(root, "mounted/new.txt", "new", Value::Null));
            rejected(write(root, "mounted.txt", "new", json!(digest("base"))));
            assert_eq!(fs::read_to_string(source.join("a.txt")).unwrap(), "base");
            return;
        }
        let dir = project();
        fs::create_dir(dir.path().join("source")).unwrap();
        fs::create_dir(dir.path().join("mounted")).unwrap();
        fs::write(dir.path().join("source/a.txt"), "base").unwrap();
        fs::write(dir.path().join("mounted.txt"), "placeholder").unwrap();
        // The harness name works both as a standalone copied module and when
        // integrated below project_files; never silently run zero child tests.
        let thread = std::thread::current();
        let test_name = thread.name().unwrap();
        let output = std::process::Command::new("unshare")
            .args(["-Urnm", "--"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env(CHILD_ROOT, dir.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("running 1 test"),
            "bind-mount child must actually run in private user/mount namespaces: {stdout} {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn recovery_privada_fuera_de_git_y_padres_inseguros_rechazados() {
        use std::os::unix::fs::DirBuilderExt;
        let dir = project();
        fs::write(dir.path().join("a.txt"), "base").unwrap();
        let request = json!({"path":"a.txt","text":"proposed","sha256":digest("base")});
        let unsafe_home = tempdir().unwrap();
        fs::set_permissions(unsafe_home.path(), fs::Permissions::from_mode(0o755)).unwrap();
        rejected(super::execute(
            dir.path(),
            "write-file",
            &request,
            unsafe_home.path(),
        ));
        rejected(super::execute(
            dir.path(),
            "write-file",
            &request,
            dir.path(),
        ));
        let nested = dir.path().join("data");
        fs::DirBuilder::new().mode(0o700).create(&nested).unwrap();
        rejected(super::execute(dir.path(), "write-file", &request, &nested));
        let home = private_home();
        symlink(dir.path(), home.path().join("recovery")).unwrap();
        rejected(super::execute(
            dir.path(),
            "write-file",
            &request,
            home.path(),
        ));
        fs::remove_file(home.path().join("recovery")).unwrap();
        fs::create_dir(home.path().join(".git")).unwrap();
        rejected(super::execute(
            dir.path(),
            "write-file",
            &request,
            home.path(),
        ));
        fs::remove_dir(home.path().join(".git")).unwrap();
        super::execute(dir.path(), "write-file", &request, home.path()).unwrap();
        assert_eq!(
            fs::metadata(home.path().join("recovery")).unwrap().mode() & 0o777,
            0o700
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3); // .git, data, a.txt only
        let saved = fs::read_dir(home.path().join("recovery"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read_to_string(saved).unwrap(), "base");
    }
    #[test]
    fn recovery_en_otro_filesystem_falla_sin_modificar_proyecto() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        let home = tempfile::tempdir_in("/dev/shm").unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert_ne!(
            fs::metadata(dir.path()).unwrap().dev(),
            fs::metadata(home.path()).unwrap().dev()
        );
        fs::write(dir.path().join("a.txt"), "base").unwrap();
        rejected(super::execute(
            dir.path(),
            "write-file",
            &json!({"path":"a.txt","text":"proposed","sha256":digest("base")}),
            home.path(),
        ));
        rejected(super::execute(
            dir.path(),
            "write-file",
            &json!({"path":"new.txt","text":"proposed","sha256":null}),
            home.path(),
        ));
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "base"
        );
        assert!(!dir.path().join("new.txt").exists());
        assert_eq!(
            fs::read_dir(home.path().join("recovery")).unwrap().count(),
            0
        );
    }
    #[test]
    fn ancestro_git_vacio_permitido_pero_archivo_head_y_symlinks_rechazados() {
        use std::os::unix::fs::DirBuilderExt;
        let parent = private_home();
        let home = parent.path().join("state");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        fs::create_dir(parent.path().join(".git")).unwrap();
        let project = project();
        assert!(recovery_directory(project.path(), &home).is_ok());
        fs::write(parent.path().join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        assert!(recovery_directory(project.path(), &home).is_err());
        fs::remove_file(parent.path().join(".git/HEAD")).unwrap();
        fs::remove_dir(parent.path().join(".git")).unwrap();
        fs::write(parent.path().join(".git"), "gitdir: elsewhere").unwrap();
        assert!(recovery_directory(project.path(), &home).is_err());
        fs::remove_file(parent.path().join(".git")).unwrap();
        symlink("absent", parent.path().join(".git")).unwrap();
        assert!(recovery_directory(project.path(), &home).is_err());
        fs::remove_file(parent.path().join(".git")).unwrap();
        fs::create_dir(home.join(".git")).unwrap();
        assert!(recovery_directory(project.path(), &home).is_err());
        fs::remove_dir(home.join(".git")).unwrap();
        fs::create_dir(home.join("recovery/.git")).unwrap();
        assert!(recovery_directory(project.path(), &home).is_err());
    }
}

/// Los permisos automáticos requieren una raíz Git real. No se ejecuta git
/// ni se cargan su configuración o sus hooks. Fijamos la identidad del directorio.
pub fn repository_id(root: &Path) -> Option<(u64, u64)> {
    let project = Project::inspect(root).ok()?;
    let meta = project.root.metadata().ok()?;
    let git = open_at(&project.root, ".git", libc::O_DIRECTORY | libc::O_RDONLY);
    if let Ok(dir) = git {
        let head = open_at(&dir, "HEAD", libc::O_PATH).ok()?.metadata().ok()?;
        regular(&head).ok()?;
    } else {
        linked_clone(&project, root)?;
    }
    Some((meta.dev(), meta.ino()))
}

/// Solo la política local elige la nota. Un worktree debe estar registrado en
/// ambos sentidos por el clon autorizado. Nunca se consulta la URL de origin.
pub fn project_index(root: &Path, policy: &Value, client: &str) -> Option<String> {
    let has =
        |items: &Value, key: &str| items.as_array().is_some_and(|v| v.iter().any(|s| s == key));
    if !has(&policy["projectTools"], "project-note") || !has(&policy["memory"]["readers"], client) {
        return None;
    }
    let map = policy["projectNotes"].as_object()?;
    let project = Project::inspect(root).ok()?;
    if let Some(id) = map.get(root.to_str()?) {
        return id.as_str().map(str::to_owned);
    }
    map.get(linked_clone(&project, root)?.to_str()?)?
        .as_str()
        .map(str::to_owned)
}

fn linked_clone(project: &Project, root: &Path) -> Option<std::path::PathBuf> {
    let pointer = read_text(&project.root, ".git").ok()?.0;
    let link = Path::new(pointer.trim_end().strip_prefix("gitdir: ")?);
    let key = link.file_name()?.to_str()?;
    let clone = link.ancestors().nth(3)?;
    if !clone.is_absolute() || link != clone.join(".git/worktrees").join(key) {
        return None;
    }
    let main = Project::inspect(clone).ok()?;
    let dir = open_at(
        &main.root,
        &format!(".git/worktrees/{key}"),
        libc::O_DIRECTORY | libc::O_RDONLY,
    )
    .ok()?;
    let back = read_text(&dir, "gitdir").ok()?.0;
    (Path::new(back.trim_end()) == root.join(".git")).then(|| clone.to_owned())
}

// El índice general tiene una sola ruta fija. En Software, los nombres
// se resuelven dentro del directorio privado del proyecto seleccionado.
pub fn read_note(vault: &Path, project: Option<(&str, &str)>) -> Result<Value> {
    guarded(|| {
        crate::domains::memory_dir(vault)?;
        let mut dir = File::open(vault)?;
        let file = if let Some((id, stem)) = project {
            ensure!(
                crate::domains::valid_note_id(id) && crate::domains::valid_note_id(stem),
                DENIED
            );
            for name in ["proyectos", id] {
                dir = open_at(&dir, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
                no_nested_git(&dir)?;
                let m = dir.metadata()?;
                ensure!(
                    m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0,
                    DENIED
                );
            }
            format!("{stem}.md")
        } else {
            "MEMORY.md".to_owned()
        };
        let (raw, m) = read_text(&dir, &file)?;
        ensure!(
            m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0,
            DENIED
        );
        let raw = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let body = match raw.strip_prefix("---\n") {
            Some(rest) => rest.split_once("\n---\n").context("Cabecera incompleta")?.1,
            None => &raw,
        };
        Ok(json!({"text":body}))
    })
}

/// Solo nombres habilitados localmente; el contenido nunca se interpreta ni ejecuta.
pub fn personal_skill_names(home: &Path) -> Result<Vec<String>> {
    guarded(|| {
        crate::domains::memory_dir(home)?;
        let mut dir = File::open(home)?;
        for name in ["domains", "software"] {
            dir = skill_directory(&dir, name)?;
        }
        let names: Vec<String> = if stat_at(&dir, "personal-skills.json")?.is_none() {
            Vec::new()
        } else {
            let (text, meta) = read_text(&dir, "personal-skills.json")?;
            skill_metadata(&meta)?;
            let names: Vec<String> = serde_json::from_str(&text)?;
            ensure!(
                names.iter().all(|name| crate::domains::valid_note_id(name)),
                DENIED
            );
            names
        };
        Ok(names)
    })
}

pub fn read_personal_skill(vault: &Path, names: &[String], name: &str) -> Result<Value> {
    guarded(|| {
        ensure!(
            crate::domains::valid_note_id(name) && names.iter().any(|allowed| allowed == name),
            DENIED
        );
        crate::domains::memory_dir(vault)?;
        let mut dir = File::open(vault)?;
        for part in ["skills", name] {
            dir = skill_directory(&dir, part)?;
        }
        let (text, meta) = read_text(&dir, "SKILL.md")?;
        skill_metadata(&meta)?;
        Ok(json!({"text": text}))
    })
}

fn skill_metadata(meta: &Metadata) -> Result<()> {
    ensure!(
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o022 == 0,
        DENIED
    );
    Ok(())
}

fn skill_directory(parent: &File, name: &str) -> Result<File> {
    let dir = open_at(parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    skill_metadata(&dir.metadata()?)?;
    no_nested_git(&dir)?;
    Ok(dir)
}

#[cfg(test)]
mod project_index_tests {
    use super::*;
    #[test]
    fn el_gitdir_inventado_no_equivale_a_un_worktree_registrado() {
        let base = tempfile::tempdir().unwrap();
        let clone = base.path().join("clone");
        let root = base.path().join("work");
        let dir = clone.join(".git/worktrees/w");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(".git"), format!("gitdir: {}\n", dir.display())).unwrap();
        let p = json!({"projectTools":["project-note"],"projectNotes":{(clone.to_str().unwrap()):"repo"},"memory":{"readers":["codex"]}});
        let check = || project_index(&root, &p, "codex");
        assert_eq!(check(), None);
        fs::write(dir.join("gitdir"), "/otro/.git\n").unwrap();
        assert_eq!(check(), None);
        fs::write(dir.join("gitdir"), format!("{}/.git\n", root.display())).unwrap();
        assert_eq!(check().as_deref(), Some("repo"));
        assert_eq!(project_index(&root, &p, "claude"), None);
    }
}

#[path = "project_workspace.rs"]
mod project_workspace;
pub use project_workspace::{workspace, Workspace};

#[cfg(test)]
#[test]
fn una_consulta_de_identidad_no_pierde_el_repo_si_otro_turno_tiene_el_bloqueo() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
    let expected = repository_id(root).unwrap();
    let _busy = Project::open(root).unwrap();
    assert!(Project::open(root).is_err());
    assert_eq!(repository_id(root), Some(expected));
}

/// Etiqueta local. No otorga acceso ni elige la memoria o el proveedor.
pub fn declared_project(root: &Path, id: (u64, u64)) -> Option<String> {
    let project = Project::inspect(root).ok()?;
    let meta = project.root.metadata().ok()?;
    if (meta.dev(), meta.ino()) != id {
        return None;
    }
    let raw = read_text(&project.root, "linear.json").ok()?.0;
    let info: Value = serde_json::from_str(&raw).ok()?;
    if info["team"].as_str()?.trim().is_empty() {
        return None;
    }
    let name = info["project"].as_str()?.trim();
    (!name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._()-".contains(c)))
    .then(|| name.to_string())
}
