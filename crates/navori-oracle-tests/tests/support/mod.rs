//! One persistent Node process per test binary that imports the real TS modules (Node 24 strips
//! types natively) and answers one JSON request per line with one JSON reply per line.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;

/// Root of the frozen TS tree the parity tests import: `$NAVORI_FROZEN_TS`, else
/// `target/frozen-ts/<commit of packaging/legacy.json>` (see `scripts/js/frozen-ts.mjs`).
///
/// # Panics
/// Names `bun run frozen-ts` when the tree has not been prepared.
#[must_use]
#[allow(
    clippy::expect_used,
    reason = "test support: a missing pin is a setup error"
)]
pub fn frozen_root() -> PathBuf {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = std::env::var_os("NAVORI_FROZEN_TS").map_or_else(
        || {
            let pin: Value = serde_json::from_str(
                &std::fs::read_to_string(repo.join("packaging/legacy.json"))
                    .expect("read packaging/legacy.json"),
            )
            .expect("parse packaging/legacy.json");
            let commit = pin["commit"].as_str().expect("legacy.json has a commit");
            repo.join("target/frozen-ts").join(commit)
        },
        PathBuf::from,
    );
    assert!(
        root.join("packages/cli/src/index.ts").is_file(),
        "frozen TS tree not found at {}: run `bun run frozen-ts` (or set NAVORI_FROZEN_TS)",
        root.display()
    );
    root
}

/// Absolute path of a file under the frozen `packages/cli/src`, as a `file://` URL for `import()`.
#[must_use]
pub fn cli_module(relative: &str) -> String {
    let path = frozen_root().join("packages/cli/src").join(relative);
    let absolute = path.canonicalize().unwrap_or(path);
    format!("file://{}", absolute.display())
}

/// Whether the divergence `id` of `scripts/js/rust-oracle/divergences.json` is declared: the frozen
/// TS predates a change dev made on purpose, so the parity test replaces the inputs the pinned TS
/// answers differently by their pristine twin, and a Rust test pins the new behaviour instead.
///
/// # Panics
/// On an id the registry does not know, so removing an entry (after a re-pin) also forces removing
/// its guard from the tests.
#[must_use]
#[allow(
    clippy::expect_used,
    reason = "test support: an unreadable registry is a setup error"
)]
#[allow(
    dead_code,
    reason = "shared module: only some test binaries guard a divergence"
)]
pub fn declared(id: &str) -> bool {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/js/rust-oracle/divergences.json");
    let registry: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read divergences.json"))
            .expect("parse divergences.json");
    assert!(
        registry
            .as_array()
            .is_some_and(|entries| entries.iter().any(|e| e["id"] == id)),
        "divergence `{id}` is not in {}",
        path.display()
    );
    true
}

/// The config with `plugins.tgrep.enabled` forced on (unchanged when the text is not a JSON
/// object).
///
/// Divergence `guard-without-tgrep`: with no plugin supplying the tgrep lane Rust signs the guard
/// natively and the pinned TS leaves it unsigned, so a parity test that cannot compare that render
/// renders the tgrep-on twin instead and keeps everything else compared.
#[must_use]
#[allow(
    dead_code,
    reason = "shared module: only some test binaries guard a divergence"
)]
pub fn tgrep_on_twin(config: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(config) else {
        return config.to_owned();
    };
    if let Some(root) = value.as_object_mut()
        && let Some(plugins) = root
            .entry("plugins")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
    {
        plugins.insert("tgrep".to_owned(), serde_json::json!({ "enabled": true }));
    }
    value.to_string()
}

/// Whether some `(path, content)` of a render's pending writes is a `guard-destructive.sh` that
/// Rust signed natively (the `# navori:native-hook` header) without the tgrep lane block.
#[must_use]
#[allow(
    dead_code,
    reason = "shared module: only some test binaries guard a divergence"
)]
pub fn signs_guard_without_lane(pending: &[(String, String)]) -> bool {
    pending.iter().any(|(rel, content)| {
        rel.ends_with("/hooks/guard-destructive.sh")
            && content.starts_with("# navori:native-hook ")
            && !navori_core::manifest::script_has_block(content.as_bytes(), "tgrep-search-lane")
    })
}

/// `config`, or its tgrep-on twin when `probe` (the engine's Rust plan on a fresh repo, as pending
/// `(path, content)` writes) signs the guard without the lane, so only the configs that hit the
/// divergence `guard-without-tgrep` stop being compared against the pinned TS. The caller gates
/// it on `declared("guard-without-tgrep")`.
#[must_use]
#[allow(
    dead_code,
    reason = "shared module: only some test binaries guard a divergence"
)]
pub fn guard_twin(config: &str, probe: impl Fn(&str) -> Vec<(String, String)>) -> String {
    if signs_guard_without_lane(&probe(config)) {
        tgrep_on_twin(config)
    } else {
        config.to_owned()
    }
}

/// Running bridge. `handler` is the body of `async (request) => reply` in the generated script.
pub struct Bridge {
    // Held so the child lives as long as the bridge; closing stdin makes it exit.
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Bridge {
    /// Starts `node` with `prelude` (imports) and a request handler body.
    ///
    /// # Errors
    /// Fails when `node` cannot be spawned.
    pub fn start(prelude: &str, handler: &str) -> Result<Self, String> {
        let script = format!(
            "{prelude}\nconst handle = async (request) => {{ {handler} }};\n\
             const rl = (await import('node:readline')).createInterface({{ input: process.stdin, terminal: false }});\n\
             for await (const line of rl) {{\n\
               let reply;\n\
               try {{ reply = {{ ok: await handle(JSON.parse(line)) }}; }}\n\
               catch (error) {{ reply = {{ error: String(error && error.message || error) }}; }}\n\
               process.stdout.write(JSON.stringify(reply) + '\\n');\n\
             }}\n"
        );
        let mut child = Command::new("node")
            .args(["--input-type=module", "--no-warnings", "-e", &script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start node: {e}"))?;
        let stdin = child.stdin.take().ok_or("node has no stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("node has no stdout")?);
        Ok(Self {
            _child: child,
            stdin,
            stdout,
        })
    }

    /// Sends one request and returns the handler's value.
    ///
    /// # Errors
    /// Fails on transport errors or when the handler threw.
    pub fn ask(&mut self, request: &Value) -> Result<Value, String> {
        // Node's readline also breaks lines on U+2028/U+2029, which serde_json leaves raw; escape
        // them in the transport only, never in the data.
        let line = request
            .to_string()
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        writeln!(self.stdin, "{line}").map_err(|e| format!("write to node: {e}"))?;
        self.stdin
            .flush()
            .map_err(|e| format!("flush to node: {e}"))?;
        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| format!("read from node: {e}"))?;
        if read == 0 {
            return Err("node closed its stdout".to_owned());
        }
        let mut reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        if let Some(error) = reply.get("error") {
            return Err(format!("node handler failed: {error}"));
        }
        Ok(reply["ok"].take())
    }
}

/// Process-wide bridge, created on first use.
pub struct Shared {
    cell: OnceLock<Mutex<Result<Bridge, String>>>,
    prelude: fn() -> String,
    handler: &'static str,
}

impl Shared {
    /// Declares a lazily started bridge.
    #[must_use]
    pub const fn new(prelude: fn() -> String, handler: &'static str) -> Self {
        Self {
            cell: OnceLock::new(),
            prelude,
            handler,
        }
    }

    /// Sends one request through the shared bridge.
    ///
    /// # Errors
    /// Fails when the bridge could not start or the request failed.
    pub fn ask(&self, request: &Value) -> Result<Value, String> {
        let mutex = self
            .cell
            .get_or_init(|| Mutex::new(Bridge::start(&(self.prelude)(), self.handler)));
        let mut guard = mutex.lock().map_err(|_| "node mutex poisoned".to_owned())?;
        match guard.as_mut() {
            Ok(bridge) => bridge.ask(request),
            Err(error) => Err(error.clone()),
        }
    }
}

#[allow(
    dead_code,
    reason = "only the engine parity tests compare whole replies"
)]
/// Where two replies first differ: the key path and a window of each side.
pub fn first_difference(ts: &Value, rust: &Value) -> String {
    fn walk(path: &str, a: &Value, b: &Value) -> Option<String> {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                let keys: std::collections::BTreeSet<&String> = x.keys().chain(y.keys()).collect();
                keys.into_iter().find_map(|k| {
                    walk(
                        &format!("{path}.{k}"),
                        x.get(k).unwrap_or(&Value::Null),
                        y.get(k).unwrap_or(&Value::Null),
                    )
                })
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
                .iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (p, q))| walk(&format!("{path}[{i}]"), p, q)),
            (Value::String(x), Value::String(y)) if x != y => {
                let at = x.chars().zip(y.chars()).take_while(|(p, q)| p == q).count();
                let window = |s: &str| {
                    s.chars()
                        .skip(at.saturating_sub(80))
                        .take(240)
                        .collect::<String>()
                };
                Some(format!(
                    "{path} at char {at}:\n  ts   {:?}\n  rust {:?}",
                    window(x),
                    window(y)
                ))
            }
            _ if a != b => Some(format!("{path}:\n  ts   {a}\n  rust {b}")),
            _ => None,
        }
    }
    walk("$", ts, rust).unwrap_or_default()
}
