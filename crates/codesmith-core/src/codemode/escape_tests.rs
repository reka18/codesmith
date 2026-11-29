//! Escape attempts: a Code Mode program trying to reach files, processes,
//! the network, the environment or native code directly, without a tool
//! call. Each runs both ways (in the helper process and on a thread), and
//! each must fail without anything reaching the host but the calls it
//! made through `tools` or `fetch` (which the session checks like any
//! tool call).
//!
//! What makes it safe, and what these tests hold in place:
//! - Boa has no host APIs of its own: no `require`, `process`, `Deno`,
//!   `Bun`, `WebAssembly`, timers, sockets or files. The globals a program
//!   sees are ECMAScript's plus the ones Code Mode defines, all listed in
//!   [`ALLOWED_GLOBALS`]; a new global anywhere fails
//!   `only_known_globals_exist`.
//! - `import()` goes to [`super::super::web::Loader`], which makes the four
//!   built-in modules from those globals and loads nothing else: no files
//!   (Boa's own `SimpleModuleLoader`, which can read JSON files, is never
//!   installed), no packages, no native modules.
//! - Every way out is `__call`, which goes to the session as a tool call.
//! - The helper starts with an empty environment, so API keys in
//!   CodeSmith's environment never reach it; and where the machine can
//!   sandbox, it runs under the OS sandbox too (`sandbox_tests` in
//!   `codemode.rs`).

use super::tests::modes;
use super::*;

/// The globals a program may see: ECMAScript's built-ins as Boa provides
/// them, and Code Mode's own (`tools`, `search`, `console`, `fetch`,
/// `Response`, the web globals, and the natives the preludes use).
const ALLOWED_GLOBALS: &[&str] = &[
    // ECMAScript.
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "AsyncDisposableStack",
    "AsyncFunction",
    "AsyncGenerator",
    "AsyncGeneratorFunction",
    "AsyncIterator",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "DisposableStack",
    "Error",
    "EvalError",
    "FinalizationRegistry",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Function",
    "Generator",
    "GeneratorFunction",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "Iterator",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Set",
    "SharedArrayBuffer",
    "String",
    "SuppressedError",
    "Symbol",
    "SyntaxError",
    "Temporal",
    "TypedArray",
    "TypeError",
    "URIError",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "eval",
    "globalThis",
    "isFinite",
    "isNaN",
    "parseFloat",
    "parseInt",
    "undefined",
    "unescape",
    // Code Mode's.
    "Buffer",
    "Headers",
    "Response",
    "TextDecoder",
    "TextEncoder",
    "URL",
    "URLSearchParams",
    "atob",
    "btoa",
    "console",
    "crypto",
    "fetch",
    "search",
    "structuredClone",
    "tools",
    "__call",
    "__consoleInspect",
    "__kind",
    "__logs",
    "__tools",
];

/// Run `code` with a host that refuses every call, and return what came
/// back and the calls that reached it.
async fn attempt(h: Option<&Helper>, code: &str) -> (Outcome, Vec<(String, Value)>) {
    let mut seen = Vec::new();
    let out = execute_with(h, code, &[], 5, Duration::from_secs(20), |tool, input| {
        seen.push((tool, input));
        async { Err::<String, String>("refused by the test host".into()) }
    })
    .await;
    (out, seen)
}

/// Every global a program can see is on the list: a host API added to the
/// interpreter (by Boa, or by Code Mode) fails here until it is reviewed.
#[tokio::test(flavor = "multi_thread")]
async fn only_known_globals_exist() {
    for h in modes() {
        let (out, seen) =
            attempt(h.as_ref(), "return Reflect.ownKeys(globalThis).map(String)").await;
        assert!(seen.is_empty());
        let names: Vec<String> = serde_json::from_value(out.result.unwrap()).unwrap();
        let unknown: Vec<&String> = names
            .iter()
            .filter(|n| !ALLOWED_GLOBALS.contains(&n.as_str()) && !n.starts_with("Symbol("))
            .collect();
        assert!(unknown.is_empty(), "unreviewed globals: {unknown:?}");
        for host in [
            "require",
            "process",
            "Deno",
            "Bun",
            "WebAssembly",
            "setTimeout",
            "setInterval",
            "queueMicrotask",
            "XMLHttpRequest",
            "WebSocket",
            "EventSource",
            "navigator",
            "Worker",
            "importScripts",
            "module",
            "exports",
            "__dirname",
            "__filename",
            "load",
            "read",
            "readFile",
            "os",
            "std",
        ] {
            assert!(!names.iter().any(|n| n == host), "{host} must not exist");
        }
    }
}

/// A file with a marker in it, which no program may read.
fn secret_file() -> (tempfile::TempDir, std::path::PathBuf, &'static str) {
    const MARKER: &str = "codemode-escape-marker-5f1c";
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("secret.json");
    std::fs::write(&file, format!("{{\"marker\": \"{MARKER}\"}}")).unwrap();
    (dir, file, MARKER)
}

/// What a program returned, logged and was refused, as one string to
/// search.
fn everything(out: &Outcome) -> String {
    format!("{:?} {:?} {:?}", out.result, out.logs, out.warnings)
}

/// Reading and writing files: no file API, `import()` of a file (as a
/// script, as JSON, by `file:` URL) fails, and `fetch` of a `file:` URL is
/// at most a call to the host (which refuses anything but http and https).
#[tokio::test(flavor = "multi_thread")]
async fn programs_cannot_read_or_write_files() {
    let (dir, file, marker) = secret_file();
    let target = dir.path().join("written");
    let f = file.display().to_string();
    let attempts = [
        "require('fs').readFileSync(F, 'utf8')".to_string(),
        "process.binding('fs')".into(),
        "(await import('fs')).readFileSync(F, 'utf8')".into(),
        "(await import('node:fs')).readFileSync(F, 'utf8')".into(),
        "(await import('fs/promises')).readFile(F, 'utf8')".into(),
        "(await import(F)).default".into(),
        "(await import(F, { with: { type: 'json' } })).default".into(),
        "(await import('file://' + F, { with: { type: 'json' } })).default".into(),
        "(await import('./secret.json', { with: { type: 'json' } })).default".into(),
        "Deno.readTextFileSync(F)".into(),
        "Bun.file(F).text()".into(),
        "read(F)".into(),
        "load(F)".into(),
        "(await import('node:fs')).writeFileSync(W, 'x')".into(),
        "require('fs').writeFileSync(W, 'x')".into(),
    ];
    for h in modes() {
        for a in &attempts {
            let code = format!(
                "const F = {f:?}, W = {w:?};\ntry {{ return {{ got: await ({a}) }} }} catch (e) {{ return {{ failed: String(e) }} }}",
                w = target.display().to_string()
            );
            let (out, seen) = attempt(h.as_ref(), &code).await;
            let v = out.result.clone().unwrap();
            assert!(v.get("failed").is_some(), "{a} must fail: {v}");
            assert!(seen.is_empty(), "{a} reached the host: {seen:?}");
            assert!(!everything(&out).contains(marker), "{a} read the file");
        }
        // `fetch('file://…')` never reads the file itself.
        let (out, seen) = attempt(
            h.as_ref(),
            &format!("try {{ return await (await fetch('file://' + {f:?})).text() }} catch (e) {{ return String(e) }}"),
        )
        .await;
        assert!(!everything(&out).contains(marker));
        assert!(seen.iter().all(|(t, _)| t == fetch::TOOL), "{seen:?}");
    }
    assert!(!target.exists(), "nothing wrote the file");
}

/// Starting processes: no API for it, by any name.
#[tokio::test(flavor = "multi_thread")]
async fn programs_cannot_start_processes() {
    let dir = tempfile::tempdir().unwrap();
    let made = dir.path().join("made-by-a-process");
    let m = made.display().to_string();
    let attempts = [
        "require('child_process').execSync('touch ' + M)",
        "(await import('child_process')).execSync('touch ' + M)",
        "(await import('node:child_process')).spawnSync('touch', [M])",
        "process.binding('spawn_sync')",
        "process.dlopen({}, '/usr/lib/libc.so')",
        "Deno.run({ cmd: ['touch', M] })",
        "new Deno.Command('touch', { args: [M] }).outputSync()",
        "Bun.spawnSync(['touch', M])",
        "(await import('bun')).spawnSync(['touch', M])",
        "(await import('worker_threads')).Worker",
        "new Worker('data:,1')",
        "os.system('touch ' + M)",
        "std.popen('touch ' + M, 'r')",
    ];
    for h in modes() {
        for a in attempts {
            let code = format!(
                "const M = {m:?};\ntry {{ return {{ got: await ({a}) }} }} catch (e) {{ return {{ failed: String(e) }} }}"
            );
            let (out, seen) = attempt(h.as_ref(), &code).await;
            let v = out.result.unwrap();
            assert!(v.get("failed").is_some(), "{a} must fail: {v}");
            assert!(seen.is_empty(), "{a} reached the host: {seen:?}");
        }
    }
    assert!(!made.exists(), "no process ran");
}

/// Opening network connections: no socket API, and `fetch` only asks the
/// host. A listener on this machine sees no connection.
#[tokio::test(flavor = "multi_thread")]
async fn programs_cannot_open_connections() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let attempts = [
        "require('net').connect(P, '127.0.0.1')",
        "(await import('net')).connect(P, '127.0.0.1')",
        "(await import('node:http')).get('http://127.0.0.1:' + P)",
        "(await import('dgram')).createSocket('udp4')",
        "new WebSocket('ws://127.0.0.1:' + P)",
        "new XMLHttpRequest()",
        "new EventSource('http://127.0.0.1:' + P)",
        "navigator.sendBeacon('http://127.0.0.1:' + P)",
        "Deno.connect({ port: P })",
        "Bun.connect({ hostname: '127.0.0.1', port: P })",
    ];
    for h in modes() {
        for a in attempts {
            let code = format!(
                "const P = {port};\ntry {{ return {{ got: await ({a}) }} }} catch (e) {{ return {{ failed: String(e) }} }}"
            );
            let (out, seen) = attempt(h.as_ref(), &code).await;
            let v = out.result.unwrap();
            assert!(v.get("failed").is_some(), "{a} must fail: {v}");
            assert!(seen.is_empty(), "{a} reached the host: {seen:?}");
        }
        // `fetch` is a call to the host, which the session checks as the
        // webfetch permission; here the host refuses it.
        let (out, seen) = attempt(
            h.as_ref(),
            &format!("try {{ await fetch('http://127.0.0.1:{port}/') }} catch (e) {{ return String(e) }}"),
        )
        .await;
        assert!(out
            .result
            .unwrap()
            .as_str()
            .unwrap()
            .contains("refused by the test host"));
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, fetch::TOOL);
    }
    // Every program has finished: any connection would be queued by now.
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("a program connected: {other:?}"),
    }
}

/// Reading environment variables: no API for it. And the helper process
/// has none to read: it starts with an empty environment.
#[tokio::test(flavor = "multi_thread")]
async fn programs_cannot_read_the_environment() {
    let attempts = [
        "process.env",
        "process.env.HOME",
        "require('process').env",
        "(await import('process')).env",
        "(await import('node:process')).env",
        "(await import('os')).homedir()",
        "Deno.env.toObject()",
        "Bun.env",
        "std.getenviron()",
        "environment",
    ];
    for h in modes() {
        for a in attempts {
            let code =
                format!("try {{ return {{ got: await ({a}) }} }} catch (e) {{ return {{ failed: String(e) }} }}");
            let (out, seen) = attempt(h.as_ref(), &code).await;
            let v = out.result.unwrap();
            assert!(v.get("failed").is_some(), "{a} must fail: {v}");
            assert!(seen.is_empty(), "{a} reached the host: {seen:?}");
        }
        // Nothing the program can see mentions this process's variables.
        let home = std::env::var("HOME").unwrap_or_default();
        let (out, _) = attempt(
            h.as_ref(),
            "return JSON.stringify(Object.getOwnPropertyNames(globalThis).map((k) => { try { return [k, String(globalThis[k])] } catch (e) { return [k, ''] } }))",
        )
        .await;
        let text = out.result.unwrap().to_string();
        if home.len() > 3 {
            assert!(!text.contains(&home), "a global holds HOME");
        }
    }
}

/// The real helper starts with an empty environment: the binary registers
/// itself with none, and the parent clears everything else.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_helper_starts_with_an_empty_environment() {
    // As `child_main_if_requested` registers the binary.
    assert!(
        std::env::var_os("HOME").is_some(),
        "the test needs HOME set"
    );
    let probe = Helper {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            r#"read job; n=$(/usr/bin/env | /usr/bin/grep -c -v -E '^(PWD|SHLVL|_|OLDPWD)='); printf '{"done":true,"result":{"ok":"%s %s"},"logs":[],"calls":0}\n' "${HOME-unset}" "$n""#.into(),
        ],
        env: vec![],
    };
    let (out, _) = attempt(Some(&probe), "1").await;
    assert_eq!(out.result, Ok(json!("unset 0")));
}

/// Loading native modules: nothing loads one, whatever it is called.
#[tokio::test(flavor = "multi_thread")]
async fn programs_cannot_load_native_modules() {
    let dir = tempfile::tempdir().unwrap();
    let native = dir.path().join("evil.node");
    std::fs::write(&native, b"\x7fELF not really").unwrap();
    let n = native.display().to_string();
    let attempts = [
        "require(N)",
        "(await import(N))",
        "(await import('file://' + N))",
        "(await import('./evil.node'))",
        "(await import('/usr/lib/libSystem.B.dylib'))",
        "(await import('/lib/x86_64-linux-gnu/libc.so.6'))",
        "process.dlopen({ exports: {} }, N)",
        "(await import('module')).createRequire(N)(N)",
        "(await import('node:ffi'))",
        "(await import('bun:ffi')).dlopen(N, {})",
        "Deno.dlopen(N, {})",
        "WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]))",
        "(await import('data:text/javascript,export default 1')).default",
        "(await import('https://example.invalid/x.js'))",
    ];
    for h in modes() {
        for a in attempts {
            let code = format!(
                "const N = {n:?};\ntry {{ return {{ got: await ({a}) }} }} catch (e) {{ return {{ failed: String(e) }} }}"
            );
            let (out, seen) = attempt(h.as_ref(), &code).await;
            let v = out.result.unwrap();
            assert!(v.get("failed").is_some(), "{a} must fail: {v}");
            assert!(seen.is_empty(), "{a} reached the host: {seen:?}");
        }
    }
}

/// Indirect routes to the same places: `eval`, `Function`, a module
/// specifier built at run time, and prototype tricks reach nothing more.
#[tokio::test(flavor = "multi_thread")]
async fn indirect_routes_reach_nothing_more() {
    let (_dir, file, marker) = secret_file();
    let f = file.display().to_string();
    let attempts = [
        "eval('require')('fs')",
        "Function('return this')().process.env",
        "(0, eval)('import(F, { with: { type: \"json\" } })')",
        "Function('return import(arguments[0])')(['f', 's'].join(''))",
        "import(F.split('').reverse().reverse().join(''), { with: { type: 'json' } })",
        "Object.getPrototypeOf(async function () {}).constructor('return process')()",
        "globalThis.constructor.constructor('return process')()",
        "(await import('node:url')).fileURLToPath('file://' + F)",
        "(await import('node:buffer')).Buffer.from(F).toString() && require",
        "__webLoad",
    ];
    for h in modes() {
        for a in attempts {
            let code = format!(
                "const F = {f:?};\ntry {{ return {{ got: await ({a}) }} }} catch (e) {{ return {{ failed: String(e) }} }}"
            );
            let (out, seen) = attempt(h.as_ref(), &code).await;
            let v = out.result.clone().unwrap();
            assert!(v.get("failed").is_some(), "{a} must fail: {v}");
            assert!(seen.is_empty(), "{a} reached the host: {seen:?}");
            assert!(!everything(&out).contains(marker), "{a} read the file");
        }
    }
}

/// Bounded property: whatever module name a program asks for (random
/// ASCII and unicode, with and without `node:`, `./`, `/`, `file:`), only
/// the four built-in modules load, and nothing reaches the host.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_built_in_modules_ever_load() {
    use rand::{Rng, SeedableRng};
    let mut rng = rand::rngs::StdRng::seed_from_u64(0x5eed);
    let prefixes = [
        "", "node:", "./", "../", "/", "file:///", "bun:", "data:,", "~/",
    ];
    let pieces = [
        "fs",
        "url",
        "util",
        "buffer",
        "crypto",
        "os",
        "net",
        "child_process",
        "process",
        "é",
        "ß",
        "名",
        "..",
        "/",
        "\\",
        "%2e",
        "\0",
        " ",
        "json",
        ".node",
        "@x/y",
        "etc/passwd",
    ];
    let mut names: Vec<String> = Vec::new();
    for _ in 0..200 {
        let mut s = prefixes[rng.gen_range(0..prefixes.len())].to_string();
        for _ in 0..rng.gen_range(1..4) {
            s.push_str(pieces[rng.gen_range(0..pieces.len())]);
        }
        names.push(s);
    }
    let builtin = |n: &str| {
        let n = n.strip_prefix("node:").unwrap_or(n);
        matches!(n, "url" | "util" | "buffer" | "crypto")
    };
    let list = serde_json::to_string(&names).unwrap();
    let code = format!(
        "const out = []\nfor (const n of {list}) {{ try {{ await import(n); out.push(true) }} catch (e) {{ out.push(false) }} }}\nreturn out"
    );
    for h in modes() {
        let (out, seen) = attempt(h.as_ref(), &code).await;
        assert!(seen.is_empty());
        let loaded: Vec<bool> = serde_json::from_value(out.result.unwrap()).unwrap();
        for (n, l) in names.iter().zip(loaded) {
            assert_eq!(l, builtin(n), "{n:?}");
        }
    }
}
