//! `navori_core::render::{presets, library_skills}` against the real TS (spec 0058 T14): every
//! bundled preset, generated local presets and the lib-skill registry.

mod support;

use std::path::PathBuf;

use navori_core::diagnose::detect::{DetectedProject, detect_project};
use navori_core::process::RealRunner;
use navori_core::render::library_skills::{
    LIBRARY_SKILL_SIGNALS, LIBRARY_SKILLS, MIGRATION_PAIRS, MIN_ADOPTION_FILES,
    MIN_PREFERRED_RATIO, REMOVED_LIB_SKILL_SUCCESSORS, REMOVED_LIB_SKILLS,
};
use navori_core::render::presets::{AssetRoot, dropped_libraries_warnings, load_preset};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use serde_json::{Value, json};
use support::{Shared, cli_module};

fn prelude() -> String {
    let detect = format!(
        "\nconst d = await import({:?});",
        cli_module("lib/diagnose/detect.ts")
    );
    detect
        + &format!(
            "const p = await import({:?});\nconst l = await import({:?});\nconst b = await import({:?});\n\
         const fs = await import('node:fs');\nconst path = await import('node:path');\n\
         const cp = await import('node:child_process');",
            cli_module("lib/config/presets.ts"),
            cli_module("lib/assets/library-skills.ts"),
            cli_module("lib/render/bundled-assets.ts"),
        )
}

static NODE: Shared = Shared::new(
    prelude,
    "if (request.op === 'signals') return [l.LIBRARY_SKILLS.map((s) => [s.id, s.deps, s.paths ?? [], s.minMajor ?? null]), l.MIGRATION_PAIRS.map((m) => [m.legacy, m.preferred, m.domain]), l.MIN_ADOPTION_FILES, l.MIN_PREFERRED_RATIO];\n\
     if (request.op === 'detect') {\n\
       fs.rmSync(request.dir, { recursive: true, force: true });\n\
       for (const [rel, text] of request.files) {\n\
         fs.mkdirSync(path.dirname(path.join(request.dir, rel)), { recursive: true });\n\
         fs.writeFileSync(path.join(request.dir, rel), text);\n\
       }\n\
       for (const args of request.git) cp.spawnSync('git', ['-C', request.dir, ...args], { stdio: 'ignore' });\n\
       return d.detectProject(request.dir);\n\
     }\n\
     if (request.op === 'registry') return [l.LIBRARY_SKILLS.map((s) => [s.id, s.label]), l.REMOVED_LIB_SKILLS, Object.entries(l.REMOVED_LIB_SKILL_SUCCESSORS)];\n\
     if (request.op === 'bundled') return fs.readdirSync(path.join(b.getCoreRoot(), 'core-assets/presets')).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -5)).sort();\n\
     if (request.local !== null) {\n\
       const dir = path.join(request.root, '.navori/presets', request.id);\n\
       fs.rmSync(path.join(request.root, '.navori'), { recursive: true, force: true });\n\
       fs.mkdirSync(dir, { recursive: true });\n\
       fs.writeFileSync(path.join(dir, `${request.id}.json`), request.local);\n\
     } else { fs.rmSync(path.join(request.root, '.navori'), { recursive: true, force: true }); }\n\
     try {\n\
       const loaded = p.loadPreset(request.id, request.root);\n\
       if (loaded === null) return { none: true };\n\
       return { def: JSON.stringify(loaded.def), source: loaded.source, dropped: loaded.droppedLibraries, warnings: p.droppedLibrariesWarnings(loaded) };\n\
     } catch (e) { if (e instanceof p.PresetError) return { error: true }; throw e; }",
);

fn rust_load(id: &str, root: &std::path::Path) -> Value {
    match load_preset(id, root) {
        Err(_) => json!({ "error": true }),
        Ok(None) => json!({ "none": true }),
        Ok(Some(loaded)) => {
            // Text, not `Value`: serde_json sorts object keys, and zod's key order is part of the port.
            let def = loaded.def.stringify(None);
            let source = match loaded.asset_root {
                AssetRoot::Local(_) => "local",
                AssetRoot::Bundled => "bundled",
            };
            json!({
                "def": def,
                "source": source,
                "dropped": loaded.dropped_libraries,
                "warnings": dropped_libraries_warnings(Some(&loaded)),
            })
        }
    }
}

fn temp_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "navori-presets-parity-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

// Covers: R41
#[test]
fn registry_and_every_bundled_preset_match() -> Result<(), String> {
    let ts = NODE.ask(&json!({ "op": "registry" }))?;
    let rust = json!([
        LIBRARY_SKILLS,
        REMOVED_LIB_SKILLS,
        REMOVED_LIB_SKILL_SUCCESSORS
    ]);
    if ts != rust {
        return Err(format!(
            "lib-skill registry drifted; regenerate render/library_skills.rs\nts   {ts}\nrust {rust}"
        ));
    }
    let root = temp_root("bundled");
    let bundled = NODE.ask(&json!({ "op": "bundled" }))?;
    let ids: Vec<String> = serde_json::from_value(bundled).map_err(|e| e.to_string())?;
    if ids.len() < 5 {
        return Err(format!("only {} bundled presets", ids.len()));
    }
    for id in ids.iter().map(String::as_str).chain([
        "custom",
        "missing-preset",
        "../escape",
        ".",
        "..",
        "",
    ]) {
        let ts = NODE.ask(&json!({ "op": "load", "id": id, "root": root, "local": null }))?;
        let rust = rust_load(id, &root);
        // Rust declines path-like ids; the TS may load or miss them. Both stay out of native.
        if id.contains('/') || matches!(id, "" | "." | "..") {
            if rust != json!({ "error": true }) {
                return Err(format!("{id}: rust must delegate, got {rust}"));
            }
            continue;
        }
        if ts != rust {
            return Err(format!("{id}:\nts   {ts}\nrust {rust}"));
        }
    }
    Ok(())
}

// Covers: R41
#[test]
fn local_custom_manifest_is_ignored() -> Result<(), String> {
    let root = temp_root("custom");
    let local = json!({ "id": "custom", "displayName": "Custom" }).to_string();
    let ts = NODE.ask(&json!({ "op": "load", "id": "custom", "root": root, "local": local }))?;
    let rust = rust_load("custom", &root);
    if ts != json!({ "none": true }) || rust != ts {
        return Err(format!("custom:\nts   {ts}\nrust {rust}"));
    }
    Ok(())
}

fn local_preset() -> BoxedStrategy<String> {
    let extra = prop::sample::select(vec![
        json!({"id": "x", "relPath": "managed/x.md"}),
        json!({"id": "x", "relPath": "../x.md"}),
        json!({"id": "", "relPath": "x.md"}),
        json!({"id": "s", "relPath": "s.md", "destRelPath": ".claude/skills/s/SKILL.md", "condition": "project.posture", "extra": 1}),
        json!({"id": "s", "relPath": "s.md"}),
    ]);
    (
        prop_oneof![4 => Just("my-preset"), 1 => Just("other"), 1 => Just("Bad")],
        prop::option::weighted(0.9, prop_oneof![4 => Just("Mine"), 1 => Just("")]),
        prop::option::of(prop::sample::select(vec![json!("core"), json!("base")])),
        prop::option::of(prop::collection::vec(extra, 0..3)),
        prop::option::of(prop::sample::select(vec![
            json!(["zod", "axios"]),
            json!(["unknown-lib", "axios", "nope"]),
            json!([""]),
        ])),
        prop::sample::select(vec!["", "\u{feff}", "{"]),
    )
        .prop_map(|(id, display, extends, skills, libraries, prefix)| {
            let mut def = json!({ "id": id, "invariants": ["must stay"] });
            if let Some(display) = display {
                def["displayName"] = json!(display);
            }
            if let Some(extends) = extends {
                def["extends"] = extends;
            }
            if let Some(skills) = skills {
                def["extras"] = json!({ "skills": skills });
            }
            if let Some(libraries) = libraries {
                def["libraries"] = libraries;
            }
            format!("{prefix}{def}")
        })
        .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1500))]

    // Covers: R41
    #[test]
    fn local_presets_match(text in local_preset()) {
        let root = temp_root("local");
        let ts = NODE
            .ask(&json!({ "op": "load", "id": "my-preset", "root": root, "local": text }))
            .map_err(TestCaseError::fail)?;
        let rust = rust_load("my-preset", &root);
        prop_assert_eq!(ts, rust, "{}", text);
    }
}

// Covers: R41
#[test]
fn detection_signals_and_migration_tables_match() -> Result<(), String> {
    let ts = NODE.ask(&json!({ "op": "signals" }))?;
    let signals: Vec<Value> = LIBRARY_SKILL_SIGNALS
        .iter()
        .map(|s| json!([s.id, s.deps, s.paths, s.min_major]))
        .collect();
    let pairs: Vec<Value> = MIGRATION_PAIRS
        .iter()
        .map(|(legacy, preferred, domain)| json!([legacy, preferred, domain]))
        .collect();
    let rust = json!([signals, pairs, MIN_ADOPTION_FILES, MIN_PREFERRED_RATIO]);
    if ts != rust {
        return Err(format!(
            "detection tables drifted from library-skills.ts\nts   {ts}\nrust {rust}"
        ));
    }
    Ok(())
}

/// One `detectProject` case: a directory name, its `package.json` (none for a Python or Rust
/// repo), any further files and the `git` invocations that turn it into a repository.
struct DetectCase {
    dir: &'static str,
    package_json: Option<Value>,
    files: Vec<(String, String)>,
    git: Vec<Vec<&'static str>>,
}

fn case(dir: &'static str, package_json: Value) -> DetectCase {
    DetectCase {
        dir,
        package_json: Some(package_json),
        files: Vec::new(),
        git: Vec::new(),
    }
}

/// A case without `package.json`.
fn bare(dir: &'static str) -> DetectCase {
    DetectCase {
        dir,
        package_json: None,
        files: Vec::new(),
        git: Vec::new(),
    }
}

fn with_git(mut c: DetectCase, steps: &[&[&'static str]]) -> DetectCase {
    c.git.extend(steps.iter().map(|s| s.to_vec()));
    c
}

fn with_files(mut c: DetectCase, files: &[(&str, &str)]) -> DetectCase {
    c.files.extend(
        files
            .iter()
            .map(|(p, t)| ((*p).to_owned(), (*t).to_owned())),
    );
    c
}

fn deps(names: &[&str]) -> Value {
    let map: serde_json::Map<String, Value> = names
        .iter()
        .map(|n| ((*n).to_owned(), json!("^1.0.0")))
        .collect();
    json!({ "name": "@acme/My App", "dependencies": map })
}

/// `count` source files importing `dep`.
fn imports(dep: &str, count: usize) -> Vec<(String, String)> {
    let slug = dep.replace(['@', '/'], "_");
    (0..count)
        .map(|i| {
            (
                format!("src/{slug}{i}.ts"),
                format!("import x from \"{dep}\";\n"),
            )
        })
        .collect()
}

fn detect_cases() -> Vec<DetectCase> {
    // Every framework candidate `detect.rs` models, one directory each.
    let frameworks = [
        ("next", "fw-next"),
        ("@nestjs/core", "fw-nest"),
        ("@medusajs/medusa", "fw-medusa"),
        ("@keystone-6/core", "fw-keystone"),
        ("expo", "fw-expo"),
        ("react-native", "fw-rn"),
        ("remix", "fw-remix"),
        ("astro", "fw-astro"),
        ("@sveltejs/kit", "fw-kit"),
        ("@builder.io/qwik", "fw-qwik"),
        ("solid-js", "fw-solid"),
        ("@tauri-apps/api", "fw-tauri"),
        ("electron", "fw-electron"),
        ("svelte", "fw-svelte"),
        ("vue", "fw-vue"),
        ("vite", "fw-vite"),
        ("react", "fw-react"),
        ("@angular/core", "fw-angular"),
        ("fastify", "fw-fastify"),
        ("hono", "fw-hono"),
        ("elysia", "fw-elysia"),
        ("express", "fw-express"),
    ];
    let mut cases: Vec<DetectCase> = frameworks
        .iter()
        .map(|(dep, dir)| case(dir, deps(&[dep])))
        .collect();
    cases.push(case("no-deps", json!({ "name": "plain" })));
    cases.push(case(
        "nameless",
        json!({ "dependencies": { "react": "18" } }),
    ));
    // Priority between frameworks, and the UI / state / worker / mongoose refinements.
    let combos: &[(&'static str, &[&str])] = &[
        ("prio-next-react", &["react", "next", "vite"]),
        ("prio-vite-react", &["react", "vite"]),
        ("prio-express-fastify", &["express", "fastify"]),
        ("next-apollo", &["next", "@apollo/client"]),
        ("next-redux", &["next", "@reduxjs/toolkit", "redux"]),
        ("vite-mantine", &["vite", "react", "@mantine/core"]),
        ("vite-mui", &["vite", "@mui/material"]),
        ("ui-tailwind-tamagui", &["tailwindcss", "tamagui"]),
        ("ui-radix", &["@radix-ui/themes", "react"]),
        ("state-zustand", &["zustand", "jotai", "valtio"]),
        ("state-query", &["@tanstack/react-query", "react"]),
        ("express-mongoose", &["express", "mongoose"]),
        ("express-bullmq", &["express", "bullmq"]),
        (
            "express-worker-mongoose",
            &["express", "bullmq", "mongoose"],
        ),
        ("worker-only", &["agenda"]),
        ("worker-only-2", &["kafkajs", "amqplib"]),
        ("worker-with-react", &["react", "node-cron"]),
        (
            "worker-misc",
            &["sqs-consumer", "rhea", "bree", "cron", "bee-queue", "bull"],
        ),
        ("worker-amqp-cm", &["amqp-connection-manager"]),
        (
            "libs-mixed",
            &[
                "react-router-dom",
                "axios",
                "socket.io",
                "socket.io-client",
                "zod",
            ],
        ),
        ("libs-redux", &["@reduxjs/toolkit", "redux", "react"]),
    ];
    cases.extend(combos.iter().map(|(dir, names)| case(dir, deps(names))));
    // devDependencies / peerDependencies and the version gate of `minMajor`.
    cases.push(case(
        "dev-and-peer",
        json!({ "name": "d", "devDependencies": { "vite": "^5" }, "peerDependencies": { "react": "*" } }),
    ));
    for (dir, range) in [
        ("tw-v3", "^3.4.1"),
        ("tw-v4", "^4.0.0"),
        ("tw-tilde", "~3.9.0"),
        ("tw-latest", "latest"),
        ("tw-workspace", "workspace:*"),
        ("tw-gte", ">=4"),
    ] {
        cases.push(case(
            dir,
            json!({ "name": "t", "dependencies": { "tailwindcss": range } }),
        ));
    }
    cases.push(case(
        "tw-deps-wins",
        json!({ "name": "t", "dependencies": { "tailwindcss": "^4.0.0" }, "devDependencies": { "tailwindcss": "^3.0.0" } }),
    ));
    cases.push(with_files(
        case("path-signal", json!({ "name": "m" })),
        &[(".maestro/flow.yaml", "appId: x\n")],
    ));
    // Package manager (`packageManager`, then lockfile order) only shows through the preset:
    // a turbo monorepo is `monorepo-turbopnpm` only when pnpm is detected.
    for (dir, pm, lock) in [
        ("pm-pnpm-field", Some("pnpm@9.0.0"), None),
        ("pm-yarn-field", Some("yarn@4"), Some("pnpm-lock.yaml")),
        (
            "pm-unknown-field-lock",
            Some("deno@1"),
            Some("pnpm-lock.yaml"),
        ),
        ("pm-npm-lock", None, Some("package-lock.json")),
        ("pm-yarn-lock", None, Some("yarn.lock")),
        ("pm-bun-lock", None, Some("bun.lock")),
        ("pm-bun-lockb", None, Some("bun.lockb")),
        ("pm-pnpm-lock", None, Some("pnpm-lock.yaml")),
    ] {
        let mut pkg = json!({ "name": "p", "dependencies": { "express": "4" } });
        if let Some(pm) = pm {
            pkg["packageManager"] = json!(pm);
        }
        let mut c = with_files(case(dir, pkg), &[("turbo.json", "{}")]);
        if let Some(lock) = lock {
            c.files.push((lock.to_owned(), String::new()));
        }
        cases.push(c);
    }
    // Monorepo tools.
    let ws = json!({ "name": "root", "dependencies": { "react": "18" } });
    let pnpm_ws = ("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n");
    cases.push(with_files(
        case("mono-pnpm", ws.clone()),
        &[pnpm_ws, ("packages/a/package.json", "{}")],
    ));
    cases.push(with_files(
        case("mono-turbo-pnpm", ws.clone()),
        &[
            pnpm_ws,
            ("turbo.json", "{}"),
            ("packages/a/package.json", "{}"),
        ],
    ));
    cases.push(with_files(
        case("mono-turbo-npm", ws.clone()),
        &[("turbo.json", "{}"), ("package-lock.json", "")],
    ));
    cases.push(with_files(
        case("mono-nx", ws.clone()),
        &[("nx.json", "{}")],
    ));
    cases.push(with_files(
        case("mono-rush", ws.clone()),
        &[("rush.json", "{}")],
    ));
    cases.push(with_files(
        case("mono-lerna", ws.clone()),
        &[("lerna.json", "{}")],
    ));
    cases.push(with_files(
        case("mono-pnpm-empty", ws.clone()),
        &[("pnpm-workspace.yaml", "")],
    ));
    let mut npm_ws = ws.clone();
    npm_ws["workspaces"] = json!(["packages/*"]);
    cases.push(with_files(
        case("mono-npm-workspaces", npm_ws),
        &[("packages/a/package.json", "{}")],
    ));
    // A `Cargo.toml` beside `package.json`: the Rust stack wins and Node deps are ignored.
    cases.push(with_files(
        case("rust-with-node", deps(&["react", "zod"])),
        &[("Cargo.toml", "[package]\nname = \"crate-name\"\n")],
    ));
    cases.push(with_files(
        case(
            "rust-nameless-pkg",
            json!({ "dependencies": { "react": "18" } }),
        ),
        &[("Cargo.toml", "[package]\nname = \"Crate_Name\"\n")],
    ));
    cases.push(with_files(
        case("rust-mono", ws),
        &[
            ("Cargo.toml", "[package]\nname = \"c\"\n"),
            ("nx.json", "{}"),
        ],
    ));
    // Migrations: presence only, then the dominance gate over import counts.
    cases.push(case(
        "mig-presence",
        deps(&["moment", "dayjs", "yup", "zod", "antd", "@mantine/core"]),
    ));
    cases.push(case(
        "mig-both-preferred",
        deps(&["moment", "dayjs", "date-fns", "joi", "@hapi/joi", "zod"]),
    ));
    cases.push(case("mig-no-target", deps(&["moment", "formik"])));
    cases.push(case(
        "mig-chakra-redux",
        deps(&[
            "@chakra-ui/react",
            "@mantine/core",
            "redux",
            "@reduxjs/toolkit",
        ]),
    ));
    // (dir, deps, [(dep, importing files)])
    type Gated<'a> = (&'static str, &'a [&'a str], &'a [(&'a str, usize)]);
    let gated: &[Gated<'_>] = &[
        (
            "mig-gated-out",
            &["moment", "dayjs"],
            &[("moment", 8), ("dayjs", 1)],
        ),
        (
            "mig-adopted",
            &["moment", "dayjs", "date-fns"],
            &[("moment", 4), ("date-fns", 3), ("dayjs", 1)],
        ),
        ("mig-ratio-edge", &["yup", "zod"], &[("yup", 6), ("zod", 3)]),
        (
            "mig-ratio-below",
            &["yup", "zod"],
            &[("yup", 7), ("zod", 3)],
        ),
        ("mig-legacy-unused", &["yup", "zod"], &[("zod", 1)]),
    ];
    for (dir, names, usage) in gated {
        let mut c = case(dir, deps(names));
        for (dep, count) in *usage {
            c.files.extend(imports(dep, *count));
        }
        cases.push(c);
    }
    cases.extend(manifest_cases());
    cases
}

/// A case with `package.json`, a `scripts` object and an optional lockfile.
fn scripts_case(dir: &'static str, scripts: Value, lock: Option<&str>) -> DetectCase {
    let mut c = case(dir, json!({ "name": "s", "scripts": scripts }));
    if let Some(lock) = lock {
        c.files.push((lock.to_owned(), String::new()));
    }
    c
}

/// Python, Rust, package manager, quality gate, harness inventory and git cases: the fields of
/// `DetectedProject` beyond what `scan` reads.
fn manifest_cases() -> Vec<DetectCase> {
    let mut cases = Vec::new();
    let py = |dir: &'static str, files: &[(&str, &str)]| with_files(bare(dir), files);

    // pyproject.toml: PEP 621, poetry tables, dependency groups, inline tables and comments.
    cases.push(py(
        "py-fastapi",
        &[(
            "pyproject.toml",
            "[project]\nname = \"My_API\"\ndependencies = [\n  \"fastapi[standard]>=0.100\",  # web\n  'pydantic>=2',\n  \"uvicorn ; python_version > '3'\",\n]\n\n[project.optional-dependencies]\ndev = [\"pytest>=8\", \"ruff\"]\n",
        )],
    ));
    cases.push(py(
        "py-django-poetry",
        &[(
            "pyproject.toml",
            "[tool.poetry]\nname = \"shop\"\n\n[tool.poetry.dependencies]\npython = \"^3.11\"\nDjango = \"^5\"\ncelery = { version = \"5\", extras = [\"redis\"] }\n\n[tool.poetry.group.test.dependencies]\npytest = \"*\"\n\n[tool.poetry.dev-dependencies]\nblack = \"*\"\n",
        )],
    ));
    cases.push(py(
        "py-flask-groups",
        &[(
            "pyproject.toml",
            "[project]\nname = \"svc\"\ndependencies = [\"flask\"]\n\n[dependency-groups]\ndev = [\"pytest\", {include-group = \"lint\"}, \"rq\"]\nlint = [\n  \"ruff\", # fast\n]\n\"quoted\" = ['apscheduler']\n",
        )],
    ));
    cases.push(py(
        "py-starlette-dup-sections",
        &[(
            "pyproject.toml",
            "[tool.x]\nname = \"other\"\n[dependencies]\nstarlette = \"*\"\n[[tool.y]]\nz = 1\n[dependencies]\nDramatiq = \"*\"\nPython = \"3\"\n",
        )],
    ));
    // A comment ending in CR defeats the header regex; a BOM is whitespace to `\s`.
    cases.push(py(
        "py-crlf-header-comment",
        &[(
            "pyproject.toml",
            "\u{feff}[project] # c\r\nname = \"crlf\"\r\ndependencies = [\"flask\"]\r\n[project.optional-dependencies] # c\r\ndev = [\"pytest\"]\r\n",
        )],
    ));
    cases.push(py(
        "py-extra-requirements",
        &[
            ("pyproject.toml", "[project]\nname = \"extras\"\n"),
            ("requirements-b.txt", "pytest\n"),
            ("requirements-a.txt", "Flask>=2\r\n-r other.txt\n# c\n"),
            ("requirements/x.txt", "celery\n"),
            ("requirements/y.md", "django\n"),
        ],
    ));
    cases.push(py("py-empty-pyproject", &[("pyproject.toml", "")]));
    // Python wins over package.json, and the node ranges still gate a library skill.
    cases.push(with_files(
        case(
            "py-beside-package-json",
            json!({ "name": "web", "dependencies": { "tailwindcss": "^3.4.0", "react": "18" }, "scripts": { "test": "x" } }),
        ),
        &[(
            "pyproject.toml",
            "[project]\ndependencies = [\"tailwindcss\", \"fastapi\"]\n",
        )],
    ));
    cases.push(with_files(
        case("py-and-cargo", json!(null)),
        &[
            ("pyproject.toml", "[project]\nname = \"p\"\n"),
            ("Cargo.toml", "[package]\nname = \"c\"\n"),
        ],
    ));
    // The fallbacks: only without a package.json.
    cases.push(py(
        "py-req-fallback",
        &[(
            "requirements.txt",
            "Flask>=2.0\n-e .\n\n# comment\n  celery[redis]==5\npytest ; python_version>'3'\n",
        )],
    ));
    cases.push(py(
        "py-pipfile",
        &[(
            "Pipfile",
            "[[source]]\nurl = \"x\"\n\n[packages]\nDjango = \"*\"\n\"pytest-cov\" = {version = \"1\"}\n\n[dev-packages]\npytest = \"*\"\n",
        )],
    ));
    cases.push(py(
        "py-setup",
        &[(
            "setup.py",
            "setup(name='x', install_requires=['Starlette>=0.1', \"pydantic ~= 2\", ''], x=1)\n",
        )],
    ));
    cases.push(py("py-loose", &[("report.py", "print(1)\n")]));
    cases.push(py("py-signal-only-extra", &[("requirements-dev.txt", "")]));
    cases.push(py("py-nothing", &[("README.txt", "x")]));
    cases.push(with_files(
        case("py-blocked-by-package-json", json!({ "name": "j" })),
        &[("requirements.txt", "flask\n"), ("tool.py", "")],
    ));
    // package.json values the TS reads as no manifest, or as an object without properties.
    for (dir, value) in [
        ("pkg-null", json!(null)),
        ("pkg-zero", json!(0)),
        ("pkg-false", json!(false)),
        ("pkg-array", json!([1])),
        ("pkg-string", json!("x")),
    ] {
        cases.push(with_files(
            case(dir, value),
            &[("requirements.txt", "django\n")],
        ));
    }
    cases.push(bare("empty"));

    // Cargo.toml.
    cases.push(with_files(
        bare("rust-only"),
        &[("Cargo.toml", "[package]\nname = \"Crate_X\"\n")],
    ));
    cases.push(with_files(
        bare("rust-nameless"),
        &[("Cargo.toml", "[workspace]\nmembers = []\n")],
    ));
    cases.push(with_files(
        case("rust-empty-pkg-name", json!({ "name": "" })),
        &[("Cargo.toml", "[package]\nname = \"c\"\n")],
    ));
    cases.push(case("pkg-name-not-a-string", json!({ "name": 5 })));
    cases.push(case("pkg-name-scoped", json!({ "name": "@Org/Pkg_Name" })));

    // Package manager and its source, without a monorepo.
    for (dir, pm, lock) in [
        ("pm-field-only", Some("bun@1.2"), None),
        ("pm-field-npm", Some("npm@10"), None),
        ("pm-field-empty", Some(""), Some("yarn.lock")),
        ("pm-field-bare-name", Some("pnpm"), None),
        ("pm-field-unknown", Some("deno@1"), None),
        ("pm-field-unknown-lock", Some("deno@1"), Some("bun.lockb")),
        ("pm-lock-only-pnpm", None, Some("pnpm-lock.yaml")),
        ("pm-lock-only-yarn", None, Some("yarn.lock")),
        ("pm-lock-only-bun", None, Some("bun.lock")),
        ("pm-lock-only-bunb", None, Some("bun.lockb")),
        ("pm-lock-only-npm", None, Some("package-lock.json")),
        ("pm-none", None, None),
    ] {
        let mut pkg = json!({ "name": "p", "dependencies": { "react": "18" } });
        if let Some(pm) = pm {
            pkg["packageManager"] = json!(pm);
        }
        let mut c = case(dir, pkg);
        if let Some(lock) = lock {
            c.files.push((lock.to_owned(), String::new()));
        }
        cases.push(c);
    }
    // Lockfile priority.
    cases.push(with_files(
        case("pm-lock-priority", json!({ "name": "p" })),
        &[
            ("package-lock.json", ""),
            ("yarn.lock", ""),
            ("bun.lock", ""),
        ],
    ));
    // A pnpm-workspace.yaml is monorepo evidence and pnpm evidence for the preset, not for the manager.
    cases.push(with_files(
        case(
            "mono-pnpm-ws-turbo-yarn",
            json!({ "name": "r", "packageManager": "yarn@4" }),
        ),
        &[
            ("pnpm-workspace.yaml", "packages:\n  - 'a/*'\n"),
            ("turbo.json", "{}"),
        ],
    ));
    cases.push(with_files(
        case("mono-turbo-only", json!({ "name": "r" })),
        &[("turbo.json", "{}")],
    ));
    cases.push(with_files(
        case("mono-pnpm-empty-then-nx", json!({ "name": "r" })),
        &[
            ("pnpm-workspace.yaml", "onlyBuiltDependencies: []\n"),
            ("nx.json", "{}"),
        ],
    ));
    cases.push(with_files(
        case(
            "mono-workspaces-object",
            json!({ "name": "r", "workspaces": { "packages": ["a/*"] } }),
        ),
        &[],
    ));
    cases.push(case(
        "mono-workspaces-empty",
        json!({ "name": "r", "workspaces": [] }),
    ));

    // TypeScript and the remaining pick lists.
    cases.push(with_files(
        case("ts-tsconfig", json!({ "name": "t" })),
        &[("tsconfig.json", "{}")],
    ));
    cases.push(case(
        "ts-dep-picks",
        json!({ "name": "t", "devDependencies": { "typescript": "5", "jest": "29", "cypress": "13", "react-hook-form": "7", "vee-validate": "4" }, "dependencies": { "vue": "3" } }),
    ));
    cases.push(case(
        "picks-late",
        json!({ "devDependencies": { "@playwright/test": "1", "@mantine/form": "7" } }),
    ));
    cases.push(case(
        "deps-numeric-keys-dup",
        json!({ "dependencies": { "b": "1", "2": "1", "a": "1", "1": "1" }, "devDependencies": { "a": "2", "c": "1" }, "peerDependencies": { "c": "2", "react": "*" } }),
    ));

    // Quality gate guessed from the scripts that exist.
    cases.push(scripts_case(
        "gate-all",
        json!({ "check": "x", "lint": "x", "test": "x", "test:unit": "x" }),
        None,
    ));
    cases.push(scripts_case(
        "gate-validate-typecheck",
        json!({ "validate": "x", "typecheck": "x", "lint": "x" }),
        Some("pnpm-lock.yaml"),
    ));
    cases.push(scripts_case(
        "gate-validate-alone",
        json!({ "validate": "x" }),
        None,
    ));
    cases.push(scripts_case(
        "gate-check-all",
        json!({ "check:all": "x", "check": "x", "compile": "x" }),
        Some("yarn.lock"),
    ));
    cases.push(scripts_case(
        "gate-type-check",
        json!({ "type-check": "x", "compile": "x" }),
        None,
    ));
    cases.push(scripts_case(
        "gate-compile",
        json!({ "compile": "x", "test": "x" }),
        Some("bun.lock"),
    ));
    cases.push(scripts_case("gate-lint-only", json!({ "lint": "x" }), None));
    cases.push(scripts_case("gate-test-only", json!({ "test": "x" }), None));
    cases.push(scripts_case(
        "gate-non-strings",
        json!({ "lint": 1, "test": null, "check": {} }),
        None,
    ));
    cases.push(scripts_case("gate-empty-scripts", json!({}), None));
    cases.push(scripts_case("gate-scripts-string", json!("lint"), None));
    cases.push(scripts_case("gate-scripts-array", json!(["lint"]), None));
    cases.push(case("gate-no-scripts", json!({ "name": "s" })));

    // A foreign harness, and the other engines.
    cases.push(with_files(
        case("infra-foreign", json!({ "name": "h" })),
        &[
            (".claude/agents/a.md", ""),
            (".claude/agents/b.txt", ""),
            (".claude/agents/sub/c.md", ""),
            (".claude/skills/one/SKILL.md", ""),
            (".claude/skills/empty/x.txt", ""),
            (".claude/skills/flat.md", ""),
            (".claude/skills/flat.txt", ""),
            (".claude/settings.json", "{}"),
            (".claude/settings.local.json", "{}"),
            ("CLAUDE.md", ""),
            ("AGENTS.md", ""),
            ("CHECKPOINTS.md", ""),
            ("feature_list.json", "[]"),
            ("progress/a.md", ""),
            ("progress/b.md", ""),
            ("progress/sub/c.md", ""),
            ("specs/one/spec.md", ""),
            ("specs/two/spec.md", ""),
            ("specs/loose.md", ""),
            ("navori.config.json", "{}"),
            (".cursor/rules/r.mdc", ""),
            (".github/copilot-instructions.md", ""),
            (".codex/config.toml", ""),
        ],
    ));
    cases.push(with_files(
        case("infra-merge-safe", json!({ "name": "h" })),
        &[
            ("CLAUDE.md", ""),
            (".claude/settings.json", "{}"),
            ("progress/a.md", ""),
        ],
    ));
    cases.push(with_files(
        case("infra-progress-only", json!({ "name": "h" })),
        &[("progress/a.md", "")],
    ));
    cases.push(with_files(
        case("infra-empty-dirs", json!({ "name": "h" })),
        &[(".claude/agents/x.txt", ""), ("specs/f.md", "")],
    ));

    // Git: the origin remote names an unnamed package, and the base branch comes from
    // origin/HEAD, else the first of main/master/develop/dev.
    let init = |branch: &'static str| -> [&'static str; 4] { ["init", "-q", "-b", branch] };
    let remote: [&str; 4] = [
        "remote",
        "add",
        "origin",
        "git@github.com:acme/Repo_Name.git",
    ];
    let commit: [&str; 11] = [
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.com",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "x",
    ];
    let head: [&str; 3] = [
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/trunk",
    ];
    let git_case =
        |dir: &'static str, steps: &[&[&'static str]]| with_git(case(dir, json!({})), steps);
    cases.push(git_case(
        "git-remote-main",
        &[&init("main"), &remote, &commit],
    ));
    cases.push(git_case(
        "git-origin-head",
        &[&init("main"), &remote, &commit, &head],
    ));
    cases.push(git_case("git-dev-only", &[&init("dev"), &commit]));
    cases.push(git_case("git-master", &[&init("master"), &commit]));
    cases.push(git_case("git-no-commit", &[&init("main"), &remote]));
    cases.push(with_git(
        with_files(bare("git-py-remote"), &[("requirements.txt", "flask\n")]),
        &[&init("develop"), &remote, &commit],
    ));
    cases.push(with_git(
        case("git-named-pkg", json!({ "name": "named" })),
        &[&init("main"), &remote, &commit],
    ));
    cases
}

/// The `DetectedProject` as the TS serializes it.
fn detected_json(project: &DetectedProject) -> Value {
    let stack = &project.stack;
    let migrations: Vec<Value> = project
        .migrations
        .iter()
        .map(|m| json!({ "legacy": m.legacy, "preferred": m.preferred, "domain": m.domain }))
        .collect();
    let infra = &project.claude_infra;
    json!({
        "name": project.name,
        "branchBase": project.branch_base,
        "existingEngines": project.existing_engines,
        "packageManager": project.package_manager,
        "monorepo": project.monorepo.map(|m| json!({ "tool": m.tool, "source": m.source })),
        "stack": {
            "language": stack.language.as_str(),
            "framework": stack.framework,
            "ui": stack.ui,
            "forms": stack.forms,
            "state": stack.state,
            "test": stack.test,
            "worker": stack.worker,
            "deps": stack.deps,
        },
        "libraries": project.libraries,
        "migrations": migrations,
        "suggestedPreset": project.suggested_preset,
        "suggestedPresetGap": project.suggested_preset_gap,
        "qualityGate": project
            .quality_gate
            .as_ref()
            .map(|g| json!({ "fast": g.fast, "full": g.full })),
        "claudeInfra": {
            "present": infra.present,
            "foreignHarness": infra.foreign_harness,
            "agentFiles": infra.agent_files,
            "skillFiles": infra.skill_files,
            "hasSettings": infra.has_settings,
            "hasLocalSettings": infra.has_local_settings,
            "hasClaudeMd": infra.has_claude_md,
            "hasAgentsMd": infra.has_agents_md,
            "hasCheckpointsMd": infra.has_checkpoints_md,
            "hasFeatureList": infra.has_feature_list,
            "progressFiles": infra.progress_files,
            "specsDirs": infra.specs_dirs,
            "hasNavoriConfig": infra.has_navori_config,
        },
        "sources": {
            "name": project.sources.name,
            "branchBase": project.sources.branch_base,
            "packageManager": project.sources.package_manager,
        },
    })
}

// Covers: R41, R5
#[test]
fn detect_project_matches_for_every_modeled_stack() -> Result<(), String> {
    let env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().collect();
    let base = temp_root("detect").join("cases");
    for c in detect_cases() {
        let dir = base.join(c.dir);
        let mut files: Vec<(String, String)> = c
            .package_json
            .iter()
            .map(|pkg| ("package.json".to_owned(), pkg.to_string()))
            .collect();
        files.extend(c.files.iter().cloned());
        let ts = NODE.ask(&json!({ "op": "detect", "dir": dir, "files": files, "git": c.git }))?;
        let project = detect_project(&dir, &RealRunner, &env)
            .map_err(|_| format!("{}: detect.rs declined (Unmodeled)", c.dir))?;
        let rust = detected_json(&project);
        if ts != rust {
            return Err(format!(
                "{}: {}\nts   {ts}\nrust {rust}",
                c.dir,
                support::first_difference(&ts, &rust)
            ));
        }
    }
    Ok(())
}
