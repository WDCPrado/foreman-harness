//! El comando no recibe ningún descriptor del árbol original. Comparamos
//! las dos versiones de la copia privada antes de publicar cambios puntuales.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(PartialEq)]
struct Stamp {
    dir: bool,
    dev: u64,
    inode: u64,
    mode: u32,
    size: u64,
    owner: (u32, u32),
    modified: (i64, i64),
    change: (i64, i64),
}
impl Stamp {
    fn new(m: &Metadata) -> Self {
        Self {
            dir: m.is_dir(),
            dev: m.dev(),
            inode: m.ino(),
            mode: m.mode(),
            size: m.size(),
            owner: (m.uid(), m.gid()),
            modified: (m.mtime(), m.mtime_nsec()),
            change: (m.ctime(), m.ctime_nsec()),
        }
    }
}
type Tree = BTreeMap<String, Stamp>;

pub struct Workspace {
    temp: tempfile::TempDir,
    original: Tree,
    copy: Tree,
    id: (u64, u64),
}

fn excluded(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(
        n.as_str(),
        ".git"
            | ".ssh"
            | ".aws"
            | ".gnupg"
            | ".npmrc"
            | ".netrc"
            | ".credentials.json"
            | ".codex"
            | ".claude"
            | ".agents"
            | ".fh"
            | "target"
            | "__pycache__"
            | ".cache"
            | ".venv"
            | ".next"
            | "node_modules"
            | ".env"
            | ".git-credentials"
            | ".docker"
            | ".kube"
            | ".config"
            | ".gitconfig"
            | ".pypirc"
            | ".yarnrc"
            | ".yarnrc.yml"
            | "secrets"
            | "secrets.json"
            | "credentials.json"
            | "id_rsa"
            | "id_ed25519"
    ) || n.starts_with(".env.")
        || n.ends_with(".pem")
        || n.ends_with(".key")
        || n.ends_with(".p12")
}
fn fd_path(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

struct Scan<'a> {
    destination: Option<&'a Path>,
    cancel: &'a AtomicBool,
    entries: Tree,
    bytes: u64,
}

impl Scan<'_> {
    fn walk(&mut self, dir: &File, base: &str, depth: usize) -> Result<()> {
        ensure!(depth < 128, DENIED);
        for entry in fs::read_dir(fd_path(dir))? {
            ensure!(!self.cancel.load(Ordering::Acquire), DENIED);
            let name = entry?.file_name();
            let name = name.to_str().context(DENIED)?;
            if excluded(name) {
                // Una salida oculta podría ser el destino de un mv. Rechazar
                // todo el lote evita publicar únicamente el borrado del origen.
                ensure!(self.destination.is_some(), DENIED);
                continue;
            }
            let path = if base.is_empty() {
                name.into()
            } else {
                format!("{base}/{name}")
            };
            let stat = stat_at(dir, name)?.context(DENIED)?;
            if (stat.st_mode & libc::S_IFMT) == libc::S_IFLNK {
                ensure!(self.destination.is_some(), DENIED);
                continue;
            }
            let node = open_at(dir, name, libc::O_PATH)?;
            let info = node.metadata()?;
            if info.is_dir() {
                if stat_at(&node, ".git")?.is_some() {
                    ensure!(self.destination.is_some(), DENIED);
                    continue;
                }
                if let Some(out) = self.destination {
                    fs::create_dir(out.join(&path))?;
                }
                self.walk(&node, &path, depth + 1)?;
                if let Some(out) = self.destination {
                    fs::set_permissions(
                        out.join(&path),
                        fs::Permissions::from_mode(info.mode() & 0o777),
                    )?;
                }
            } else {
                if !info.is_file() || info.nlink() != 1 || info.mode() & 0o7000 != 0 {
                    ensure!(self.destination.is_some(), DENIED);
                    continue;
                }
                self.bytes = self.bytes.checked_add(info.len()).context(DENIED)?;
                ensure!(self.bytes <= 2 * 1024 * 1024 * 1024, DENIED);
                if let Some(out) = self.destination {
                    let mut from = open_at(dir, name, libc::O_RDONLY)?;
                    let before = from.metadata()?;
                    regular(&before)?;
                    ensure!(same_file(&info, &before), DENIED);
                    let mut to = File::create_new(out.join(&path))?;
                    ensure!(std::io::copy(&mut from, &mut to)? == before.len(), DENIED);
                    ensure!(Stamp::new(&from.metadata()?) == Stamp::new(&info), DENIED);
                    to.set_permissions(fs::Permissions::from_mode(info.mode() & 0o777))?;
                }
            }
            self.entries.insert(path, Stamp::new(&info));
            ensure!(self.entries.len() <= 100_000, DENIED);
        }
        Ok(())
    }
}
fn scan(root: &File, destination: Option<&Path>, cancel: &AtomicBool) -> Result<Tree> {
    let mut scan = Scan {
        destination,
        cancel,
        entries: Tree::new(),
        bytes: 0,
    };
    scan.walk(root, "", 0)?;
    Ok(scan.entries)
}

fn verify_root(project: &Project, id: (u64, u64)) -> Result<()> {
    let m = project.root.metadata()?;
    ensure!((m.dev(), m.ino()) == id, DENIED);
    Ok(())
}
pub fn workspace(
    root: &Path,
    home: &Path,
    id: (u64, u64),
    cancel: &AtomicBool,
) -> Result<Workspace> {
    guarded(|| {
        let project = Project::open(root)?;
        verify_root(&project, id)?;
        ensure!(!home.starts_with(root) && !root.starts_with(home), DENIED);
        let temp = tempfile::Builder::new()
            .prefix(".fh-work-")
            .tempdir_in(home)?;
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))?;
        let original = scan(&project.root, Some(temp.path()), cancel)?;
        let copy = scan(&File::open(temp.path())?, None, cancel)?;
        ensure!(original.keys().eq(copy.keys()), DENIED);
        Ok(Workspace {
            temp,
            original,
            copy,
            id,
        })
    })
}

fn move_new(from: &Path, to: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = CString::new(from.as_os_str().as_bytes())?;
    let b = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: rutas relativas a descriptores anclados o al temporal privado.
    ensure!(
        unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        } == 0,
        DENIED
    );
    Ok(())
}

impl Workspace {
    pub fn path(&self) -> &Path {
        self.temp.path()
    }

    pub fn changes(&self, cancel: &AtomicBool) -> Result<Vec<String>> {
        let after = scan(&File::open(self.path())?, None, cancel)?;
        let mut changes = vec![];
        for path in self
            .copy
            .keys()
            .chain(after.keys())
            .collect::<BTreeSet<_>>()
        {
            let old = self.copy.get(path);
            let new = after.get(path);
            if let (Some(a), Some(b)) = (old, new) {
                ensure!(a.dir == b.dir, DENIED);
                if a.dir || a == b {
                    continue;
                }
            }
            changes.push(path.clone());
        }
        ensure!(changes.len() <= 2048, DENIED);
        // Crear padres primero. Las eliminaciones van al final, de hijos a padres.
        changes.sort_by(
            |a, b| match (after.contains_key(a), after.contains_key(b)) {
                (false, false) => b.cmp(a),
                (x, y) => y.cmp(&x).then(a.cmp(b)),
            },
        );
        Ok(changes)
    }

    fn check(&self, project: &Project, path: &str) -> Result<()> {
        let expected = self.original.get(path);
        let mut dir = project.root.try_clone()?;
        let mut parts = path.split('/').peekable();
        let mut base = String::new();
        while let Some(name) = parts.next() {
            if !base.is_empty() {
                base.push('/');
            }
            base.push_str(name);
            if stat_at(&dir, name)?.is_none() {
                ensure!(
                    expected.is_none() && !self.original.contains_key(&base),
                    DENIED
                );
                return Ok(());
            }
            let node = open_at(&dir, name, libc::O_PATH)?;
            let meta = node.metadata()?;
            if let Some(old) = self.original.get(&base) {
                if old.dir {
                    ensure!(
                        meta.is_dir() && (meta.dev(), meta.ino()) == (old.dev, old.inode),
                        DENIED
                    );
                    no_nested_git(&node)?;
                } else {
                    ensure!(parts.peek().is_none() && Stamp::new(&meta) == *old, DENIED);
                    regular(&meta)?;
                    no_xattrs(&open_at(&dir, name, libc::O_RDONLY)?)?;
                }
            } else {
                ensure!(parts.peek().is_some() && meta.is_dir(), DENIED);
                no_nested_git(&node)?;
            }
            dir = node;
        }
        Ok(())
    }

    pub fn apply(
        &self,
        root: &Path,
        home: &Path,
        changes: &[String],
        publication: &mut Publication<'_>,
    ) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let project = Project::open(root)?;
        verify_root(&project, self.id)?;
        let recovery = recovery_directory(root, home)?;
        ensure!(
            recovery.metadata()?.dev() == project.root.metadata()?.dev(),
            DENIED
        );
        for path in changes {
            self.check(&project, path)?;
        }
        for path in changes {
            self.check(&project, path)?;
            let (parent, name) = project.parent(path)?;
            let to = fd_path(&parent).join(&name);
            let from = self.path().join(path);
            let backup = format!(".fh-displaced-{}", crate::acp::token()?);
            let save = fd_path(&recovery).join(&backup);
            let original = self.original.get(path);
            match fs::symlink_metadata(&from) {
                Ok(meta) if meta.is_dir() => {
                    ensure!(original.is_none(), DENIED);
                    use std::os::unix::fs::DirBuilderExt;
                    publication.publish(|| {
                        Ok(fs::DirBuilder::new()
                            .mode(meta.mode() & 0o777)
                            .create(&to)?)
                    })?;
                }
                Ok(meta) => {
                    regular(&meta)?;
                    let file = File::open(&from)?;
                    no_xattrs(&file)?;
                    if let Some(old) = original {
                        // SAFETY: descriptor vivo de la copia privada.
                        ensure!(
                            unsafe { libc::fchown(file.as_raw_fd(), old.owner.0, old.owner.1) }
                                == 0,
                            DENIED
                        );
                    }
                    file.set_permissions(fs::Permissions::from_mode(meta.mode() & 0o777))?;
                    file.sync_all()?;
                    if original.is_some() {
                        move_new(&from, &save)?;
                        publication.publish(|| exchange(&recovery, &backup, &parent, &name))?;
                    } else {
                        publication.publish(|| move_new(&from, &to))?;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if original.context(DENIED)?.dir {
                        publication.publish(|| Ok(fs::remove_dir(&to)?))?;
                    } else {
                        publication.publish(|| move_new(&to, &save))?;
                    }
                }
                Err(e) => return Err(e.into()),
            }
            if let Some(old) = original.filter(|s| !s.dir) {
                let displaced = fs::symlink_metadata(&save)?;
                regular(&displaced)?;
                ensure!(
                    old.size == displaced.len()
                        && old.mode == displaced.mode()
                        && old.modified == (displaced.mtime(), displaced.mtime_nsec())
                        && old.owner == (displaced.uid(), displaced.gid()),
                    DENIED
                );
                ensure!(
                    (displaced.dev(), displaced.ino()) == (old.dev, old.inode),
                    DENIED
                );
            }
        }
        Ok(())
    }
}
