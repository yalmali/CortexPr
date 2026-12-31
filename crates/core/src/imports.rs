//! Imports of packages the project does not have. Models invent package names,
//! and attackers register the names they invent, so an unknown one deserves a
//! look before it is installed. Offline: only manifests, lock files and
//! installed packages of the workspace are read. Rust is left to the compiler,
//! which names a missing crate itself.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

const NODE_BUILTINS: &str = " assert async_hooks buffer child_process cluster console constants crypto dgram diagnostics_channel dns domain events fs http http2 https inspector module net os path perf_hooks process punycode querystring readline repl stream string_decoder sys timers tls trace_events tty url util v8 vm wasi worker_threads zlib ";

const PYTHON_STDLIB: &str = " __future__ abc argparse array ast asyncio atexit base64 bdb binascii bisect builtins bz2 calendar cmath cmd code codecs codeop collections colorsys compileall concurrent configparser contextlib contextvars copy copyreg cProfile csv ctypes curses dataclasses datetime dbm decimal difflib dis distutils doctest email encodings ensurepip enum errno faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac html http idlelib imaplib imp importlib inspect io ipaddress itertools json keyword lib2to3 linecache locale logging lzma mailbox marshal math mimetypes mmap modulefinder msvcrt multiprocessing netrc numbers operator optparse os pathlib pdb pickle pickletools pkgutil platform plistlib poplib posix posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc queue quopri random re readline reprlib resource rlcompleter runpy sched secrets select selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 ssl stat statistics string stringprep struct subprocess symtable sys sysconfig syslog tabnanny tarfile tempfile termios test textwrap threading time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle types typing unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg winsound wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo ";

/// Import names that differ from the name of the distribution.
const PYTHON_DISTRIBUTIONS: &[(&str, &str)] = &[
    ("yaml", "pyyaml"),
    ("cv2", "opencv"),
    ("pil", "pillow"),
    ("sklearn", "scikit-learn"),
    ("skimage", "scikit-image"),
    ("bs4", "beautifulsoup4"),
    ("dotenv", "python-dotenv"),
    ("dateutil", "python-dateutil"),
    ("jwt", "pyjwt"),
    ("serial", "pyserial"),
    ("usb", "pyusb"),
    ("git", "gitpython"),
    ("magic", "python-magic"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("telegram", "python-telegram-bot"),
    ("attr", "attrs"),
    ("crypto", "pycryptodome"),
    ("openssl", "pyopenssl"),
    ("psycopg2", "psycopg2"),
    ("mysqldb", "mysqlclient"),
    ("zmq", "pyzmq"),
    ("google", "google"),
    ("pkg_resources", "setuptools"),
    ("_pytest", "pytest"),
];

/// Packages imported by `text` (the file `rel`) that nothing in the workspace
/// knows. Empty when the project has no manifest to compare with.
pub(crate) fn unknown_packages(root: &Path, rel: &str, text: &str) -> Vec<String> {
    match rel.rsplit('.').next().unwrap_or("") {
        _ if is_js(rel) => unknown_js(root, rel, text),
        "py" => unknown_python(root, rel, text),
        _ => Vec::new(),
    }
}

/// Text of a regular file of sane size. A repository may ship `AGENTS.md` as a
/// link to `/dev/zero` or to a private file.
pub(crate) fn read(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= 32 * 1024 * 1024)
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

/// The directories of `rel` inside the workspace, innermost first.
fn ancestors(root: &Path, rel: &str) -> Vec<std::path::PathBuf> {
    root.join(rel)
        .ancestors()
        .skip(1)
        .take_while(|d| d.starts_with(root))
        .map(Path::to_path_buf)
        .collect()
}

fn is_js(rel: &str) -> bool {
    matches!(
        rel.rsplit('.').next().unwrap_or(""),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte"
    )
}

/// Packages a JavaScript or TypeScript file imports; empty for other files.
pub(crate) fn js_imports(rel: &str, text: &str) -> BTreeSet<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    if !is_js(rel) {
        return BTreeSet::new();
    }
    let re = RE.get_or_init(|| {
        Regex::new(
            r#"(?m)(?:^\s*(?:import|export)\b[^'"`;]*?\bfrom\s*|^\s*import\s*|\b(?:require|import)\s*\(\s*)['"]([^'"\s]+)['"]"#,
        )
        .expect("static regex")
    });
    re.captures_iter(text)
        .filter_map(|c| js_package(&c[1]))
        .collect()
}

/// Dependencies named in a package.json.
pub(crate) fn declared_packages(manifest: &Value) -> Vec<String> {
    [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ]
    .iter()
    .filter_map(|key| manifest[*key].as_object())
    .flat_map(|names| names.keys().cloned())
    .collect()
}

fn unknown_js(root: &Path, rel: &str, text: &str) -> Vec<String> {
    let names = js_imports(rel, text);
    if names.is_empty() {
        return Vec::new();
    }
    let dirs = ancestors(root, rel);
    let mut declared: HashSet<String> = HashSet::new();
    let mut has_manifest = false;
    let mut aliases: Vec<String> = Vec::new();
    let mut locks = String::new();
    for dir in &dirs {
        if let Some(manifest) =
            read(&dir.join("package.json")).and_then(|t| serde_json::from_str::<Value>(&t).ok())
        {
            has_manifest = true;
            declared.extend(manifest["name"].as_str().map(str::to_string));
            declared.extend(declared_packages(&manifest));
        }
        for name in [
            "tsconfig.json",
            "tsconfig.app.json",
            "tsconfig.base.json",
            "jsconfig.json",
        ] {
            // Comments are common there, so the keys are read as text.
            aliases.extend(
                read(&dir.join(name))
                    .map(|t| alias_prefixes(&t))
                    .into_iter()
                    .flatten(),
            );
        }
        for name in [
            "vite.config.ts",
            "vite.config.js",
            "webpack.config.js",
            "deno.json",
            "import_map.json",
        ] {
            locks.extend(read(&dir.join(name)));
        }
        for name in [
            "package-lock.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "bun.lock",
        ] {
            locks.extend(read(&dir.join(name)));
        }
    }
    if !has_manifest {
        return Vec::new();
    }
    let mut unknown: Vec<String> = names
        .into_iter()
        .filter(|name| {
            !declared.contains(name)
                && !declared.contains(&format!("@types/{name}"))
                && !aliases
                    .iter()
                    .any(|a| name.starts_with(a) || a.starts_with(&format!("{name}/")))
                && !mentions(&locks, name)
                && !dirs.iter().any(|d| {
                    d.join("node_modules").join(name).exists()
                        // `baseUrl` imports: a folder or file of the project
                        || d.join(name).exists()
                        || d.join("src").join(name).exists()
                })
        })
        .collect();
    if !unknown.is_empty() {
        // Packages of the same monorepo.
        let own: HashSet<String> = crate::checkpoint::list_workspace_files(root)
            .iter()
            .filter(|p| p.file_name().is_some_and(|n| n == "package.json"))
            .filter_map(|p| serde_json::from_str::<Value>(&read(p)?).ok())
            .filter_map(|v| v["name"].as_str().map(str::to_string))
            .collect();
        unknown.retain(|n| !own.contains(n));
    }
    unknown
}

/// `name` as a whole word in a lock or config file.
fn mentions(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let edge = |c: Option<char>| {
            c.is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        };
        let before = text[..at].chars().next_back();
        // `@scope/name` is another package than `name`.
        let scoped = !name.starts_with('@')
            && before == Some('/')
            && text[..at - 1]
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '@' | '-' | '_')))
                .next()
                .is_some_and(|s| s.starts_with('@'));
        edge(before) && !scoped && edge(text[at + name.len()..].chars().next())
    })
}

/// Keys of `paths`; `lib`, `types` and `include` hold lists too.
fn alias_prefixes(tsconfig: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#""([^"]+)"\s*:\s*\["#).expect("static regex"));
    let tsconfig: String = tsconfig
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let Some(at) = tsconfig.find("\"paths\"") else {
        return Vec::new();
    };
    let paths = &tsconfig[at..];
    let paths = &paths[..paths.find('}').unwrap_or(paths.len())];
    re.captures_iter(paths)
        .map(|c| c[1].trim_end_matches('*').to_string())
        .filter(|a| !a.is_empty())
        .collect()
}

/// Package part of an import path; `None` for files, aliases and builtins.
fn js_package(spec: &str) -> Option<String> {
    if spec.starts_with(['.', '/', '~', '#', '$'])
        || spec.starts_with("@/")
        || spec.contains([':', '\\'])
    {
        return None;
    }
    let mut parts = spec.split('/');
    let first = parts.next()?;
    if NODE_BUILTINS.contains(&format!(" {first} ")) {
        return None;
    }
    if first.starts_with('@') {
        return Some(format!("{first}/{}", parts.next()?));
    }
    Some(first.to_string())
}

fn unknown_python(root: &Path, rel: &str, text: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?m)^\s*(?:from\s+([A-Za-z_]\w*)[\w.]*\s+import\b|import\s+([A-Za-z_][\w., \t]*))",
        )
        .expect("static regex")
    });
    let mut names = BTreeSet::new();
    for c in re.captures_iter(text) {
        if let Some(m) = c.get(1) {
            names.insert(m.as_str().to_string());
        } else {
            for part in c[2].split(',') {
                let name = part.trim().split([' ', '.', '\t']).next().unwrap_or("");
                names.insert(name.to_string());
            }
        }
    }
    names.retain(|n| !n.is_empty() && !PYTHON_STDLIB.contains(&format!(" {n} ")));
    if names.is_empty() {
        return Vec::new();
    }
    let dirs = ancestors(root, rel);
    let mut manifests = String::new();
    let mut site_packages = Vec::new();
    for dir in &dirs {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if matches!(
                name.as_str(),
                "pyproject.toml"
                    | "setup.py"
                    | "setup.cfg"
                    | "pipfile"
                    | "pipfile.lock"
                    | "poetry.lock"
                    | "uv.lock"
                    | "environment.yml"
                    | "environment.yaml"
            ) || (name.contains("requirements") && name.ends_with(".txt"))
            {
                for line in read(&entry.path()).unwrap_or_default().lines() {
                    // A name in a comment is not installed.
                    if !line.trim_start().starts_with('#') {
                        manifests.push_str(&line.to_lowercase());
                        manifests.push('\n');
                    }
                }
            } else if matches!(name.as_str(), ".venv" | "venv" | "env") {
                site_packages.push(entry.path().join("Lib/site-packages"));
                for lib in fs::read_dir(entry.path().join("lib"))
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    site_packages.push(lib.path().join("site-packages"));
                }
            }
        }
    }
    if manifests.is_empty() {
        return Vec::new();
    }
    let manifests = manifests.replace('_', "-");
    let local = |name: &str| {
        dirs.iter().any(|d| {
            [d.clone(), d.join("src")]
                .iter()
                .any(|d| d.join(name).is_dir() || d.join(format!("{name}.py")).is_file())
        })
    };
    names
        .into_iter()
        .filter(|name| {
            let low = name.to_lowercase();
            let listed = PYTHON_DISTRIBUTIONS
                .iter()
                .find(|(import, _)| *import == low)
                .map_or(low.as_str(), |(_, dist)| dist);
            !lists_distribution(&manifests, &listed.replace('_', "-"))
                && !local(name)
                && !site_packages
                    .iter()
                    .any(|d| d.join(name).exists() || d.join(format!("{name}.py")).exists())
        })
        .collect()
}

/// `requests` is listed by `types-requests==2`, `opencv` by `opencv-python`
/// and `serial` by `pyserial`, but `toml` is not listed by `tomli`.
fn lists_distribution(manifests: &str, name: &str) -> bool {
    manifests.match_indices(name).any(|(at, _)| {
        let before = manifests[..at]
            .rsplit(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        let after = manifests[at + name.len()..]
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or("");
        matches!(before, "" | "py" | "python")
            && (matches!(after, "" | "s" | "py" | "python")
                || after.bytes().all(|b| b.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_names_from_import_paths() {
        assert_eq!(js_package("react/jsx-runtime").as_deref(), Some("react"));
        assert_eq!(js_package("@a/b/c").as_deref(), Some("@a/b"));
        for local in [
            "./x",
            "node:fs",
            "fs/promises",
            "@/lib",
            "~/x",
            "virtual:pwa",
            "$lib/x",
        ] {
            assert_eq!(js_package(local), None, "{local}");
        }
    }

    #[test]
    fn only_the_paths_of_a_tsconfig_are_aliases() {
        let config = r#"{ "compilerOptions": { "lib": ["DOM"], "types": ["node"],
            "paths": { "@app/*": ["./src/*"], "ui": ["./ui"] } }, "include": ["src"] }"#;
        assert_eq!(alias_prefixes(config), ["@app/", "ui"]);
        assert!(alias_prefixes(r#"{ "include": ["src"] }"#).is_empty());
        let commented = "{\n  // \"paths\": { \"@old/*\": [\"x\"] },\n  \"paths\": {\n    \"@app/*\": [\n      \"./src/*\"\n    ]\n  }\n}";
        assert_eq!(alias_prefixes(commented), ["@app/"]);
    }

    #[test]
    fn a_python_name_inside_another_is_not_listed() {
        let manifest = "tomli>=2\ncatalog==1\ntypes-requests\nopencv-python\npyserial\nattrs\nbeautifulsoup4\n";
        for name in ["toml", "log", "quest", "cat"] {
            assert!(!lists_distribution(manifest, name), "{name}");
        }
        for name in [
            "tomli",
            "requests",
            "opencv",
            "serial",
            "attr",
            "beautifulsoup",
        ] {
            assert!(lists_distribution(manifest, name), "{name}");
        }
    }

    #[test]
    fn lock_files_are_matched_by_whole_names() {
        assert!(mentions("\"node_modules/scheduler\": {", "scheduler"));
        assert!(mentions("scheduler@^1:", "scheduler"));
        assert!(!mentions("node_modules/scheduler-x", "scheduler"));
        assert!(!mentions("node_modules/@evil/scheduler\"", "scheduler"));
    }
}
