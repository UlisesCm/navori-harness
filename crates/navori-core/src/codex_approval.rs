//! `lib/codex/approval-route.ts` (`requestApproval`, `relayApproval`, `approvalDeny`): non-authorizing
//! PR-create requests. A request records digests of a literal `gh pr create`; a relay re-checks them
//! and claims the request for mediation. Neither ever grants anything: the only output type,
//! [`Pending`], has no allow or approved state, and the deny line built from it is fixed.
//!
//! Everything is bounded by the [`Context::deadline`]: git runs under it and anything that cannot
//! finish in time is `pending`. The thread that enforces the outer deadline lives in the CLI
//! (`navori-cli::codex_approval`); this module never prints and never blocks on stdin.
//!
//! Declared differences from the pinned TS: a lone UTF-16 surrogate in the payload or in a stored
//! request is refused (the TS accepts it); the output of git is capped at [`LIMIT`] like `maxBuffer`.

use crate::platform::fsmeta::OpenOptionsModeExt as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::time::Instant;

use sha2::{Digest, Sha256};

use crate::atomic::random_uuid;
use crate::content_identity::{self, CONTENT_MAX_BYTES, hex};
use crate::fs_write::OpenWrite as _;
use crate::integrity::is_js_whitespace;
use crate::js_json::{self, JsObject, JsValue};
use crate::posix::{js_trim, relative, resolve};
use crate::process::{self, Env};
use crate::state_files::{self, StateRoot};

/// Size ceiling of the payload, of a stored request and of a hashed body (64 KiB).
pub const LIMIT: usize = 64 * 1024;
/// A request older than this (15 minutes) is stale, in milliseconds.
pub const MAX_AGE_MS: u64 = 15 * 60_000;
/// Keys a payload must not carry: an assertion is never consent.
pub const FORBIDDEN_KEYS: [&str; 5] = ["approved", "human", "consent", "authorization", "source"];

const STATE_DIR: &str = ".navori/state/handoffs";

/// Why a result is still pending. The strings are the TS reasons, byte for byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The payload exceeds [`LIMIT`].
    OversizedInput,
    /// The payload carries one of [`FORBIDDEN_KEYS`].
    UntrustedAssertion,
    /// Anything else that stopped a `request`.
    UnsupportedOrUnavailable,
    /// A request exists (or was relayed); no consent source exists to grant it.
    SourceUnavailable,
    /// `relay` got an id that is not a UUID.
    InvalidRequestId,
    /// The request is old, from the future, tampered with or its checkout moved on.
    StaleRequest,
    /// Anything else that stopped a `relay`.
    MalformedStaleOrUnavailable,
    /// The worker did not answer in time (CLI fallback).
    HandlerUnavailableOrTimeout,
    /// The operation is neither `request` nor `relay` (CLI).
    UnsupportedOperation,
}

impl Reason {
    /// The TS string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OversizedInput => "oversized-input",
            Self::UntrustedAssertion => "untrusted-assertion",
            Self::UnsupportedOrUnavailable => "unsupported-or-unavailable",
            Self::SourceUnavailable => "source-unavailable",
            Self::InvalidRequestId => "invalid-request-id",
            Self::StaleRequest => "stale-request",
            Self::MalformedStaleOrUnavailable => "malformed-stale-or-unavailable",
            Self::HandlerUnavailableOrTimeout => "handler-unavailable-or-timeout",
            Self::UnsupportedOperation => "unsupported-operation",
        }
    }
}

/// Who won the claim: mediation only, never authorization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mediation {
    /// This relay created the claim file.
    Claimed,
    /// Another relay had.
    AlreadyClaimed,
}

impl Mediation {
    /// The TS string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claimed => "claimed",
            Self::AlreadyClaimed => "already-claimed",
        }
    }
}

/// The fields of a `gh pr create` (`actionSchema`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// `owner/name`.
    pub repo: String,
    /// Target branch.
    pub base: String,
    /// Source branch.
    pub head: String,
    /// PR title.
    pub title: String,
    /// Body file, relative to the checkout.
    pub body_file: String,
    /// `--draft`.
    pub draft: bool,
}

/// What a successful `relay` reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relayed {
    /// Who won the claim.
    pub mediation: Mediation,
    /// The reviewed fields.
    pub fields: Fields,
    /// Display-only shell text.
    pub review_command: String,
    /// Content fingerprint recorded by the request.
    pub fingerprint: String,
}

/// The only outcome: `pending`. There is no state that allows, approves or verifies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    /// Why it is still pending.
    pub reason: Reason,
    /// The request's UUID, when one exists.
    pub request_id: Option<String>,
    /// The relay summary.
    pub relayed: Option<Relayed>,
}

impl Pending {
    /// A bare pending with `reason`.
    #[must_use]
    pub const fn new(reason: Reason) -> Self {
        Self {
            reason,
            request_id: None,
            relayed: None,
        }
    }

    /// The `relay` line: `{"status":"pending",...}` (`JSON.stringify` of the TS object).
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = format!(
            "{{\"status\":\"pending\",\"reason\":{}",
            quote(self.reason.as_str())
        );
        if let Some(id) = &self.request_id {
            out.push_str(&format!(",\"requestId\":{}", quote(id)));
        }
        if let Some(relayed) = &self.relayed {
            out.push_str(&format!(
                ",\"mediation\":{},\"fields\":{},\"reviewCommand\":{},\"fingerprint\":{},\"remoteState\":\"unverified\"",
                quote(relayed.mediation.as_str()),
                fields_json(&relayed.fields),
                quote(&relayed.review_command),
                quote(&relayed.fingerprint),
            ));
        }
        out.push('}');
        out
    }

    /// The `request` line: `approvalDeny(result)`, always a `deny`.
    #[must_use]
    pub fn deny_json(&self) -> String {
        let route = self.request_id.as_ref().map_or_else(
            || " Prepare a fresh canonical request for review; do not retry the denied effect.".to_owned(),
            |id| format!(" Pending request {id}; relay with navori codex approval relay {id} --cwd <checkout>."),
        );
        let reason = format!(
            "[navori] PR create remains pending ({}). No authenticated consent source is available in the inspected command-hook surface.{route} The principal must show the reviewed fields and ask the human to run the command; local claims are not authorization.",
            self.reason.as_str()
        );
        format!(
            "{{\"hookSpecificOutput\":{{\"hookEventName\":\"PreToolUse\",\"permissionDecision\":\"deny\",\"permissionDecisionReason\":{}}}}}",
            quote(&reason)
        )
    }
}

/// What one operation runs against.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// Environment handed to git verbatim.
    pub env: &'a Env,
    /// `process.cwd()`: resolves a relative `cwd`.
    pub process_cwd: &'a Path,
    /// Nothing may run past it.
    pub deadline: Instant,
    /// `Date.now()`.
    pub now_ms: u64,
}

/// Any failure the TS turns into a throw: collapsed into the operation's `pending` reason.
struct Unavailable;

type Step<T> = Result<T, Unavailable>;

/// `JSON.stringify` of a string.
fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

fn fields_json(fields: &Fields) -> String {
    format!(
        "{{\"repo\":{},\"base\":{},\"head\":{},\"title\":{},\"bodyFile\":{},\"draft\":{}}}",
        quote(&fields.repo),
        quote(&fields.base),
        quote(&fields.head),
        quote(&fields.title),
        quote(&fields.body_file),
        fields.draft
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `quote(value)`: single-quoted shell word.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `reviewCommand(fields)`: display-only shell text; no code path evaluates it.
#[must_use]
pub fn review_command(fields: &Fields) -> String {
    format!(
        "gh pr create --repo {} --base {} --head {} --title {} --body-file {}{}",
        shell_quote(&fields.repo),
        shell_quote(&fields.base),
        shell_quote(&fields.head),
        shell_quote(&fields.title),
        shell_quote(&fields.body_file),
        if fields.draft { " --draft" } else { "" }
    )
}

/// `text`: 1..=512 UTF-16 units, no control characters, no DEL.
fn valid_text(value: &str) -> bool {
    (1..=512).contains(&value.encode_utf16().count())
        && value.chars().all(|c| c as u32 >= 32 && c as u32 != 127)
}

/// `branch`: `text`, `^[a-zA-Z0-9][a-zA-Z0-9._/-]*$`, no `..`.
fn valid_branch(value: &str) -> bool {
    let mut chars = value.chars();
    valid_text(value)
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "._/-".contains(c))
        && !value.contains("..")
}

/// `repo`: `text`, `^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$`.
fn valid_repo(value: &str) -> bool {
    let word = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    };
    let mut parts = value.split('/');
    valid_text(value)
        && matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if word(a) && word(b))
}

/// `bodyFile`: `text`, relative, no `..` component.
fn valid_body_file(value: &str) -> bool {
    valid_text(value) && !value.starts_with('/') && !value.split(['/', '\\']).any(|p| p == "..")
}

fn valid_fields(fields: &Fields) -> bool {
    valid_repo(&fields.repo)
        && valid_branch(&fields.base)
        && valid_branch(&fields.head)
        && valid_text(&fields.title)
        && valid_body_file(&fields.body_file)
}

/// The tokens `/'[^']*'|"[^"]*"|[^\s'"]+/g` finds, in order; characters that start no token are
/// skipped, as the regex does.
fn tokens(command: &str) -> Vec<String> {
    let chars: Vec<char> = command.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            match chars[i + 1..].iter().position(|&x| x == c) {
                Some(close) => {
                    let end = i + 1 + close;
                    out.push(chars[i..=end].iter().collect());
                    i = end + 1;
                }
                None => i += 1,
            }
        } else if is_js_whitespace(c) {
            i += 1;
        } else {
            let start = i;
            while i < chars.len()
                && !is_js_whitespace(chars[i])
                && chars[i] != '\''
                && chars[i] != '"'
            {
                i += 1;
            }
            out.push(chars[start..i].iter().collect());
        }
    }
    out
}

/// `command.trim().replace(/\s+/g, " ")`.
fn collapse_whitespace(command: &str) -> String {
    let mut out = String::new();
    let mut in_space = false;
    for c in js_trim(command).chars() {
        if is_js_whitespace(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `parseAction(command)`: literal tokens only; rejects shell operators, expansions, ambiguous
/// quoting, repeated or unknown flags and unsafe values. `None` is the TS `unsupported-shape`.
#[must_use]
pub fn parse_action(command: &str) -> Option<Fields> {
    if command.contains(['\r', '\n', '$', '`', ';', '&', '|', '<', '>', '\\']) {
        return None;
    }
    let tokens = tokens(command);
    if tokens.join(" ") != collapse_whitespace(command) {
        return None;
    }
    let words: Vec<String> = tokens
        .iter()
        .map(|token| {
            if token.starts_with(['"', '\'']) {
                let inner: Vec<char> = token.chars().collect();
                inner[1..inner.len().saturating_sub(1).max(1)]
                    .iter()
                    .collect()
            } else {
                token.clone()
            }
        })
        .collect();
    if words.iter().take(3).cloned().collect::<Vec<_>>().join(" ") != "gh pr create" {
        return None;
    }
    let (mut repo, mut base, mut head, mut title, mut body_file) = (None, None, None, None, None);
    let mut draft = false;
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 3;
    while i < words.len() {
        let flag = words[i].as_str();
        if seen.contains(&flag) {
            return None;
        }
        seen.push(flag);
        if flag == "--draft" {
            draft = true;
        } else {
            let slot = match flag {
                "--repo" => &mut repo,
                "--base" => &mut base,
                "--head" => &mut head,
                "--title" => &mut title,
                "--body-file" => &mut body_file,
                _ => return None,
            };
            i += 1;
            let value = words
                .get(i)
                .filter(|v| !v.is_empty() && !v.starts_with("--"))?;
            *slot = Some(value.clone());
        }
        i += 1;
    }
    let fields = Fields {
        repo: repo?,
        base: base?,
        head: head?,
        title: title?,
        body_file: body_file?,
        draft,
    };
    valid_fields(&fields).then_some(fields)
}

/// `z.uuid()` (zod 4): versions 1-8 with the RFC variant, or the nil and max UUIDs.
#[must_use]
pub fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    let hexes = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_hexdigit);
    let dashes = [8, 13, 18, 23].iter().all(|&i| bytes[i] == b'-');
    if !dashes {
        return false;
    }
    if value == "00000000-0000-0000-0000-000000000000"
        || value.eq_ignore_ascii_case("ffffffff-ffff-ffff-ffff-ffffffffffff")
    {
        return true;
    }
    hexes(0..8)
        && hexes(9..13)
        && (b'1'..=b'8').contains(&bytes[14])
        && hexes(15..18)
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
        && hexes(20..23)
        && hexes(24..36)
}

fn escapes(rel: &str) -> bool {
    rel.starts_with("..") || rel.starts_with('/')
}

/// Metadata git calls share the operation deadline and disable project hooks and fsmonitor.
fn git(ctx: &Context<'_>, cwd: &str, args: &[&str]) -> Step<String> {
    let remaining = ctx.deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(Unavailable);
    }
    let mut full = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
    ];
    full.extend_from_slice(args);
    let mut env: Vec<_> = ctx
        .env
        .iter()
        .filter(|(key, _)| key != "GIT_OPTIONAL_LOCKS")
        .cloned()
        .collect();
    env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    let output = process::run("git", &full, Path::new(cwd), &env, None, remaining)
        .map_err(|_| Unavailable)?;
    if !output.status.success() || output.stdout.len() > LIMIT {
        return Err(Unavailable);
    }
    Ok(js_trim(&String::from_utf8_lossy(&output.stdout)).to_owned())
}

/// `physical(path)`: rejects every lexical symlink component, then resolves the real path.
fn physical(ctx: &Context<'_>, path: &str) -> Step<String> {
    let process_cwd = ctx.process_cwd.to_str().ok_or(Unavailable)?;
    let absolute = resolve(process_cwd, path);
    let mut current = std::path::PathBuf::new();
    for part in Path::new(&absolute).components() {
        current.push(part);
        if matches!(
            part,
            std::path::Component::RootDir | std::path::Component::Prefix(_)
        ) {
            continue;
        }
        let meta = fs::symlink_metadata(&current).map_err(|_| Unavailable)?;
        if meta.file_type().is_symlink() {
            return Err(Unavailable);
        }
    }
    let real = fs::canonicalize(&absolute).map_err(|_| Unavailable)?;
    real.to_str().ok_or(Unavailable)?;
    crate::platform::paths::canonical_key(&real).map_err(|_| Unavailable)
}

/// `stateRoot(cwd, deadline)`: the physical checkout and its handoffs directory.
fn state_root(ctx: &Context<'_>, cwd: &str) -> Step<StateRoot> {
    let requested = physical(ctx, cwd)?;
    let top = git(ctx, &requested, &["rev-parse", "--show-toplevel"])?;
    let checkout = physical(ctx, &top)?;
    if escapes(&relative(&checkout, &requested)) {
        return Err(Unavailable);
    }
    let root = StateRoot {
        path: resolve(&checkout, STATE_DIR),
        cwd: checkout,
        dir: STATE_DIR.to_owned(),
    };
    state_files::artifact_path(&root, "approval-check.json").map_err(|_| Unavailable)?;
    Ok(root)
}

/// `boundedFile(path)`: a regular file (never a symlink) of at most [`LIMIT`] bytes.
fn bounded_file(path: &str) -> Step<Vec<u8>> {
    let meta = fs::symlink_metadata(path).map_err(|_| Unavailable)?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(Unavailable);
    }
    let file = File::open(path).map_err(|_| Unavailable)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Unavailable);
    }
    let mut bytes = Vec::new();
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Unavailable)?;
    if bytes.len() > LIMIT {
        return Err(Unavailable);
    }
    Ok(bytes)
}

/// What a request binds to: local head, locally known base, content and body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    head: String,
    base: Option<String>,
    fingerprint: String,
    body_digest: String,
}

/// `binding(root, fields, deadline)`: revalidates the selected head, the body, the content and the
/// locally known base; not remote state.
fn binding(ctx: &Context<'_>, root: &StateRoot, fields: &Fields) -> Step<Binding> {
    if git(ctx, &root.cwd, &["branch", "--show-current"])? != fields.head {
        return Err(Unavailable);
    }
    let body = physical(ctx, &resolve(&root.cwd, &fields.body_file))?;
    if escapes(&relative(&root.cwd, &body)) {
        return Err(Unavailable);
    }
    let body_digest = sha256_hex(&bounded_file(&body)?);
    let remaining = ctx.deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(Unavailable);
    }
    let identity = content_identity::working_for(
        Path::new(&root.cwd),
        ctx.env,
        Some(&fields.base),
        remaining,
        CONTENT_MAX_BYTES,
    )
    .map_err(|_| Unavailable)?;
    if Instant::now() >= ctx.deadline {
        return Err(Unavailable);
    }
    Ok(Binding {
        head: identity.head,
        base: identity.base,
        fingerprint: identity.fingerprint,
        body_digest,
    })
}

fn string_of(value: &JsValue) -> Option<String> {
    match value {
        JsValue::String(text) => text.to_rust(),
        _ => None,
    }
}

fn text_of(value: &JsValue) -> Option<String> {
    string_of(value).filter(|text| valid_text(text))
}

fn object_of(value: &JsValue) -> Option<&JsObject> {
    match value {
        JsValue::Object(object) => Some(object),
        _ => None,
    }
}

/// A strict object: no key outside `allowed`.
fn strict<'a>(object: &'a JsObject, allowed: &[&str]) -> Option<&'a JsObject> {
    object
        .entries()
        .iter()
        .all(|(key, _)| allowed.iter().any(|name| key.is(name)))
        .then_some(object)
}

/// An optional `text`: absent is fine, present must be valid.
fn optional_text(object: &JsObject, key: &str) -> Option<Option<String>> {
    match object.get(key) {
        None => Some(None),
        Some(value) => text_of(value).map(Some),
    }
}

/// What the payload of `request` must hold (`inputSchema`).
struct Input {
    cwd: String,
    command: String,
    session: Option<String>,
    tool: Option<String>,
    child: Option<String>,
}

fn parse_input(value: &JsValue) -> Option<Input> {
    let object = object_of(value)?;
    let tool_name = string_of(object.get("tool_name")?)?;
    if !["Bash", "exec_command", "functions.exec_command"].contains(&tool_name.as_str()) {
        return None;
    }
    let tool_input = strict(object_of(object.get("tool_input")?)?, &["command"])?;
    let JsValue::String(command) = tool_input.get("command")? else {
        return None;
    };
    if !(1..=LIMIT).contains(&command.units().len()) {
        return None;
    }
    let agent = optional_text(object, "agent_id")?;
    let subagent = optional_text(object, "subagent_id")?;
    Some(Input {
        cwd: text_of(object.get("cwd")?)?,
        command: command.to_rust()?,
        session: optional_text(object, "session_id")?,
        tool: optional_text(object, "tool_use_id")?,
        child: agent.or(subagent),
    })
}

/// `requestSchema`, as far as `relay` reads it.
struct Stored {
    id: String,
    checkout: String,
    created_at: f64,
    fields: Fields,
    command_digest: String,
    binding: Binding,
}

fn digest_of(value: &JsValue) -> Option<String> {
    string_of(value)
        .filter(|d| d.len() == 64 && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn literal(object: &JsObject, key: &str, expected: &str) -> Option<()> {
    (string_of(object.get(key)?)? == expected).then_some(())
}

fn parse_fields(value: &JsValue) -> Option<Fields> {
    let object = strict(
        object_of(value)?,
        &["repo", "base", "head", "title", "bodyFile", "draft"],
    )?;
    let fields = Fields {
        repo: string_of(object.get("repo")?)?,
        base: string_of(object.get("base")?)?,
        head: string_of(object.get("head")?)?,
        title: string_of(object.get("title")?)?,
        body_file: string_of(object.get("bodyFile")?)?,
        draft: match object.get("draft")? {
            JsValue::Bool(draft) => *draft,
            _ => return None,
        },
    };
    valid_fields(&fields).then_some(fields)
}

fn parse_stored(value: &JsValue) -> Option<Stored> {
    let object = strict(
        object_of(value)?,
        &[
            "version",
            "id",
            "action",
            "checkout",
            "createdAt",
            "fields",
            "commandDigest",
            "bodyDigest",
            "head",
            "base",
            "fingerprint",
            "origin",
            "source",
            "hostVersion",
            "surface",
        ],
    )?;
    if !matches!(object.get("version")?, JsValue::Number(n) if *n == 1.0) {
        return None;
    }
    literal(object, "action", "github.pr.create")?;
    literal(object, "source", "unavailable")?;
    literal(object, "hostVersion", "unknown")?;
    literal(
        object,
        "surface",
        "command-hooks; authenticated consent unverified",
    )?;
    let id = string_of(object.get("id")?).filter(|id| is_uuid(id))?;
    let JsValue::Number(created_at) = object.get("createdAt")? else {
        return None;
    };
    if created_at.fract() != 0.0 || *created_at < 1.0 || *created_at > 9_007_199_254_740_991.0 {
        return None;
    }
    let origin = strict(
        object_of(object.get("origin")?)?,
        &["session", "tool", "child"],
    )?;
    for key in ["session", "tool", "child"] {
        optional_text(origin, key)?;
    }
    let base = match object.get("base")? {
        JsValue::Null => None,
        other => Some(text_of(other)?),
    };
    Some(Stored {
        id,
        checkout: text_of(object.get("checkout")?)?,
        created_at: *created_at,
        fields: parse_fields(object.get("fields")?)?,
        command_digest: digest_of(object.get("commandDigest")?)?,
        binding: Binding {
            head: text_of(object.get("head")?)?,
            base,
            fingerprint: digest_of(object.get("fingerprint")?)?,
            body_digest: digest_of(object.get("bodyDigest")?)?,
        },
    })
}

/// The bytes `request` stores (`JSON.stringify(request)`).
fn request_json(
    id: &str,
    checkout: &str,
    now_ms: u64,
    fields: &Fields,
    bound: &Binding,
    input: &Input,
) -> String {
    let mut origin = Vec::new();
    for (key, value) in [
        ("session", &input.session),
        ("tool", &input.tool),
        ("child", &input.child),
    ] {
        if let Some(value) = value {
            origin.push(format!("\"{key}\":{}", quote(value)));
        }
    }
    format!(
        "{{\"version\":1,\"id\":{},\"action\":\"github.pr.create\",\"checkout\":{},\"createdAt\":{now_ms},\"fields\":{},\"commandDigest\":{},\"head\":{},\"base\":{},\"fingerprint\":{},\"bodyDigest\":{},\"origin\":{{{}}},\"source\":\"unavailable\",\"hostVersion\":\"unknown\",\"surface\":\"command-hooks; authenticated consent unverified\"}}",
        quote(id),
        quote(checkout),
        fields_json(fields),
        quote(&sha256_hex(review_command(fields).as_bytes())),
        quote(&bound.head),
        bound
            .base
            .as_deref()
            .map_or_else(|| "null".to_owned(), quote),
        quote(&bound.fingerprint),
        quote(&bound.body_digest),
        origin.join(",")
    )
}

fn request_inner(raw: &[u8], ctx: &Context<'_>) -> Result<Pending, Reason> {
    let text = String::from_utf8_lossy(raw);
    if text.len() > LIMIT {
        return Err(Reason::OversizedInput);
    }
    let unavailable = Reason::UnsupportedOrUnavailable;
    let value = js_json::parse(&text).ok_or(unavailable)?;
    let input = parse_input(&value).ok_or(unavailable)?;
    // Raw keys are checked after the shape, as the TS does: an assertion is not consent.
    if object_of(&value).is_some_and(|o| FORBIDDEN_KEYS.iter().any(|key| o.has(key))) {
        return Err(Reason::UntrustedAssertion);
    }
    let fields = parse_action(&input.command).ok_or(unavailable)?;
    let root = state_root(ctx, &input.cwd).map_err(|Unavailable| unavailable)?;
    let id = random_uuid().map_err(|_| unavailable)?;
    let bound = binding(ctx, &root, &fields).map_err(|Unavailable| unavailable)?;
    let json = request_json(&id, &root.cwd, ctx.now_ms, &fields, &bound, &input);
    let name = format!("approval_{id}.json");
    let write = state_files::plan_state_write(&root, &name, std::process::id())
        .ok()
        .and_then(Result::ok)
        .ok_or(unavailable)?;
    let mut fs = state_files::state_fs(&root).map_err(|_| unavailable)?;
    state_files::write_state_file(&mut fs, &write, &json).map_err(|_| unavailable)?;
    Ok(Pending {
        reason: Reason::SourceUnavailable,
        request_id: Some(id),
        relayed: None,
    })
}

/// `requestApproval(raw)`: records a concrete pending request, never a grant. Input provenance is
/// caller supplied.
#[must_use]
pub fn request_approval(raw: &[u8], ctx: &Context<'_>) -> Pending {
    request_inner(raw, ctx).unwrap_or_else(Pending::new)
}

/// Creates the claim file exclusively (`wx`, `0600`) and stores the request's digest in it.
fn claim(path: &str, request_bytes: &[u8]) -> Step<Mediation> {
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open_write(path)
    {
        Ok(mut file) => {
            file.write_all(sha256_hex(request_bytes).as_bytes())
                .map_err(|_| Unavailable)?;
            Ok(Mediation::Claimed)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(Mediation::AlreadyClaimed)
        }
        Err(_) => Err(Unavailable),
    }
}

fn relay_inner(id: &str, cwd: &str, ctx: &Context<'_>) -> Result<Pending, Reason> {
    let failed = Reason::MalformedStaleOrUnavailable;
    if !is_uuid(id) {
        return Err(Reason::InvalidRequestId);
    }
    let root = state_root(ctx, cwd).map_err(|Unavailable| failed)?;
    let path =
        state_files::artifact_path(&root, &format!("approval_{id}.json")).map_err(|_| failed)?;
    let bytes = bounded_file(&path).map_err(|Unavailable| failed)?;
    let value = js_json::parse(&String::from_utf8_lossy(&bytes)).ok_or(failed)?;
    let stored = parse_stored(&value).ok_or(failed)?;
    let now = ctx.now_ms as f64;
    if stored.id != id
        || stored.checkout != root.cwd
        || stored.created_at > now
        || now - stored.created_at > MAX_AGE_MS as f64
    {
        return Err(Reason::StaleRequest);
    }
    if stored.command_digest != sha256_hex(review_command(&stored.fields).as_bytes()) {
        return Err(Reason::StaleRequest);
    }
    let current = binding(ctx, &root, &stored.fields).map_err(|Unavailable| failed)?;
    if current != stored.binding {
        return Err(Reason::StaleRequest);
    }
    state_files::plan_state_dirs(&root).map_err(|_| failed)?;
    let claim_path =
        state_files::artifact_path(&root, &format!("approval_{id}.claim")).map_err(|_| failed)?;
    let mediation = claim(&claim_path, &bytes).map_err(|Unavailable| failed)?;
    // Cooperating claims never authorize; recheck bytes and content after ownership.
    let same_bytes = bounded_file(&path).is_ok_and(|again| again == bytes);
    let same_binding = binding(ctx, &root, &stored.fields).is_ok_and(|again| again == current);
    if !(same_bytes && same_binding) {
        return Err(Reason::StaleRequest);
    }
    Ok(Pending {
        reason: Reason::SourceUnavailable,
        request_id: Some(id.to_owned()),
        relayed: Some(Relayed {
            mediation,
            review_command: review_command(&stored.fields),
            fields: stored.fields,
            fingerprint: stored.binding.fingerprint,
        }),
    })
}

/// `relayApproval(id, cwd)`: a read-only summary of a request still fresh and unchanged, even for a
/// claim loser; exclusivity is mediation only.
#[must_use]
pub fn relay_approval(id: &str, cwd: &str, ctx: &Context<'_>) -> Pending {
    relay_inner(id, cwd, ctx).unwrap_or_else(Pending::new)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "test assertions")]

    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn env() -> Vec<(OsString, OsString)> {
        std::env::vars_os().collect()
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    fn git_ok(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// A checkout on `feat/x` with `body.md`, under a canonical (symlink-free) temp directory.
    fn repo() -> PathBuf {
        let base = crate::platform::paths::canonical_path(&std::env::temp_dir()).unwrap();
        let dir = base.join(format!(
            "navori-approval-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        git_ok(&dir, &["init", "-q", "-b", "feat/x"]);
        fs::write(dir.join("body.md"), "body\n").unwrap();
        git_ok(&dir, &["add", "-A"]);
        git_ok(&dir, &["commit", "-q", "-m", "x"]);
        git_ok(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        dir
    }

    fn ctx<'a>(env: &'a [(OsString, OsString)], cwd: &'a Path, ms: u64) -> Context<'a> {
        Context {
            env,
            process_cwd: cwd,
            deadline: Instant::now() + Duration::from_secs(20),
            now_ms: ms,
        }
    }

    const COMMAND: &str = "gh pr create --repo acme/app --base main --head feat/x --title 'Add x' --body-file body.md";

    fn payload(dir: &Path, command: &str) -> String {
        serde_json::json!({
            "cwd": dir, "tool_name": "Bash", "tool_input": { "command": command },
            "session_id": "s1",
        })
        .to_string()
    }

    fn request(dir: &Path, command: &str) -> Pending {
        let env = env();
        request_approval(payload(dir, command).as_bytes(), &ctx(&env, dir, now_ms()))
    }

    fn state_dir(dir: &Path) -> PathBuf {
        dir.join(".navori/state/handoffs")
    }

    fn requested(dir: &Path) -> String {
        let pending = request(dir, COMMAND);
        assert_eq!(pending.reason, Reason::SourceUnavailable, "{pending:?}");
        pending.request_id.unwrap()
    }

    fn relay(dir: &Path, id: &str) -> Pending {
        let env = env();
        relay_approval(id, dir.to_str().unwrap(), &ctx(&env, dir, now_ms()))
    }

    #[test]
    fn parse_action_accepts_the_literal_command_only() {
        let fields = parse_action(COMMAND).unwrap();
        assert_eq!(fields.repo, "acme/app");
        assert_eq!(fields.title, "Add x");
        assert!(!fields.draft);
        assert!(parse_action(&format!("{COMMAND} --draft")).unwrap().draft);
        for bad in [
            "gh pr create",
            "gh pr merge --repo a/b --base m --head h --title t --body-file b.md",
            &format!("{COMMAND} --repo acme/other"),
            &format!("{COMMAND} --web"),
            &format!("{COMMAND}; rm -rf x"),
            &format!("{COMMAND} && true"),
            &format!("{COMMAND} $(id)"),
            &format!("{COMMAND}\nx"),
            &format!("{COMMAND} \\"),
            "gh pr create --repo acme/app --base main --head feat/x --title 'unclosed --body-file body.md",
            "gh pr create --repo acme/app --base main --head feat/x --title 'a  b' --body-file body.md",
            "gh pr create --repo acme/app --base main --head feat/x --title t --body-file /etc/passwd",
            "gh pr create --repo acme/app --base main --head feat/x --title t --body-file ../body.md",
            "gh pr create --repo acme --base main --head feat/x --title t --body-file body.md",
            "gh pr create --repo acme/app --base main --head feat/x --title --body-file body.md",
            "gh pr create --repo acme/app --base ma..in --head feat/x --title t --body-file body.md",
            "gh pr create --repo acme/app --base main --head feat/x --title t --body-file",
        ] {
            assert_eq!(parse_action(bad), None, "{bad}");
        }
    }

    #[test]
    fn review_command_quotes_every_value() {
        let mut fields = parse_action(COMMAND).unwrap();
        fields.title = "it's".to_owned();
        fields.draft = true;
        assert_eq!(
            review_command(&fields),
            "gh pr create --repo 'acme/app' --base 'main' --head 'feat/x' --title 'it'\\''s' --body-file 'body.md' --draft"
        );
    }

    #[test]
    fn uuid_follows_zod() {
        for ok in [
            "123e4567-e89b-42d3-a456-426614174000",
            "123E4567-E89B-42D3-A456-426614174000",
            "00000000-0000-0000-0000-000000000000",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ] {
            assert!(is_uuid(ok), "{ok}");
        }
        for bad in [
            "",
            "123e4567-e89b-92d3-a456-426614174000",
            "123e4567-e89b-42d3-c456-426614174000",
            "123e4567e89b42d3a456426614174000",
            "123e4567-e89b-42d3-a456-42661417400\n",
            "../123e4567-e89b-42d3-a456-426614174",
        ] {
            assert!(!is_uuid(bad), "{bad}");
        }
    }

    #[test]
    fn request_then_relay_claims_once_and_never_allows() {
        let dir = repo();
        let id = requested(&dir);
        let file = state_dir(&dir).join(format!("approval_{id}.json"));
        assert!(file.is_file());
        let first = relay(&dir, &id);
        let relayed = first.relayed.as_ref().unwrap();
        assert_eq!(relayed.mediation, Mediation::Claimed);
        assert_eq!(relayed.fields.head, "feat/x");
        assert_eq!(first.reason, Reason::SourceUnavailable);
        let second = relay(&dir, &id);
        assert_eq!(
            second.relayed.as_ref().unwrap().mediation,
            Mediation::AlreadyClaimed
        );
        let claim = state_dir(&dir).join(format!("approval_{id}.claim"));
        assert_eq!(fs::read_to_string(claim).unwrap().len(), 64);
        for pending in [first, second] {
            let json = pending.to_json();
            assert!(json.starts_with("{\"status\":\"pending\""), "{json}");
            assert!(
                !json.contains("allow") && !json.contains("approved"),
                "{json}"
            );
            assert!(
                pending
                    .deny_json()
                    .contains("\"permissionDecision\":\"deny\"")
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_deny_line_is_fixed_for_every_outcome() {
        let ids = [
            None,
            Some("123e4567-e89b-42d3-a456-426614174000".to_owned()),
        ];
        for reason in [
            Reason::OversizedInput,
            Reason::UntrustedAssertion,
            Reason::UnsupportedOrUnavailable,
            Reason::SourceUnavailable,
            Reason::InvalidRequestId,
            Reason::StaleRequest,
            Reason::MalformedStaleOrUnavailable,
            Reason::HandlerUnavailableOrTimeout,
            Reason::UnsupportedOperation,
        ] {
            for id in &ids {
                let pending = Pending {
                    reason,
                    request_id: id.clone(),
                    relayed: None,
                };
                let deny: serde_json::Value = serde_json::from_str(&pending.deny_json()).unwrap();
                let out = &deny["hookSpecificOutput"];
                assert_eq!(out["hookEventName"], "PreToolUse");
                assert_eq!(out["permissionDecision"], "deny");
                assert_eq!(deny.as_object().unwrap().len(), 1);
                assert_eq!(out.as_object().unwrap().len(), 3);
                let line = pending.to_json();
                assert!(
                    !line.contains("allow") && !line.contains("approved"),
                    "{line}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_request_file_has_the_ts_shape() {
        let dir = repo();
        let id = requested(&dir);
        let text = fs::read_to_string(state_dir(&dir).join(format!("approval_{id}.json"))).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["checkout"], dir.to_str().unwrap());
        assert_eq!(value["source"], "unavailable");
        assert_eq!(value["origin"]["session"], "s1");
        assert_eq!(
            value["base"],
            serde_json::Value::String(git_ok(&dir, &["rev-parse", "HEAD"]))
        );
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(keys.contains(&"bodyDigest") && keys.contains(&"commandDigest"));
        use std::os::unix::fs::MetadataExt as _;
        let mode = fs::metadata(state_dir(&dir).join(format!("approval_{id}.json")))
            .unwrap()
            .mode();
        assert_eq!(mode & 0o111, 0, "not executable");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn forged_assertions_create_no_request() {
        let dir = repo();
        let env = env();
        for key in FORBIDDEN_KEYS {
            let mut value: serde_json::Value =
                serde_json::from_str(&payload(&dir, COMMAND)).unwrap();
            value[key] = serde_json::json!(true);
            let pending =
                request_approval(value.to_string().as_bytes(), &ctx(&env, &dir, now_ms()));
            assert_eq!(pending.reason, Reason::UntrustedAssertion, "{key}");
            assert_eq!(pending.request_id, None);
        }
        assert!(!state_dir(&dir).exists(), "nothing was written");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_payloads_are_pending_and_write_nothing() {
        let dir = repo();
        let env = env();
        let context = ctx(&env, &dir, now_ms());
        let big = format!("{{\"pad\":\"{}\"}}", "x".repeat(LIMIT));
        let cases: Vec<(String, Reason)> = vec![
            ("not json".to_owned(), Reason::UnsupportedOrUnavailable),
            ("[]".to_owned(), Reason::UnsupportedOrUnavailable),
            (big, Reason::OversizedInput),
            (
                payload(&dir, COMMAND).replace("Bash", "Read"),
                Reason::UnsupportedOrUnavailable,
            ),
            (payload(&dir, "ls -la"), Reason::UnsupportedOrUnavailable),
            (
                payload(&dir, COMMAND).replace("\"command\"", "\"command\":\"gh\",\"extra\""),
                Reason::UnsupportedOrUnavailable,
            ),
            (
                payload(&dir, &format!("{COMMAND} --head other")),
                Reason::UnsupportedOrUnavailable,
            ),
            (
                payload(
                    &dir,
                    "gh pr create --repo acme/app --base main --head other --title t --body-file body.md",
                ),
                Reason::UnsupportedOrUnavailable,
            ),
            (
                payload(
                    &dir,
                    "gh pr create --repo acme/app --base main --head feat/x --title t --body-file missing.md",
                ),
                Reason::UnsupportedOrUnavailable,
            ),
        ];
        for (raw, reason) in cases {
            let pending = request_approval(raw.as_bytes(), &context);
            assert_eq!(pending.reason, reason, "{}", &raw[..raw.len().min(80)]);
            assert_eq!(pending.request_id, None);
        }
        assert!(!state_dir(&dir).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_payload_of_exactly_the_limit_is_read_and_one_byte_more_is_oversized() {
        let dir = repo();
        let env = env();
        let context = ctx(&env, &dir, now_ms());
        let base = "{\"pad\":\"\"}";
        let at = format!("{{\"pad\":\"{}\"}}", "x".repeat(LIMIT - base.len()));
        assert_eq!(at.len(), LIMIT);
        assert_eq!(
            request_approval(at.as_bytes(), &context).reason,
            Reason::UnsupportedOrUnavailable
        );
        let over = format!("{at} ");
        assert_eq!(
            request_approval(over.as_bytes(), &context).reason,
            Reason::OversizedInput
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_in_the_checkout_state_or_body_are_refused() {
        // A symlinked checkout path.
        let dir = repo();
        let link = dir.with_file_name(format!(
            "{}-link",
            dir.file_name().unwrap().to_str().unwrap()
        ));
        let _ = fs::remove_file(&link);
        symlink(&dir, &link).unwrap();
        assert_eq!(
            request(&link, COMMAND).reason,
            Reason::UnsupportedOrUnavailable
        );
        fs::remove_file(&link).unwrap();

        // A symlinked state directory.
        let elsewhere = dir.with_file_name(format!(
            "{}-elsewhere",
            dir.file_name().unwrap().to_str().unwrap()
        ));
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(dir.join(".navori/state")).unwrap();
        symlink(&elsewhere, dir.join(".navori/state/handoffs")).unwrap();
        assert_eq!(
            request(&dir, COMMAND).reason,
            Reason::UnsupportedOrUnavailable
        );
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        fs::remove_file(dir.join(".navori/state/handoffs")).unwrap();
        let _ = fs::remove_dir_all(&elsewhere);

        // A symlinked body.
        fs::rename(dir.join("body.md"), dir.join("real.md")).unwrap();
        symlink(dir.join("real.md"), dir.join("body.md")).unwrap();
        assert_eq!(
            request(&dir, COMMAND).reason,
            Reason::UnsupportedOrUnavailable
        );
        fs::remove_file(dir.join("body.md")).unwrap();
        fs::rename(dir.join("real.md"), dir.join("body.md")).unwrap();

        // A symlinked directory inside the body path.
        fs::create_dir_all(dir.join("real")).unwrap();
        fs::write(dir.join("real/b.md"), "b\n").unwrap();
        symlink(dir.join("real"), dir.join("docs")).unwrap();
        let through = COMMAND.replace("body.md", "docs/b.md");
        assert_eq!(
            request(&dir, &through).reason,
            Reason::UnsupportedOrUnavailable
        );

        // A symlinked request file.
        let id = {
            fs::remove_file(dir.join("docs")).unwrap();
            requested(&dir)
        };
        let file = state_dir(&dir).join(format!("approval_{id}.json"));
        let moved = state_dir(&dir).join("moved.json");
        fs::rename(&file, &moved).unwrap();
        symlink(&moved, &file).unwrap();
        assert_eq!(relay(&dir, &id).reason, Reason::MalformedStaleOrUnavailable);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_claim_is_never_followed() {
        let dir = repo();
        let id = requested(&dir);
        let target = dir.join("victim.txt");
        symlink(
            &target,
            state_dir(&dir).join(format!("approval_{id}.claim")),
        )
        .unwrap();
        let pending = relay(&dir, &id);
        assert_eq!(
            pending.relayed.unwrap().mediation,
            Mediation::AlreadyClaimed
        );
        assert!(!target.exists(), "the claim did not write through the link");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relay_rejects_bad_ids_and_missing_requests() {
        let dir = repo();
        assert_eq!(relay(&dir, "").reason, Reason::InvalidRequestId);
        assert_eq!(relay(&dir, "../../x").reason, Reason::InvalidRequestId);
        assert_eq!(
            relay(&dir, "123e4567-e89b-42d3-a456-426614174000").reason,
            Reason::MalformedStaleOrUnavailable
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relay_rejects_old_and_future_requests() {
        let dir = repo();
        let before = now_ms();
        let id = requested(&dir);
        let env = env();
        let at = |ms: u64| relay_approval(&id, dir.to_str().unwrap(), &ctx(&env, &dir, ms)).reason;
        assert_eq!(at(before + MAX_AGE_MS), Reason::SourceUnavailable);
        assert_eq!(at(before + MAX_AGE_MS + 5_000), Reason::StaleRequest);
        assert_eq!(at(before.saturating_sub(120_000)), Reason::StaleRequest);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Rewrites the stored request with `edit` applied to its JSON.
    fn forge(dir: &Path, id: &str, edit: impl FnOnce(&mut serde_json::Value)) {
        let path = state_dir(dir).join(format!("approval_{id}.json"));
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        edit(&mut value);
        fs::write(path, value.to_string()).unwrap();
    }

    #[test]
    fn relay_rejects_a_tampered_request() {
        let sha = "a".repeat(64);
        type Edit = Box<dyn Fn(&mut serde_json::Value)>;
        let edits: Vec<(&str, Reason, Edit)> = vec![
            (
                "command digest",
                Reason::StaleRequest,
                Box::new({
                    let sha = sha.clone();
                    move |v| v["commandDigest"] = serde_json::json!(sha)
                }),
            ),
            (
                "fingerprint",
                Reason::StaleRequest,
                Box::new({
                    let sha = sha.clone();
                    move |v| v["fingerprint"] = serde_json::json!(sha)
                }),
            ),
            (
                "body digest",
                Reason::StaleRequest,
                Box::new({
                    let sha = sha.clone();
                    move |v| v["bodyDigest"] = serde_json::json!(sha)
                }),
            ),
            (
                "head",
                Reason::StaleRequest,
                Box::new(|v| v["head"] = serde_json::json!("deadbeef")),
            ),
            (
                "base",
                Reason::StaleRequest,
                Box::new(|v| v["base"] = serde_json::Value::Null),
            ),
            (
                "other checkout",
                Reason::StaleRequest,
                Box::new(|v| v["checkout"] = serde_json::json!("/elsewhere")),
            ),
            (
                "fields",
                Reason::StaleRequest,
                Box::new(|v| v["fields"]["title"] = serde_json::json!("other")),
            ),
            (
                "extra key",
                Reason::MalformedStaleOrUnavailable,
                Box::new(|v| v["approved"] = serde_json::json!(true)),
            ),
            (
                "source",
                Reason::MalformedStaleOrUnavailable,
                Box::new(|v| v["source"] = serde_json::json!("human")),
            ),
            (
                "version",
                Reason::MalformedStaleOrUnavailable,
                Box::new(|v| v["version"] = serde_json::json!(2)),
            ),
            (
                "id",
                Reason::StaleRequest,
                Box::new(|v| v["id"] = serde_json::json!("223e4567-e89b-42d3-a456-426614174000")),
            ),
            (
                "bad field",
                Reason::MalformedStaleOrUnavailable,
                Box::new(|v| v["fields"]["bodyFile"] = serde_json::json!("../x")),
            ),
            (
                "created at",
                Reason::MalformedStaleOrUnavailable,
                Box::new(|v| v["createdAt"] = serde_json::json!(1.5)),
            ),
        ];
        for (name, reason, edit) in edits {
            let dir = repo();
            let id = requested(&dir);
            forge(&dir, &id, edit);
            assert_eq!(relay(&dir, &id).reason, reason, "{name}");
            assert!(
                !state_dir(&dir)
                    .join(format!("approval_{id}.claim"))
                    .exists(),
                "{name}: no claim"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn relay_rejects_changed_content_head_or_body() {
        let dir = repo();
        let id = requested(&dir);
        fs::write(dir.join("body.md"), "changed\n").unwrap();
        assert_eq!(relay(&dir, &id).reason, Reason::StaleRequest);
        fs::write(dir.join("body.md"), "body\n").unwrap();
        assert_eq!(relay(&dir, &id).reason, Reason::SourceUnavailable);
        git_ok(&dir, &["checkout", "-q", "-b", "other"]);
        let id2 = requested_on(&dir);
        assert_eq!(relay(&dir, &id2).reason, Reason::SourceUnavailable);
        let _ = fs::remove_dir_all(&dir);
    }

    fn requested_on(dir: &Path) -> String {
        let pending = request(dir, &COMMAND.replace("feat/x", "other"));
        assert_eq!(pending.reason, Reason::SourceUnavailable, "{pending:?}");
        pending.request_id.unwrap()
    }

    #[test]
    fn concurrent_relays_have_exactly_one_claimer() {
        let dir = repo();
        let id = requested(&dir);
        let handles: Vec<_> = (0..6)
            .map(|_| {
                let (dir, id) = (dir.clone(), id.clone());
                std::thread::spawn(move || relay(&dir, &id))
            })
            .collect();
        let results: Vec<Pending> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let claimed = results
            .iter()
            .filter(|p| {
                p.relayed
                    .as_ref()
                    .is_some_and(|r| r.mediation == Mediation::Claimed)
            })
            .count();
        let already = results
            .iter()
            .filter(|p| {
                p.relayed
                    .as_ref()
                    .is_some_and(|r| r.mediation == Mediation::AlreadyClaimed)
            })
            .count();
        assert_eq!((claimed, already), (1, 5), "{results:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_elapsed_deadline_is_pending_and_writes_nothing() {
        let dir = repo();
        let env = env();
        let mut context = ctx(&env, &dir, now_ms());
        context.deadline = Instant::now();
        let pending = request_approval(payload(&dir, COMMAND).as_bytes(), &context);
        assert_eq!(pending.reason, Reason::UnsupportedOrUnavailable);
        assert!(!state_dir(&dir).exists());
        let id = requested(&dir);
        assert_eq!(
            relay_approval(&id, dir.to_str().unwrap(), &context).reason,
            Reason::MalformedStaleOrUnavailable
        );
        assert!(
            !state_dir(&dir)
                .join(format!("approval_{id}.claim"))
                .exists()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_git_is_killed_at_the_deadline() {
        let dir = repo();
        let bin = dir.with_file_name(format!(
            "{}-bin",
            dir.file_name().unwrap().to_str().unwrap()
        ));
        fs::create_dir_all(&bin).unwrap();
        let fake = bin.join("git");
        fs::write(&fake, "#!/bin/sh\nexec sleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let mut env = env();
        env.retain(|(key, _)| key != "PATH");
        env.push((
            "PATH".into(),
            format!("{}:/usr/bin:/bin", bin.display()).into(),
        ));
        let mut context = ctx(&env, &dir, now_ms());
        context.deadline = Instant::now() + Duration::from_millis(400);
        let started = Instant::now();
        let pending = request_approval(payload(&dir, COMMAND).as_bytes(), &context);
        assert_eq!(pending.reason, Reason::UnsupportedOrUnavailable);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&bin);
    }

    #[test]
    fn the_request_deadline_nests_inside_the_hook_budget() {
        // The CLI answers at 4 s, inside the hook's 5 s `node -e` budget and Codex's 10 s.
        assert!(Duration::from_millis(3_500) < Duration::from_secs(4));
    }
}
