//! Round trips of every key, unknown ones included, validation issues, and the atomic write.
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        dead_code,
        reason = "Unix-only tests are gated, so their helpers are unused on Windows"
    )
)]
#![allow(clippy::expect_used, reason = "test assertions")]

use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::{Manifest, ManifestError, Repo, SCHEMA_URL, parse, read, write};
use crate::fs::{FileId, Fs, RealFs};
use crate::js_json::JsValue;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Temp(PathBuf);

impl Temp {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "navori-manifest-{label}-{}-{n}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every known key at every level plus unknown ones, already in the order `writeWorkspace` emits.
const FULL: &str = r#"{
  "$schema": "https://example.test/own.json",
  "name": "bonum",
  "description": "Bonum platform",
  "ticketsDir": "work/tickets",
  "defaults": {
    "branchBase": "dev",
    "prTarget": "main",
    "commits": "conventional-es",
    "language": "es",
    "engines": [
      "claude",
      "codex"
    ],
    "plugins": {
      "engram": {
        "enabled": true,
        "pinned": "1.2"
      },
      "bash-guard": {
        "enabled": false
      }
    },
    "futureDefault": {
      "a": [
        1,
        2.5,
        null
      ]
    }
  },
  "repos": [
    {
      "name": "api",
      "path": "/work/api",
      "stack": "node",
      "description": "The API",
      "branchBase": "develop",
      "owner": "team-a"
    },
    {
      "name": "web",
      "path": "/work/web"
    }
  ],
  "owner": "platform",
  "notes": {
    "x": true
  }
}
"#;

#[test]
fn every_key_round_trips_byte_for_byte() {
    let manifest = parse(FULL.as_bytes()).expect("valid");
    assert_eq!(manifest.to_text(), FULL);
    assert_eq!(manifest.repos[0].extra.len(), 1);
    assert_eq!(manifest.extra.len(), 2);
    assert_eq!(
        parse(manifest.to_text().as_bytes()).expect("again"),
        manifest
    );
}

#[test]
fn known_keys_are_reordered_and_unknown_ones_follow() {
    let scrambled = r#"{"repos":[{"zzz":1,"path":"/p","branchBase":"b","description":"d","stack":"s","name":"r"}],"owner":"x","defaults":{"zzz":0,"engines":["a"],"language":"en","commits":"free","prTarget":"p","branchBase":"b"},"ticketsDir":"t","description":"D","name":"w","$schema":"s"}"#;
    let keys = |value: &JsValue| -> Vec<String> {
        let JsValue::Object(object) = value else {
            panic!("an object");
        };
        object
            .entries()
            .iter()
            .map(|(k, _)| k.to_rust().expect("utf-8 key"))
            .collect()
    };
    let value = parse(scrambled.as_bytes()).expect("valid").to_value();
    let JsValue::Object(root) = &value else {
        panic!("an object");
    };
    assert_eq!(
        keys(&value),
        [
            "$schema",
            "name",
            "description",
            "ticketsDir",
            "defaults",
            "repos",
            "owner"
        ]
    );
    assert_eq!(
        keys(root.get("defaults").expect("defaults")),
        [
            "branchBase",
            "prTarget",
            "commits",
            "language",
            "engines",
            "zzz"
        ]
    );
    let Some(JsValue::Array(repos)) = root.get("repos") else {
        panic!("repos");
    };
    assert_eq!(
        keys(&repos[0]),
        ["name", "path", "stack", "description", "branchBase", "zzz"]
    );
}

#[test]
fn a_minimal_manifest_gets_the_schema_defaults() {
    let manifest = parse(br#"{"name":"a"}"#).expect("valid");
    assert_eq!(manifest, Manifest::new("a"));
    assert_eq!(
        manifest.to_text(),
        format!(
            "{{\n  \"$schema\": \"{SCHEMA_URL}\",\n  \"name\": \"a\",\n  \"ticketsDir\": \"tickets\",\n  \"defaults\": {{}},\n  \"repos\": []\n}}\n"
        )
    );
}

#[test]
fn a_bom_is_stripped() {
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend_from_slice(br#"{"name":"a"}"#);
    assert_eq!(parse(&bytes).expect("valid").name, "a");
}

#[test]
fn unreadable_manifests_say_why() {
    assert_eq!(parse(&[0xff, 0xfe, b'{']), Err(ManifestError::NotUtf8));
    assert!(matches!(parse(b"{ nope"), Err(ManifestError::Json(_))));
    assert!(matches!(parse(b""), Err(ManifestError::Json(_))));
    assert_eq!(
        parse(br#"{"name":"a","__proto__":{}}"#),
        Err(ManifestError::Unmodeled)
    );
    // The old layout kept a bare array or a legacy shape: not an object that validates.
    assert!(matches!(parse(b"[]"), Err(ManifestError::Invalid { .. })));
    assert!(matches!(
        parse(br#"{"workspace":"a","repos":[]}"#),
        Err(ManifestError::Invalid { .. })
    ));
}

fn issue(text: &str) -> String {
    match parse(text.as_bytes()) {
        Err(error @ ManifestError::Invalid { .. }) => error.to_string(),
        other => panic!("expected an issue for {text}, got {other:?}"),
    }
}

#[test]
fn the_first_issue_names_its_field() {
    assert!(issue(r#"{"name":"Bad Name"}"#).starts_with("name: "));
    assert!(issue(r#"{"name":1}"#).starts_with("name: "));
    assert!(issue(r"{}").starts_with("name: "));
    assert!(issue(r#"{"name":"a","description":null}"#).starts_with("description: "));
    assert!(issue(r#"{"name":"a","ticketsDir":"../x"}"#).starts_with("ticketsDir: "));
    assert!(issue(r#"{"name":"a","ticketsDir":"/abs"}"#).starts_with("ticketsDir: "));
    assert!(issue(r#"{"name":"a","defaults":null}"#).starts_with("defaults: "));
    assert!(issue(r#"{"name":"a","defaults":{"commits":"x"}}"#).starts_with("defaults.commits: "));
    assert!(
        issue(r#"{"name":"a","defaults":{"language":"fr"}}"#).starts_with("defaults.language: ")
    );
    assert!(
        issue(r#"{"name":"a","defaults":{"engines":[1]}}"#).starts_with("defaults.engines.0: ")
    );
    assert!(
        issue(r#"{"name":"a","defaults":{"plugins":{"p":{}}}}"#)
            .starts_with("defaults.plugins.p.enabled: ")
    );
    assert!(issue(r#"{"name":"a","repos":{}}"#).starts_with("repos: "));
    assert!(
        issue(r#"{"name":"a","repos":[{"name":"A","path":"/p"}]}"#).starts_with("repos.0.name: ")
    );
    assert!(issue(r#"{"name":"a","repos":[{"name":"a"}]}"#).starts_with("repos.0.path: "));
    assert!(
        issue(r#"{"name":"a","repos":[{"name":"a","path":""}]}"#).starts_with("repos.0.path: ")
    );
    assert!(
        issue(r#"{"name":"a","repos":[{"name":"a","path":"/p","stack":1}]}"#)
            .starts_with("repos.0.stack: ")
    );
}

#[test]
fn plugins_keep_javascript_key_order() {
    let manifest =
        parse(br#"{"name":"a","defaults":{"plugins":{"b":{"enabled":true},"2":{"enabled":false},"a":{"enabled":true}}}}"#)
            .expect("valid");
    let keys: Vec<&str> = manifest
        .defaults
        .plugins
        .as_ref()
        .expect("plugins")
        .iter()
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(keys, ["2", "b", "a"]);
}

#[cfg(unix)]
#[test]
fn write_creates_the_tree_and_the_file_is_0644() {
    let temp = Temp::new("write");
    let root = temp.0.join(".navori/workspaces");
    let mut manifest = Manifest::new("bonum");
    manifest.tickets_dir = "a/b".to_owned();
    manifest.repos.push(Repo::new("api", "/work/api"));
    let path = write(&mut RealFs::unscoped("test"), &root, &manifest).expect("written");
    assert_eq!(path, root.join("bonum/workspace.json"));
    assert!(root.join("bonum/a/b").is_dir());
    let mode = fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode & !0o022, 0o644 & !0o022);
    // The first write stamps `$schema`.
    manifest.schema = Some(SCHEMA_URL.to_owned());
    assert_eq!(read(&path).expect("reads back"), manifest);
    let names: Vec<_> = fs::read_dir(root.join("bonum"))
        .expect("dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(names.len(), 2, "no temporary left: {names:?}");
}

#[test]
fn an_invalid_manifest_writes_and_creates_nothing() {
    let temp = Temp::new("invalid");
    let root = temp.0.join("ws");
    let mut manifest = Manifest::new("ok");
    manifest.repos.push(Repo::new("Bad", "/p"));
    let result = write(&mut RealFs::unscoped("test"), &root, &manifest);
    assert!(matches!(result, Err(ManifestError::Invalid { .. })));
    assert!(!root.exists());
    let mut manifest = Manifest::new("ok");
    manifest.tickets_dir = "../up".to_owned();
    assert!(write(&mut RealFs::unscoped("test"), &root, &manifest).is_err());
    assert!(!root.exists());
}

/// A filesystem whose `rename` fails: the commit of the atomic write.
struct FailRename(RealFs);

impl Fs for FailRename {
    fn admit(&self, path: &Path, kind: crate::contain::Kind) -> io::Result<()> {
        self.0.admit(path, kind)
    }
    fn create_new(&mut self, path: &Path, mode: u32) -> io::Result<FileId> {
        self.0.create_new(path, mode)
    }
    fn create(&mut self, path: &Path, mode: u32) -> io::Result<FileId> {
        self.0.create(path, mode)
    }
    fn write(&mut self, file: FileId, bytes: &[u8]) -> io::Result<()> {
        self.0.write(file, bytes)
    }
    fn fsync(&mut self, file: FileId) -> io::Result<()> {
        self.0.fsync(file)
    }
    fn close(&mut self, file: FileId) -> io::Result<()> {
        self.0.close(file)
    }
    fn rename(&mut self, _: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::from_raw_os_error(28))
    }
    fn remove(&mut self, path: &Path, recursive: bool) -> io::Result<()> {
        self.0.remove(path, recursive)
    }
    fn mkdir_all(&mut self, path: &Path) -> io::Result<()> {
        self.0.mkdir_all(path)
    }
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        self.0.copy(from, to)
    }
    fn chmod(&mut self, path: &Path, mode: u32) -> io::Result<()> {
        self.0.chmod(path, mode)
    }
    fn append(&mut self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.0.append(path, bytes)
    }
    fn remove_empty_dir(&mut self, path: &Path) -> io::Result<()> {
        self.0.remove_empty_dir(path)
    }
}

#[test]
fn a_failed_write_keeps_the_previous_manifest_intact() {
    let temp = Temp::new("atomic");
    let root = temp.0.join("ws");
    let mut manifest = Manifest::new("w");
    write(&mut RealFs::unscoped("test"), &root, &manifest).expect("first write");
    let before = fs::read(root.join("w/workspace.json")).expect("read");
    manifest.repos.push(Repo::new("api", "/p"));
    let result = write(&mut FailRename(RealFs::unscoped("test")), &root, &manifest);
    assert!(matches!(result, Err(ManifestError::Io(_))), "{result:?}");
    assert_eq!(
        fs::read(root.join("w/workspace.json")).expect("read"),
        before
    );
    let leftovers: Vec<_> = fs::read_dir(root.join("w"))
        .expect("dir")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(leftovers.len(), 2, "no temporary left: {leftovers:?}");
}
