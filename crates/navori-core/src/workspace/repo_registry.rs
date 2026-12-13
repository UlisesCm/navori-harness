//! The global repo registry `~/.navori/registry.json`, byte-compatible with
//! `lib/workspace/registry.ts` (spec 0071 R2): the ONLY native writer of that file.
//!
//! The TS tolerates a missing, corrupt or misshaped registry by treating it as empty, and the
//! next write then overwrites it; so does the port. A registry it cannot read at all, one with a
//! lone surrogate, or a write it cannot sort like `localeCompare` is a [`Delegate`] (an unmodeled stop), decided before
//! anything is written, and the caller stops unmodeled.

use crate::platform::fsmeta::OpenOptionsModeExt as _;
use std::cmp::Ordering;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::collate::{compare_ascii, default_locale_modeled};
use crate::fs_write::{self, OpenWrite as _};
use crate::js_json::{self, JsObject, JsValue};
use crate::lockfile::{LockError, LockOptions, with_file_lock};
use crate::posix::normalize;
use crate::process::Env;
use crate::workspace::registry::canonical;

/// A branch only the TS reproduces; the caller hands its argv over before any output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delegate(pub &'static str);

/// `RegistryEntry`: `{ path, name? }`; unknown keys are dropped like zod does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Absolute, symlink-resolved path of the repo root (non-empty).
    pub path: String,
    /// Cached `config.name`.
    pub name: Option<String>,
}

/// `RefreshNameResult` (the TS's `null` is a [`Delegate`] here).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// The repo is not in the registry; nothing was touched.
    NotRegistered,
    /// The cached name already matched.
    Unchanged,
    /// The cached name was rewritten.
    Updated,
}

/// `RegisterResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Register {
    /// The repo was not in the registry; it was appended.
    Added,
    /// The repo was there under another cached name; the name was rewritten.
    Updated,
    /// Nothing to write.
    Unchanged,
}

/// `registerRepo`'s decision over `entries`: keyed by `path`, `Updated` only when a name is given
/// and differs from the cached one. Mutates `entries` as the TS mutates the registry.
fn apply_register(entries: &mut Vec<Entry>, path: &str, name: &str) -> Register {
    let name = (!name.is_empty()).then(|| name.to_owned());
    if let Some(existing) = entries.iter_mut().find(|entry| entry.path == path) {
        return match name {
            Some(name) if existing.name.as_deref() != Some(name.as_str()) => {
                existing.name = Some(name);
                Register::Updated
            }
            _ => Register::Unchanged,
        };
    }
    entries.push(Entry {
        path: path.to_owned(),
        name,
    });
    Register::Added
}

/// What `pruneRegistry()` returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pruned {
    /// Entries whose repo lost its `navori.config.json`.
    pub removed: Vec<Entry>,
    /// Entries that stay.
    pub kept: Vec<Entry>,
}

/// The registry under one home, with the locale the sort must model.
#[derive(Debug, Clone, Copy)]
pub struct RepoRegistry<'a> {
    home: &'a Path,
    env: &'a Env,
    lock: LockOptions,
}

impl<'a> RepoRegistry<'a> {
    /// The registry of `home`; `env` is the environment ICU takes the default locale from.
    #[must_use]
    pub fn new(home: &'a Path, env: &'a Env) -> Self {
        Self {
            home,
            env,
            lock: LockOptions::default(),
        }
    }

    /// Overrides the lock budget (tests).
    #[must_use]
    pub fn with_lock(mut self, lock: LockOptions) -> Self {
        self.lock = lock;
        self
    }

    fn root(&self) -> PathBuf {
        self.home.join(".navori")
    }

    fn file(&self) -> PathBuf {
        self.root().join("registry.json")
    }

    /// `readRegistry()` for a registry the port can model: a missing file is empty.
    ///
    /// # Errors
    /// [`Delegate`] when the file cannot be read or holds text the port cannot judge; a corrupt or
    /// misshaped file is an empty registry, as in the TS.
    pub fn read(&self) -> Result<Vec<Entry>, Delegate> {
        let text = match fs::read(self.file()) {
            Ok(bytes) => String::from_utf8(bytes).map_err(|_| Delegate("registry not UTF-8"))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(Delegate("registry unreadable")),
        };
        parse(&text)
    }

    /// The preconditions of [`Self::write`] that need no disk: a modeled locale and paths the
    /// `localeCompare` port can order.
    fn sortable(&self, entries: &[Entry]) -> Result<(), Delegate> {
        if !default_locale_modeled(self.env) {
            return Err(Delegate("locale not modeled"));
        }
        if entries
            .iter()
            .any(|entry| compare_ascii(&entry.path, &entry.path).is_none())
        {
            return Err(Delegate("non-ASCII registry path"));
        }
        Ok(())
    }

    /// `writeRegistry()`: sorted by path with `localeCompare`, `JSON.stringify(…, 2)` and a
    /// newline, written in place like `writeFileSync`.
    ///
    /// # Errors
    /// [`Delegate`] before writing when a path is not printable ASCII, the locale is not
    /// modeled, or the write fails.
    fn write(&self, entries: &[Entry]) -> Result<(), Delegate> {
        self.sortable(entries)?;
        let mut sorted = entries.to_vec();
        // Every path is ASCII-comparable, so the comparison always answers; the sort is stable
        // like `Array.prototype.sort`.
        sorted.sort_by(|a, b| compare_ascii(&a.path, &b.path).unwrap_or(Ordering::Equal));
        let repos = sorted
            .iter()
            .map(|entry| {
                let mut object = JsObject::new();
                object.insert("path", JsValue::string(&entry.path));
                if let Some(name) = &entry.name {
                    object.insert("name", JsValue::string(name));
                }
                JsValue::Object(object)
            })
            .collect();
        let mut root = JsObject::new();
        root.insert("repos", JsValue::Array(repos));
        let text = JsValue::Object(root)
            .stringify(Some(2))
            .ok_or(Delegate("registry not serializable"))?;
        fs_write::create_dir_all(self.root()).map_err(|_| Delegate("cannot create ~/.navori"))?;
        // `writeFileSync`: open (O_CREAT|O_TRUNC, 0o666 before the umask, following a symlink)
        // and write in place, so the inode and the mode of an existing registry survive.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o666)
            .open_write(self.file())
            .map_err(|_| Delegate("registry write failed"))?;
        file.write_all(format!("{text}\n").as_bytes())
            .map_err(|_| Delegate("registry write failed"))
    }

    /// `withFileLock(registryLockPath(), …)`: creates `~/.navori` first, takes the lock even when
    /// `f` ends up writing nothing, and delegates on a timeout (the TS throws).
    fn locked<T>(&self, f: impl FnOnce() -> Result<T, Delegate>) -> Result<T, Delegate> {
        fs_write::create_dir_all(self.root()).map_err(|_| Delegate("cannot create ~/.navori"))?;
        let lock = self.root().join(".registry.lock");
        match with_file_lock(&lock, self.lock, f) {
            Ok(result) => result,
            Err(LockError::Timeout) => Err(Delegate("registry lock timeout")),
            Err(LockError::Io(_)) => Err(Delegate("registry lock failed")),
        }
    }

    /// What [`Self::register`] would do, read-only (no lock, no directory, no write): the plan
    /// `init` decides on before its first effect.
    ///
    /// # Errors
    /// [`Delegate`] as [`Self::read`], and, when the registry would change, as the write's
    /// preconditions (the locale and the paths must be orderable). A corrupt or misshaped registry
    /// is empty, so the register would overwrite it, as the TS does.
    pub fn plan_register(&self, repo_path: &str, name: &str) -> Result<Register, Delegate> {
        let path = canonical(repo_path, repo_path).map_err(|_| Delegate("real path not UTF-8"))?;
        let mut entries = self.read()?;
        let result = apply_register(&mut entries, &path, name);
        if result != Register::Unchanged {
            self.sortable(&entries)?;
        }
        Ok(result)
    }

    /// `registerRepo(repoPath, name)`: registers or refreshes a repo under the registry lock,
    /// re-reading inside it. `Unchanged` writes nothing but still takes the lock (and creates
    /// `~/.navori`), as the TS does.
    ///
    /// # Errors
    /// [`Delegate`] as [`Self::plan_register`], [`Self::locked`] and the write. After a plan that
    /// succeeded this only fails when the registry changed underneath (the TS would overwrite or
    /// throw, and `registerRepoSafe` returns `null` for a throw).
    pub fn register(&self, repo_path: &str, name: &str) -> Result<Register, Delegate> {
        let path = canonical(repo_path, repo_path).map_err(|_| Delegate("real path not UTF-8"))?;
        self.locked(|| {
            let mut entries = self.read()?;
            let result = apply_register(&mut entries, &path, name);
            if result != Register::Unchanged {
                self.write(&entries)?;
            }
            Ok(result)
        })
    }

    /// `pruneRegistry()`: drops entries whose repo has no `navori.config.json`; writes only when
    /// something is removed.
    ///
    /// # Errors
    /// [`Delegate`] as [`Self::read`], [`Self::locked`] and the write.
    pub fn prune(&self) -> Result<Pruned, Delegate> {
        self.locked(|| {
            let pruned = Self::partition(self.read()?);
            if !pruned.removed.is_empty() {
                self.write(&pruned.kept)?;
            }
            Ok(pruned)
        })
    }

    /// What [`Self::prune`] would keep and remove from `entries`, without touching the registry:
    /// `render --all` plans the post-prune list before it writes anything.
    #[must_use]
    pub fn partition(entries: Vec<Entry>) -> Pruned {
        let (mut kept, mut removed) = (Vec::new(), Vec::new());
        for entry in entries {
            let config = normalize(&format!("{}/navori.config.json", entry.path));
            if Path::new(&config).exists() {
                kept.push(entry);
            } else {
                removed.push(entry);
            }
        }
        Pruned { removed, kept }
    }

    /// `refreshRepoName(repoPath, name)`: refreshes the cached name of a repo ALREADY registered,
    /// never adds. The cheap check runs outside the lock; the write re-reads under it.
    ///
    /// # Errors
    /// [`Delegate`] as [`Self::read`], [`Self::locked`] and the write, or a non-UTF-8 real path.
    pub fn refresh_name(&self, repo_path: &str, name: &str) -> Result<Refresh, Delegate> {
        let path = canonical(repo_path, repo_path).map_err(|_| Delegate("real path not UTF-8"))?;
        let find = |entries: &[Entry]| entries.iter().position(|entry| entry.path == path);
        let entries = self.read()?;
        match find(&entries) {
            None => return Ok(Refresh::NotRegistered),
            Some(at) if entries[at].name.as_deref() == Some(name) => return Ok(Refresh::Unchanged),
            Some(_) => {}
        }
        self.locked(|| {
            let mut entries = self.read()?;
            let Some(at) = find(&entries) else {
                return Ok(Refresh::NotRegistered);
            };
            if entries[at].name.as_deref() == Some(name) {
                return Ok(Refresh::Unchanged);
            }
            entries[at].name = Some(name.to_owned());
            self.write(&entries)?;
            Ok(Refresh::Updated)
        })
    }
}

/// `readRegistry()` over the text of the file: `RegistrySchema.safeParse(JSON.parse(text))`, which
/// is `{ repos?: { path: non-empty string, name?: string }[] }` with extra keys dropped. A text
/// `JSON.parse` rejects or a shape zod rejects is an empty registry, as in the TS (the next write
/// overwrites it); only what the port cannot judge (a lone surrogate, a number past the grammar)
/// is a [`Delegate`].
fn parse(text: &str) -> Result<Vec<Entry>, Delegate> {
    const UNMODELED: Delegate = Delegate("registry text not modeled");
    let raw = match js_json::parse_checked(text) {
        Ok(raw) => raw,
        Err(js_json::ParseFailure::Invalid(_)) => return Ok(Vec::new()),
        Err(js_json::ParseFailure::Unmodeled) => return Err(UNMODELED),
    };
    let JsValue::Object(root) = raw else {
        return Ok(Vec::new());
    };
    let repos = match root.get("repos") {
        None | Some(JsValue::Undefined) => return Ok(Vec::new()),
        Some(JsValue::Array(repos)) => repos,
        Some(_) => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    for repo in repos {
        let JsValue::Object(entry) = repo else {
            return Ok(Vec::new());
        };
        let Some(JsValue::String(path)) = entry.get("path") else {
            return Ok(Vec::new());
        };
        let name = match entry.get("name") {
            None | Some(JsValue::Undefined) => None,
            Some(JsValue::String(name)) => Some(name.to_rust().ok_or(UNMODELED)?),
            Some(_) => return Ok(Vec::new()),
        };
        match path.to_rust() {
            Some(path) if !path.is_empty() => out.push(Entry { path, name }),
            Some(_) => return Ok(Vec::new()),
            None => return Err(UNMODELED),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
