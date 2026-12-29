//! Recognizes a project and says how to build, run and test it.
//!
//! A project gets at most one command for each of Build, Run and Test, and only one it
//! really has: a script its package.json names, a file that is there, tests that exist.
//! The first is the default. Everything else it could run (its other scripts, more
//! programs, apps in its folders) goes in [`Detected::more`], for a list.
//!
//! Commands are the ones a person would type, the same for every device. What a fresh
//! workspace needs before them (installing packages, building) is added when the job
//! runs, by [`crate::autofix::preflight`]. A `bc.toml` always wins over detection. Only
//! files that are sent count, so nothing is offered that the other device will not have.

use std::path::Path;

use bc_proto::cloud::DeviceKind;
use serde::Serialize;

/// How commands are written for the device a job runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Os {
    /// A Mac (or Linux): `sh`, `python3`, `.venv/bin`. Also the guess for a device of
    /// unknown kind, such as a shared Mac.
    #[default]
    Unix,
    Windows,
}

impl Os {
    pub fn of(kind: Option<DeviceKind>) -> Self {
        if kind == Some(DeviceKind::Windows) { Os::Windows } else { Os::Unix }
    }

    /// A command that needs a shell (`&&` between steps), still as an argv.
    pub fn shell(self, script: &str) -> Vec<String> {
        match self {
            Os::Unix => vec!["sh".into(), "-c".into(), script.into()],
            Os::Windows => vec!["cmd".into(), "/d".into(), "/c".into(), script.into()],
        }
    }

    /// The script of a command [`Os::shell`] wrapped, from either system, or of one that
    /// npx runs with a package manager the device lacks (`npx --yes -p pnpm -c <script>`).
    pub fn shell_script(argv: &[String]) -> Option<&str> {
        match argv {
            [sh, c, script] if (sh == "sh" || sh == "bash") && c == "-c" => Some(script),
            [cmd, d, c, script] if cmd == "cmd" && d == "/d" && c == "/c" => Some(script),
            [cmd, c, script] if cmd == "cmd" && c.eq_ignore_ascii_case("/c") => Some(script),
            [npx, yes, p, _, c, script] if npx == "npx" && yes == "--yes" && p == "-p" && c == "-c" => Some(script),
            _ => None,
        }
    }

    pub fn python(self) -> &'static str {
        match self {
            Os::Unix => "python3",
            Os::Windows => "python",
        }
    }

    /// Where a virtualenv keeps its programs, relative to the project.
    pub fn venv_bin(self) -> &'static str {
        match self {
            Os::Unix => ".venv/bin/",
            Os::Windows => ".venv\\Scripts\\",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggestion {
    /// "Build", "Run" or "Test"; in [`Detected::more`], the script or file it runs.
    pub label: String,
    pub argv: Vec<String>,
    /// A server or watcher that runs until stopped, so it should run as a service.
    pub service: bool,
}

impl Suggestion {
    fn service(mut self) -> Self {
        self.service = true;
        self
    }

    fn named(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Detected {
    /// "Rust", "Node (pnpm)", "Python", …
    pub kind: String,
    /// The file that gave it away, such as "Cargo.toml".
    pub reason: String,
    /// What the project is for: at most one each of Build, Run and Test, default first.
    pub suggestions: Vec<Suggestion>,
    /// Everything else that can run here.
    pub more: Vec<Suggestion>,
}

/// The project at `root` and commands for it on a device running `os`.
pub fn detect(root: &Path, os: Os) -> Option<Detected> {
    let files = RootFiles::read(root);
    let apple = os == Os::Unix;
    let mut all: Vec<Detected> = [
        rust(root, &files),
        swift(root, &files).filter(|_| apple),
        xcode(&files).filter(|_| apple),
        node(root, &files, "", os),
        typescript(&files),
        go(root, &files),
        python(root, &files, ""),
        cmake(root, &files, os),
        jvm(&files, os),
        dotnet(root, &files),
        make(root, &files, os),
        html(&files),
        scripts(&files, os),
    ]
    .into_iter()
    .flatten()
    .collect();
    let inside = inside(root, os);
    let Some(main) = all.iter().position(|d| !d.suggestions.is_empty()) else {
        // Nothing at the top: the apps in its folders are the project.
        let mut more = inside;
        more.extend(all.into_iter().filter(is_script_runner).flat_map(|d| d.more));
        let suggestions = if more.is_empty() { return None } else { vec![more.remove(0).named("Run")] };
        return Some(Detected { kind: "Several projects".into(), reason: "its folders".into(), suggestions, more });
    };
    let mut found = all.remove(main);
    // The one app in a project's folders is what running the project means.
    let runs = found.suggestions.iter().any(|s| s.label == "Run");
    if let ([only], false) = (inside.as_slice(), runs) {
        found.suggestions.push(only.clone().named("Run"));
    } else {
        found.more.extend(inside);
    }
    // A Makefile or package.json beside another project often holds its real entry points.
    for other in all.into_iter().filter(is_script_runner) {
        // Under their own names: "make build", or the package.json script's.
        let whole = other.kind == "Make";
        found.more.extend(other.suggestions.into_iter().map(|s| {
            let name = if whole { s.argv.join(" ") } else { s.argv.last().cloned().unwrap_or_default() };
            s.named(name)
        }));
        found.more.extend(other.more);
    }
    let mut seen: Vec<Vec<String>> = found.suggestions.iter().map(|s| s.argv.clone()).collect();
    found.more.retain(|s| {
        let new = !seen.contains(&s.argv);
        seen.push(s.argv.clone());
        new
    });
    Some(found)
}

fn is_script_runner(d: &Detected) -> bool {
    d.kind == "Make" || d.reason == "package.json"
}

/// Names of the files and folders directly inside the project root that are sent.
struct RootFiles(Vec<String>);

impl RootFiles {
    fn read(root: &Path) -> Self {
        let mut names = crate::pack::sent_names(root);
        names.sort();
        RootFiles(names)
    }

    fn has(&self, name: &str) -> bool {
        self.0.iter().any(|n| n == name)
    }

    fn with_ext<'a>(&'a self, ext: &'a str) -> impl Iterator<Item = &'a String> + 'a {
        self.0.iter().filter(move |n| n.ends_with(ext) && !n.starts_with('.'))
    }
}

fn text(root: &Path, name: &str) -> String {
    std::fs::read(root.join(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn s(label: &str, argv: &[&str]) -> Suggestion {
    Suggestion { label: label.to_string(), argv: argv.iter().map(|a| a.to_string()).collect(), service: false }
}

/// A command that needs a shell (`&&` between steps), still an argv.
fn shell(label: &str, script: &str, os: Os) -> Suggestion {
    Suggestion { label: label.to_string(), argv: os.shell(script), service: false }
}

fn found(kind: &str, reason: &str, suggestions: Vec<Suggestion>, more: Vec<Suggestion>) -> Option<Detected> {
    Some(Detected { kind: kind.to_string(), reason: reason.to_string(), suggestions, more })
}

/// `name` inside the folder `dir` of the project ("" for the project itself), as the
/// other device reads it: `/` works everywhere.
fn within(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

/// Apps one or two folders down (`web/`, `services/billing/`), each with the command that
/// runs it from the project's own folder, so whatever they share is there.
fn inside(root: &Path, os: Os) -> Vec<Suggestion> {
    let mut out = Vec::new();
    for dir in crate::pack::sent_folders(root, 2).into_iter().take(MAX_LOOKED) {
        // The path goes into shell lines; one that needs quoting is left out.
        if !dir.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)) {
            continue;
        }
        let path = root.join(&dir);
        let files = RootFiles::read(&path);
        let app = match node(&path, &files, &dir, os) {
            None if ["requirements.txt", "pyproject.toml", "manage.py"].iter().any(|n| files.has(n)) => python(&path, &files, &dir),
            other => other,
        };
        let run = app.and_then(|d| d.suggestions.into_iter().find(|s| s.label == "Run"));
        out.extend(run.map(|s| s.named(dir)));
    }
    out.truncate(MAX_INSIDE);
    out
}

const MAX_INSIDE: usize = 12;
/// Folders looked at, so choosing a whole home folder still answers at once.
const MAX_LOOKED: usize = 300;

fn rust(root: &Path, f: &RootFiles) -> Option<Detected> {
    f.has("Cargo.toml").then_some(())?;
    let mut suggestions = vec![s("Build", &["cargo", "build", "--release"])];
    if root.join("src/main.rs").is_file() {
        suggestions.push(s("Run", &["cargo", "run", "--release"]));
    }
    suggestions.push(s("Test", &["cargo", "test"]));
    let mut bins: Vec<String> = std::fs::read_dir(root.join("src/bin")).into_iter().flatten().filter_map(|e| e.ok())
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".rs")?.to_string()))
        .collect();
    bins.sort();
    let more = bins.iter().map(|b| s(b, &["cargo", "run", "--release", "--bin", b])).collect();
    found("Rust", "Cargo.toml", suggestions, more)
}

/// SwiftPM and Xcode keep their caches in ~/Library no matter what the environment says,
/// so their commands name a folder inside the project instead. The project is deleted
/// with the job's workspace, so these caches are too.
const SWIFTPM_CACHE: &str = ".bc/swiftpm-cache";
const XCODE_DERIVED_DATA: &str = ".bc/DerivedData";
const XCODE_PACKAGES: &str = ".bc/SourcePackages";

fn swift(root: &Path, f: &RootFiles) -> Option<Detected> {
    f.has("Package.swift").then_some(())?;
    let mut suggestions = vec![s("Build", &["swift", "build", "-c", "release", "--cache-path", SWIFTPM_CACHE])];
    if text(root, "Package.swift").contains(".executableTarget") {
        suggestions.push(s("Run", &["swift", "run", "-c", "release", "--cache-path", SWIFTPM_CACHE]));
    }
    if f.has("Tests") {
        suggestions.push(s("Test", &["swift", "test", "--cache-path", SWIFTPM_CACHE]));
    }
    found("Swift", "Package.swift", suggestions, vec![])
}

fn xcode(f: &RootFiles) -> Option<Detected> {
    let project = f.with_ext(".xcodeproj").next()?;
    let build = s("Build", &[
        "xcodebuild", "-project", project,
        "-derivedDataPath", XCODE_DERIVED_DATA,
        "-clonedSourcePackagesDirPath", XCODE_PACKAGES,
        "build",
    ]);
    found("Xcode", project, vec![build], vec![])
}

/// A Node project's package.json, empty when it cannot be read.
pub fn package_json(root: &Path) -> serde_json::Value {
    std::fs::read(root.join("package.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The package manager a Node project uses, from its package.json or lockfile, and the
/// arguments that install its packages. `None` without a package.json.
pub fn node_package_manager(root: &Path) -> Option<(&'static str, &'static str)> {
    let f = RootFiles::read(root);
    f.has("package.json").then_some(())?;
    let named = package_json(root).get("packageManager").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    let uses = |pm: &str, locks: &[&str]| named.starts_with(&format!("{pm}@")) || (named.is_empty() && locks.iter().any(|l| f.has(l)));
    Some(if uses("pnpm", &["pnpm-lock.yaml"]) {
        ("pnpm", if f.has("pnpm-lock.yaml") { "install --frozen-lockfile" } else { "install" })
    } else if uses("yarn", &["yarn.lock"]) {
        ("yarn", if f.has("yarn.lock") { "install --frozen-lockfile" } else { "install" })
    } else if uses("bun", &["bun.lockb", "bun.lock"]) {
        ("bun", "install")
    } else if f.has("package-lock.json") || f.has("npm-shrinkwrap.json") {
        ("npm", "ci")
    } else {
        ("npm", "install")
    })
}

/// How a package manager is told to work in another folder.
pub fn node_folder_flag(pm: &str) -> &'static str {
    match pm {
        "npm" => "--prefix",
        "pnpm" => "--dir",
        _ => "--cwd",
    }
}

/// The virtualenv setup for a Python project with declared dependencies, run inside the
/// job's workspace, with the packages `extra` names. `dir` is the folder of the program it
/// is for, whose own requirements win. `None` when there is nothing to install.
pub fn python_setup(root: &Path, dir: &str, extra: &[&str], os: Os) -> Option<String> {
    let project = text(root, "pyproject.toml");
    let packaged = ["[project]", "[build-system]", "[tool.poetry]"].iter().any(|t| project.contains(t)) || root.join("setup.py").is_file();
    let deps = if let Some(r) = Some(dir).filter(|d| !d.is_empty()).and_then(|d| requirements(&root.join(d)).map(|r| within(d, &r))).or_else(|| requirements(root)) {
        Some(format!("-r {r}"))
    } else {
        packaged.then(|| ".".to_string())
    };
    let deps: Vec<&str> = deps.as_deref().into_iter().chain(extra.iter().copied()).collect();
    if deps.is_empty() {
        return None;
    }
    Some(format!("{} -m venv .venv && {}pip install -q {}", pinned_python(root, os), os.venv_bin(), deps.join(" ")))
}

/// The Python a project asks for in `runtime.txt` (`python-3.12.0`) or `.python-version`
/// (`3.12`), on a device that has it, else the default: the newest Python often lacks
/// prebuilt packages its dependencies need.
fn pinned_python(root: &Path, os: Os) -> String {
    let asked = ["runtime.txt", ".python-version"].iter().find_map(|n| std::fs::read_to_string(root.join(n)).ok());
    let minor = asked.and_then(|t| {
        let v = t.trim().trim_start_matches("python-");
        let mut parts = v.split('.');
        let (major, minor) = (parts.next()?, parts.next()?);
        // Only digits reach the shell command.
        [major, minor].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).then(|| format!("{major}.{minor}"))
    });
    match (minor, os) {
        (Some(v), Os::Unix) => format!("\"$(command -v python{v} || echo python3)\""),
        (Some(v), Os::Windows) => format!("py -{v}"),
        (None, _) => os.python().to_string(),
    }
}

/// `requirements.txt`, else another `requirements*.txt` (`requirements-shared.txt`) with a
/// plain name.
fn requirements(root: &Path) -> Option<String> {
    let f = RootFiles::read(root);
    if f.has("requirements.txt") {
        return Some("requirements.txt".into());
    }
    f.0.into_iter().find(|n| n.starts_with("requirements") && n.ends_with(".txt") && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
}

/// Whether a package.json script can run on `os`: cmd.exe has no `sh`, `rm` or `A=b cmd`.
fn script_runs_on(script: &str, os: Os) -> bool {
    os == Os::Unix || !script.split(['&', '|', ';']).map(str::trim).any(|step| {
        let first = step.split_whitespace().next().unwrap_or_default();
        ["sh", "bash", "rm", "cp", "mv", "export", "source", "."].contains(&first)
            || first.ends_with(".sh")
            || first.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    })
}

fn node(root: &Path, f: &RootFiles, dir: &str, os: Os) -> Option<Detected> {
    let (pm, _) = node_package_manager(root)?;
    let package = package_json(root);
    let scripts: Vec<(&str, &str)> = package.get("scripts").and_then(|v| v.as_object()).into_iter().flatten()
        .filter_map(|(k, v)| Some((k.as_str(), v.as_str()?)))
        .filter(|(_, body)| script_runs_on(body, os))
        .collect();
    let body = |name: &str| scripts.iter().find(|(k, _)| *k == name).map(|(_, b)| *b);
    let run = |label: &str, name: &str| {
        let mut argv = vec![pm];
        if !dir.is_empty() {
            argv.extend([node_folder_flag(pm), dir]);
        }
        argv.extend(["run", name]);
        let service = ["dev", "start", "serve", "preview", "watch", "storybook"].iter().any(|w| name.split([':', '-']).any(|part| part == *w));
        let suggestion = s(label, &argv);
        if service { suggestion.service() } else { suggestion }
    };

    let mut suggestions = Vec::new();
    let mut used = Vec::new();
    if body("build").is_some() {
        suggestions.push(run("Build", "build"));
        used.push("build");
    }
    // The app itself: a tool started directly before one behind a shell script, which
    // often starts databases and the like that a sandboxed job cannot.
    let direct = |name: &&&str| !["sh", "bash", "make", "docker", "docker-compose"].contains(&body(name).unwrap_or_default().split_whitespace().next().unwrap_or_default());
    let servers: Vec<&str> = ["dev", "start", "serve"].into_iter().filter(|n| body(n).is_some()).collect();
    if let Some(name) = servers.iter().find(direct).or(servers.first()) {
        suggestions.push(run("Run", name));
        used.push(name);
    } else {
        let main = package.get("main").and_then(|v| v.as_str()).into_iter().chain(["index.js", "server.js", "app.js", "index.mjs"]);
        if let Some(main) = main.map(|m| m.trim_start_matches("./")).find(|m| root.join(m).is_file()) {
            suggestions.push(s("Run", &["node", &within(dir, main)]));
        }
    }
    // npm init writes a test script that only fails.
    if body("test").is_some_and(|t| !t.contains("no test specified")) {
        suggestions.push(run("Test", "test"));
    }
    used.push("test");
    let ts = f.has("tsconfig.json");
    if suggestions.is_empty() && ts && dir.is_empty() {
        suggestions.push(s("Build", &["npx", "--yes", "-p", "typescript", "tsc", "-p", "."]));
    }

    // npm runs pre and post scripts, and these, by itself.
    let hook = |name: &str| ["prepare", "install", "postinstall", "preinstall"].contains(&name)
        || ["pre", "post"].iter().any(|p| name.strip_prefix(p).is_some_and(|n| body(n).is_some()));
    let more: Vec<Suggestion> = scripts.iter().map(|(name, _)| *name).filter(|n| !used.contains(n) && !hook(n)).map(|n| run(n, n)).collect();
    if suggestions.is_empty() && more.is_empty() {
        return None;
    }
    let lang = if ts { "TypeScript" } else { "Node" };
    let kind = if pm == "npm" { lang.to_string() } else { format!("{lang} ({pm})") };
    found(&kind, "package.json", suggestions, more)
}

/// TypeScript without a package.json: the compiler and tsx come from npx, into the
/// job's isolated npm cache.
fn typescript(f: &RootFiles) -> Option<Detected> {
    if f.has("package.json") {
        return None;
    }
    let run = |label: &str, script: &str| s(label, &["npx", "--yes", "tsx", script]);
    let scripts: Vec<&String> = f.with_ext(".ts").filter(|n| !n.ends_with(".d.ts") && !n.contains(".config.") && !n.contains(".test.")).collect();
    let mut suggestions = Vec::new();
    if f.has("tsconfig.json") {
        suggestions.push(s("Build", &["npx", "--yes", "-p", "typescript", "tsc", "-p", "."]));
    }
    let main = scripts.iter().find(|n| ["index.ts", "main.ts"].contains(&n.as_str())).or(scripts.first());
    suggestions.extend(main.map(|m| run("Run", m)));
    let more = scripts.iter().filter(|n| Some(*n) != main).map(|n| run(n, n)).collect();
    let reason = if f.has("tsconfig.json") { "tsconfig.json".to_string() } else { main?.to_string() };
    found("TypeScript", &reason, suggestions, more)
}

fn go(root: &Path, f: &RootFiles) -> Option<Detected> {
    f.has("go.mod").then_some(())?;
    let mut suggestions = vec![s("Build", &["go", "build", "./..."])];
    let mut more = Vec::new();
    let mut programs: Vec<String> = std::fs::read_dir(root.join("cmd")).into_iter().flatten().filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    programs.sort();
    if f.with_ext(".go").any(|n| text(root, n).lines().any(|l| l.trim() == "package main")) {
        suggestions.push(s("Run", &["go", "run", "."]));
    } else if let [only] = programs.as_slice() {
        suggestions.push(s("Run", &["go", "run", &format!("./cmd/{only}")]));
        programs.clear();
    }
    more.extend(programs.iter().map(|p| s(p, &["go", "run", &format!("./cmd/{p}")])));
    suggestions.push(s("Test", &["go", "test", "./..."]));
    found("Go", "go.mod", suggestions, more)
}

/// How a Python file is started, from what it uses. `dir` is its folder in the project.
fn python_run(label: &str, root: &Path, dir: &str, file: &str) -> Suggestion {
    let code = text(root, file);
    let path = within(dir, file);
    let module = file.trim_end_matches(".py");
    let has = |w: &str| code.contains(w);
    if file == "manage.py" {
        return s(label, &["python", &path, "runserver"]).service();
    }
    if has("import streamlit") {
        return s(label, &["streamlit", "run", &path]).service();
    }
    let starts_itself = has("uvicorn.run(") || has(".run(") || has("__main__");
    if let (Some(line), false) = (code.lines().find(|l| l.contains("= FastAPI(")), starts_itself) {
        let app = format!("{module}:{}", line.split('=').next().unwrap_or("app").split(':').next().unwrap_or("app").trim());
        let argv: Vec<&str> = if dir.is_empty() { vec!["uvicorn", &app] } else { vec!["uvicorn", "--app-dir", dir, &app] };
        return s(label, &argv).service();
    }
    if has("= Flask(") && !starts_itself {
        return s(label, &["flask", "--app", &path, "run"]).service();
    }
    let run = s(label, &["python", &path]);
    let serves = ["uvicorn.run(", "app.run(", "serve_forever(", "run_server(", "HTTPServer("].iter().any(|w| has(w));
    if serves { run.service() } else { run }
}

fn python(root: &Path, f: &RootFiles, dir: &str) -> Option<Detected> {
    let is_test = |n: &str| n.starts_with("test_") || n.ends_with("_test.py");
    let scripts: Vec<&String> = f.with_ext(".py").filter(|n| !is_test(n) && !["setup.py", "conftest.py", "__init__.py"].contains(&n.as_str())).collect();
    let manifest = ["pyproject.toml", "setup.py", "manage.py"].iter().find(|n| f.has(n)).map(|n| n.to_string()).or_else(|| requirements(root));
    let reason = manifest.clone().or_else(|| scripts.first().map(|n| n.to_string()))?;

    // The program: a usual name, else one written to be started, else, in a folder of
    // plain scripts, the first. A package's other modules are not programs.
    let main = ["manage.py", "main.py", "app.py", "server.py", "run.py", "__main__.py"].iter()
        .find_map(|name| scripts.iter().find(|n| n.as_str() == *name))
        .or_else(|| scripts.iter().find(|n| text(root, n).contains("__main__")))
        .or_else(|| scripts.first().filter(|_| manifest.is_none()));
    let mut suggestions = Vec::new();
    if let Some(main) = main {
        suggestions.push(python_run("Run", root, dir, main));
    } else if let Some(package) = f.0.iter().find(|n| dir.is_empty() && root.join(n).join("__main__.py").is_file()) {
        suggestions.push(s("Run", &["python", "-m", package]));
    }
    let has_tests = f.0.iter().any(|n| n.ends_with(".py") && is_test(n))
        || ["tests", "test"].iter().any(|d| f.has(d) && crate::pack::sent_names(&root.join(d)).iter().any(|n| n.ends_with(".py") && is_test(n)))
        || f.has("pytest.ini")
        || text(root, "pyproject.toml").contains("[tool.pytest");
    if has_tests && dir.is_empty() {
        suggestions.push(s("Test", &["python", "-m", "pytest"]));
    }
    let more: Vec<Suggestion> = scripts.iter()
        .filter(|n| Some(*n) != main && (manifest.is_none() || text(root, n).contains("__main__")))
        .map(|n| python_run(n, root, dir, n))
        .collect();
    if suggestions.is_empty() && more.is_empty() {
        return None;
    }
    found("Python", &reason, suggestions, more)
}

fn cmake(root: &Path, f: &RootFiles, os: Os) -> Option<Detected> {
    f.has("CMakeLists.txt").then_some(())?;
    let build = "cmake -S . -B build && cmake --build build --parallel";
    let mut suggestions = vec![shell("Build", build, os)];
    let lists = text(root, "CMakeLists.txt").to_ascii_lowercase();
    if lists.contains("enable_testing") || lists.contains("include(ctest)") {
        suggestions.push(shell("Test", &format!("{build} && ctest --test-dir build"), os));
    }
    found("C/C++ (CMake)", "CMakeLists.txt", suggestions, vec![])
}

fn jvm(f: &RootFiles, os: Os) -> Option<Detected> {
    // The wrapper is a shell script, with a batch file beside it for Windows.
    let wrapper = match os {
        Os::Unix => ("gradlew", "./gradlew"),
        Os::Windows => ("gradlew.bat", "./gradlew.bat"),
    };
    let both = |kind: &str, reason: &str, tool: &[&str], build: &str| {
        let task = |label: &str, t: &str| s(label, &[tool, &[t]].concat());
        found(kind, reason, vec![task("Build", build), task("Test", "test")], vec![])
    };
    if f.has(wrapper.0) {
        return both("Gradle", wrapper.0, &[wrapper.1], "build");
    }
    if f.has("build.gradle") || f.has("build.gradle.kts") {
        return both("Gradle", "build.gradle", &["gradle"], "build");
    }
    f.has("pom.xml").then_some(())?;
    both("Maven", "pom.xml", &["mvn", "-B"], "package")
}

fn dotnet(root: &Path, f: &RootFiles) -> Option<Detected> {
    let solution = f.with_ext(".sln").next();
    let project = f.with_ext(".csproj").next();
    let file = solution.or(project)?;
    let csproj = project.map(|p| text(root, p)).unwrap_or_default();
    let mut suggestions = vec![s("Build", &["dotnet", "build"])];
    if csproj.contains("<OutputType>Exe") || csproj.contains("Sdk.Web") {
        suggestions.push(s("Run", &["dotnet", "run"]));
    }
    if solution.is_some() || csproj.contains("Microsoft.NET.Test.Sdk") {
        suggestions.push(s("Test", &["dotnet", "test"]));
    }
    found(".NET", file, suggestions, vec![])
}

/// Make comes with the Mac's developer tools; Windows has none.
fn make(root: &Path, f: &RootFiles, os: Os) -> Option<Detected> {
    (f.has("Makefile") && os == Os::Unix).then_some(())?;
    let makefile = text(root, "Makefile");
    let mut targets: Vec<&str> = makefile.lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(name, rest)| !rest.starts_with('=') && !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)))
        .map(|(name, _)| name)
        .collect();
    let mut suggestions = Vec::new();
    for (label, names) in [("Build", &["build", "all"][..]), ("Run", &["run", "dev", "start", "serve"]), ("Test", &["test", "check"])] {
        if let Some(name) = names.iter().find(|n| targets.contains(n)) {
            suggestions.push(s(label, &["make", name]));
            targets.retain(|t| t != name);
        }
    }
    if suggestions.is_empty() {
        suggestions.push(s("Build", &["make"]));
    }
    let more = targets.iter().map(|t| s(&format!("make {t}"), &["make", t])).collect();
    found("Make", "Makefile", suggestions, more)
}

/// A static site is only served; port forwarding brings it to this computer's
/// http://localhost:8000.
fn html(f: &RootFiles) -> Option<Detected> {
    let page = if f.has("index.html") { "index.html".to_string() } else { f.with_ext(".html").next()?.clone() };
    found("HTML", &page, vec![s("Run", &["python", "-m", "http.server", "8000", "-b", "127.0.0.1"]).service()], vec![])
}

fn scripts(f: &RootFiles, os: Os) -> Option<Detected> {
    let mut all = Vec::new();
    if os == Os::Unix {
        all.extend(f.with_ext(".sh").map(|n| s(n, &["sh", n])));
    } else {
        all.extend(f.with_ext(".cmd").chain(f.with_ext(".bat")).map(|n| s(n, &[&format!("./{n}")])));
        all.extend(f.with_ext(".ps1").map(|n| s(n, &["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", n])));
    }
    all.extend(f.with_ext(".js").chain(f.with_ext(".mjs")).filter(|n| !n.contains(".config.")).map(|n| s(n, &["node", n])));
    if all.is_empty() {
        return None;
    }
    let main = all.remove(0);
    let reason = main.label.clone();
    found("Scripts", &reason, vec![main.named("Run")], all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let path = dir.path().join(name);
            if name.ends_with('/') {
                std::fs::create_dir_all(&path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, body).unwrap();
            }
        }
        dir
    }

    fn on(files: &[(&str, &str)], os: Os) -> Detected {
        detect(project(files).path(), os).unwrap()
    }

    /// The buttons, as "Build: npm run build", with a * for a server.
    fn buttons(d: &Detected) -> Vec<String> {
        d.suggestions.iter().map(|s| format!("{}: {}{}", s.label, s.argv.join(" "), if s.service { " *" } else { "" })).collect()
    }

    fn more(d: &Detected) -> Vec<&str> {
        d.more.iter().map(|s| s.label.as_str()).collect()
    }

    #[test]
    fn a_web_app_gets_build_run_and_test_and_the_rest_in_the_list() {
        let pkg = r#"{"scripts":{"dev":"astro dev","build":"astro build","preview":"astro preview","test":"node --test tests/","postinstall":"x","prebuild":"y"}}"#;
        let d = on(&[("package.json", pkg), ("package-lock.json", ""), ("tsconfig.json", "")], Os::Unix);
        assert_eq!((d.kind.as_str(), d.reason.as_str()), ("TypeScript", "package.json"));
        assert_eq!(buttons(&d), ["Build: npm run build", "Run: npm run dev *", "Test: npm run test"]);
        assert_eq!(more(&d), ["preview"], "hooks npm runs by itself are not offered");
        assert_eq!(buttons(&on(&[("package.json", pkg)], Os::Windows)), buttons(&d), "the same command for every device");
    }

    #[test]
    fn nothing_a_project_does_not_have_is_offered() {
        // npm init's placeholder test, and no index.js to run.
        let d = detect(project(&[("package.json", r#"{"main":"index.js","scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#)]).path(), Os::Unix);
        assert_eq!(d, None);
        // Scripts only for checks beside a Go program: it is a Go project.
        let d = on(&[("package.json", r#"{"packageManager":"pnpm@11.7.0","scripts":{"check:deps":"node x.mjs"}}"#), ("go.mod", ""), ("cmd/api/main.go", ""), ("cmd/worker/main.go", ""), ("Makefile", "build:\n\tgo build\nVERSION := 1\n")], Os::Unix);
        assert_eq!(d.kind, "Go");
        assert_eq!(buttons(&d), ["Build: go build ./...", "Test: go test ./..."]);
        assert_eq!(more(&d), ["api", "worker", "check:deps", "make build"]);
        // A library crate has nothing to run, and a workspace no single program.
        assert_eq!(buttons(&on(&[("Cargo.toml", "")], Os::Unix)), ["Build: cargo build --release", "Test: cargo test"]);
        assert_eq!(on(&[("Cargo.toml", ""), ("src/main.rs", "")], Os::Unix).suggestions[1].label, "Run");
    }

    #[test]
    fn only_what_runs_on_the_device_is_offered() {
        let pkg = r#"{"scripts":{"dev":"bash scripts/local.sh start","build":"next build","start":"next start","clean":"rm -rf .next","ci":"NODE_ENV=test next build"}}"#;
        let d = on(&[("package.json", pkg)], Os::Windows);
        assert_eq!(buttons(&d), ["Build: npm run build", "Run: npm run start *"]);
        assert!(more(&d).is_empty());
        // On a Mac the script behind a shell is still there, but the app itself leads.
        let d = on(&[("package.json", pkg)], Os::Unix);
        assert_eq!(buttons(&d)[1], "Run: npm run start *");
        assert_eq!(more(&d), ["ci", "clean", "dev"]);
        let make = [("go.mod", ""), ("Makefile", "build:\n\tgo build\n")];
        assert!(more(&on(&make, Os::Windows)).is_empty(), "Windows has no make");
        assert_eq!(more(&on(&make, Os::Unix)), ["make build"]);
        assert_eq!(buttons(&on(&[("gradlew", ""), ("gradlew.bat", "")], Os::Windows))[0], "Build: ./gradlew.bat build");
        assert_eq!(on(&[("Package.swift", ""), ("main.py", "")], Os::Windows).kind, "Python");
        assert_eq!(buttons(&on(&[("build.cmd", ""), ("run.sh", "")], Os::Windows)), ["Run: ./build.cmd"]);
    }

    #[test]
    fn files_that_are_not_sent_do_not_count() {
        let d = detect(project(&[(".gitignore", "dist\nscratch.py\n"), ("dist/index.html", ""), ("scratch.py", ""), ("node_modules/x/package.json", "{}")]).path(), Os::Unix);
        assert_eq!(d, None);
    }

    #[test]
    fn the_package_manager_comes_from_package_json_then_the_lockfile() {
        let pm = |files: &[(&str, &str)]| node_package_manager(project(files).path()).unwrap();
        assert_eq!(pm(&[("package.json", "{}"), ("pnpm-lock.yaml", "")]), ("pnpm", "install --frozen-lockfile"));
        assert_eq!(pm(&[("package.json", r#"{"packageManager":"yarn@4.1.0"}"#), ("package-lock.json", "")]), ("yarn", "install"));
        assert_eq!(pm(&[("package.json", "{}"), ("package-lock.json", "")]), ("npm", "ci"));
        assert_eq!(pm(&[("package.json", "{}")]), ("npm", "install"));
    }

    #[test]
    fn python_programs_are_started_the_way_they_are_written() {
        let run = |files: &[(&str, &str)]| buttons(&on(files, Os::Unix))[0].clone();
        assert_eq!(run(&[("main.py", "print(1)")]), "Run: python main.py");
        assert_eq!(run(&[("requirements.txt", ""), ("app.py", "app = Flask(__name__)\napp.run()")]), "Run: python app.py *");
        assert_eq!(run(&[("app.py", "app = Flask(__name__)\n")]), "Run: flask --app app.py run *");
        assert_eq!(run(&[("main.py", "api: FastAPI = FastAPI()\n")]), "Run: uvicorn main:api *");
        assert_eq!(run(&[("dash.py", "import streamlit as st")]), "Run: streamlit run dash.py *");
        assert_eq!(run(&[("manage.py", "")]), "Run: python manage.py runserver *");
        assert_eq!(run(&[("pyproject.toml", ""), ("tool/__main__.py", "")]), "Run: python -m tool");
    }

    #[test]
    fn python_modules_and_tests_are_not_programs() {
        let d = on(&[("pyproject.toml", "[tool.pytest.ini_options]"), ("lib.py", ""), ("test_lib.py", ""), ("cli.py", "if __name__ == '__main__': main()")], Os::Unix);
        assert_eq!(buttons(&d), ["Run: python cli.py", "Test: python -m pytest"]);
        assert!(more(&d).is_empty(), "{:?}", d.more);
        // A folder of plain scripts: the first, and the others in the list.
        let d = on(&[("heavy_benchmark.py", ""), ("palindrome_checker.py", "")], Os::Unix);
        assert_eq!((buttons(&d)[0].as_str(), more(&d)), ("Run: python heavy_benchmark.py", vec!["palindrome_checker.py"]));
        // A tests folder with no Python tests in it is not a pytest suite.
        assert_eq!(buttons(&on(&[("main.py", ""), ("tests/readme.md", "")], Os::Unix)).len(), 1);
    }

    #[test]
    fn apps_in_folders_run_from_the_whole_project() {
        let flask = "app = Flask(__name__)\nif __name__ == '__main__':\n    app.run()";
        let d = on(&[
            ("requirements-shared.txt", ""), ("tests/test_all.py", ""), ("gateway/requirements.txt", ""), ("gateway/app.py", flask),
            ("services/cases/requirements.txt", ""), ("services/cases/app.py", flask), ("web/package.json", r#"{"scripts":{"dev":"vite"}}"#),
        ], Os::Unix);
        assert_eq!(buttons(&d), ["Test: python -m pytest"]);
        let list: Vec<String> = d.more.iter().map(|s| format!("{}: {}", s.label, s.argv.join(" "))).collect();
        assert_eq!(list, ["gateway: python gateway/app.py", "services/cases: python services/cases/app.py", "web: npm --prefix web run dev"]);
        // The only app there is becomes Run.
        let d = on(&[("web/package.json", r#"{"scripts":{"dev":"vite"}}"#), ("web/pnpm-lock.yaml", "")], Os::Unix);
        assert_eq!(buttons(&d), ["Run: pnpm --dir web run dev *"]);
    }

    #[test]
    fn python_setup_reads_the_program_s_own_requirements() {
        let p = project(&[("requirements.txt", ""), ("runtime.txt", "python-3.12.0"), ("api/requirements.txt", "")]);
        let setup = python_setup(p.path(), "api", &["pytest"], Os::Unix).unwrap();
        assert_eq!(setup, "\"$(command -v python3.12 || echo python3)\" -m venv .venv && .venv/bin/pip install -q -r api/requirements.txt pytest");
        assert!(python_setup(p.path(), "", &[], Os::Windows).unwrap().ends_with(".venv\\Scripts\\pip install -q -r requirements.txt"));
        // Only digits of a version reach the shell, and a pyproject with only tool settings is no package.
        let p = project(&[("requirements.txt", ""), (".python-version", "3.11; rm -rf /")]);
        assert!(python_setup(p.path(), "", &[], Os::Unix).unwrap().starts_with("python3 -m venv"));
        assert_eq!(python_setup(project(&[("pyproject.toml", "[tool.ruff]")]).path(), "", &[], Os::Unix), None);
    }

    #[test]
    fn other_toolchains() {
        let first = |files: &[(&str, &str)]| buttons(&on(files, Os::Unix));
        assert_eq!(first(&[("Package.swift", ".executableTarget(")]), ["Build: swift build -c release --cache-path .bc/swiftpm-cache", "Run: swift run -c release --cache-path .bc/swiftpm-cache"]);
        assert_eq!(
            first(&[("App.xcodeproj/", "")]),
            ["Build: xcodebuild -project App.xcodeproj -derivedDataPath .bc/DerivedData -clonedSourcePackagesDirPath .bc/SourcePackages build"]
        );
        assert_eq!(first(&[("CMakeLists.txt", "")]).len(), 1);
        assert_eq!(first(&[("CMakeLists.txt", "enable_testing()")]).len(), 2);
        assert_eq!(first(&[("pom.xml", "")]), ["Build: mvn -B package", "Test: mvn -B test"]);
        assert_eq!(first(&[("App.csproj", "<OutputType>Exe</OutputType>")]), ["Build: dotnet build", "Run: dotnet run"]);
        assert_eq!(first(&[("go.mod", ""), ("main.go", "package main\n")])[1], "Run: go run .");
        assert_eq!(first(&[("index.html", ""), ("app.js", "")]), ["Run: python -m http.server 8000 -b 127.0.0.1 *"]);
        assert_eq!(first(&[("main.ts", ""), ("types.d.ts", "")]), ["Run: npx --yes tsx main.ts"]);
        assert_eq!(first(&[("Makefile", "all:\n\tcc\nrun: all\n\t./a\n")]), ["Build: make all", "Run: make run"]);
    }

    #[test]
    fn unknown_or_empty_folder_detects_nothing() {
        assert!(detect(project(&[("README.md", "")]).path(), Os::Unix).is_none());
        assert!(detect(Path::new("/definitely/not/here"), Os::Unix).is_none());
    }
}
