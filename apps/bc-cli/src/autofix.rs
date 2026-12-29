//! Gets a command ready for a fresh workspace, where nothing is installed or built:
//! `node_modules` and virtualenvs are never sent, nor is what `.gitignore` names, such as
//! `dist/`.
//!
//! [`preflight`] adds the install and build a command needs before it. [`after_failure`]
//! reads a failed run's output, recognizes what was wrong (a missing module, command or
//! build file, a lockfile out of step, packages in conflict, a port in use) and returns a
//! corrected command to run once more. Both return a [`Fix`] that says what it does, for
//! the person watching. Everything installs inside the job's workspace, so nothing stays
//! on the device. Fixes are written for the device that runs the job ([`Os`]).

use std::path::Path;

use crate::detect::{node_folder_flag, node_package_manager, package_json, python_setup, Os};

#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    /// One sentence for the flight log, such as "Installing dependencies first".
    pub reason: String,
    pub argv: Vec<String>,
    /// What [`preflight`] runs before the command, as a person would type it.
    pub first: Vec<String>,
}

const PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];

/// Commands that run Node code or Node tooling.
const NODE_TOOLS: &[&str] = &[
    "node", "npm", "npx", "pnpm", "yarn", "bun", "tsx", "ts-node", "tsc", "vite", "next", "nuxt", "astro",
    "webpack", "rollup", "esbuild", "jest", "vitest", "mocha", "eslint", "prettier", "nodemon",
];

/// Commands that run Python code.
const PYTHONS: &[&str] = &["python", "python3"];

/// Python tools a virtualenv needs before it can run them, whether or not the project
/// lists them.
const PYTHON_TOOLS: &[&str] = &["pytest", "flask", "uvicorn", "gunicorn", "django-admin", "streamlit", "jupyter"];

/// Import names that differ from the package that provides them.
const PYTHON_PACKAGES: &[(&str, &str)] = &[
    ("cv2", "opencv-python"), ("PIL", "pillow"), ("sklearn", "scikit-learn"), ("yaml", "pyyaml"),
    ("bs4", "beautifulsoup4"), ("dotenv", "python-dotenv"), ("dateutil", "python-dateutil"),
    ("jwt", "pyjwt"), ("magic", "python-magic"), ("Crypto", "pycryptodome"), ("serial", "pyserial"),
];

/// Build output folders a start command may need.
const BUILD_DIRS: &[&str] = &["dist", "build", "out", ".next", ".output"];

/// Servers that only serve what a build made.
const SERVES_A_BUILD: &[&str] = &["next start", "vite preview", "astro preview", "nuxt start", "nuxt preview", "remix-serve", "react-router-serve", "gatsby serve"];

/// Script names people type without `run`, which npm does not know as commands.
const NOT_NPM_COMMANDS: &[&str] = &["build", "dev", "serve", "preview", "lint", "typecheck", "format", "check"];

/// The command as the device calls its programs: Python is `python3` on a Mac and `python`
/// on Windows, so either works from anywhere.
pub fn for_device(argv: &[String], os: Os) -> Vec<String> {
    let named = |word: &str| PYTHONS.contains(&word).then(|| os.python());
    if Os::shell_script(argv).is_some() {
        let steps: Vec<String> = steps(argv, os).iter().map(|s| match s.split_once(' ') {
            Some((first, rest)) => named(first).map_or_else(|| s.clone(), |p| format!("{p} {rest}")),
            None => s.clone(),
        }).collect();
        return with_steps(argv, &steps, os);
    }
    let mut argv = argv.to_vec();
    if let Some(first) = argv.first_mut() {
        if let Some(python) = named(first) {
            *first = python.to_string();
        }
    }
    argv
}

/// Before a run: the install and build the command needs, which the upload left out.
pub fn preflight(project: &Path, argv: &[String], os: Os) -> Option<Fix> {
    let mut steps = steps(argv, os);
    let programs: Vec<String> = steps.iter().map(|s| program(s).to_string()).collect();
    let installs = steps.iter().any(|s| installs(s));

    if let Some(at) = programs.iter().position(|p| NODE_TOOLS.contains(&p.as_str())) {
        let dir = step_folder(&steps[at]);
        let root = project.join(&dir);
        let (pm, install) = node_package_manager(&root)?;
        let flag = if dir.is_empty() { String::new() } else { format!("{} {} ", node_folder_flag(pm), quote(&dir, os)) };
        let mut first = Vec::new();
        if !installs && has_packages(&root) {
            first.push(format!("{pm} {flag}{install}"));
        }
        // The build goes after an install the command does itself.
        let last = steps.len() - 1;
        let builds = steps.iter().any(|s| s.split_whitespace().any(|w| w == "build"));
        let build = (!builds && needs_build(&root, &steps[last]) && script(&root, "build").is_some()).then(|| format!("{pm} {flag}run build"));
        let reason = match (first.is_empty(), &build) {
            (true, None) => return None,
            (false, None) => "Installing dependencies first (they are not uploaded)",
            (false, Some(_)) => "Installing dependencies and building first (neither is uploaded)",
            (true, Some(_)) => "Building first (build output is not uploaded)",
        };
        let shown: Vec<String> = first.iter().chain(&build).cloned().collect();
        if let Some(build) = build {
            steps.insert(last, build);
        }
        steps.splice(at..at, first);
        return Some(Fix { reason: reason.into(), argv: with_steps(argv, &steps, os), first: shown });
    }

    let at = programs.iter().position(|p| PYTHONS.contains(&p.as_str()) || PYTHON_TOOLS.contains(&p.as_str()))?;
    if installs || steps.iter().any(|s| s.contains("-m venv")) {
        return None;
    }
    // The tool itself, when the command is one or runs one (`python -m pytest`).
    let tool: Vec<&str> = PYTHON_TOOLS.iter().filter(|t| programs[at] == **t || steps[at].contains(&format!("-m {t}"))).copied().collect();
    let setup = python_setup(project, &step_folder(&steps[at]), &tool, os)?;
    steps[at] = in_venv(&steps[at], os);
    steps.insert(at, setup.clone());
    // Shown without the virtualenv it goes into, which is nobody's business.
    let shown = setup.rsplit_once("pip install -q ").map(|(_, what)| format!("pip install {what}")).unwrap_or(setup);
    Some(Fix { reason: "Installing Python dependencies into the workspace first".into(), argv: with_steps(argv, &steps, os), first: vec![shown] })
}

/// After a failed run: a corrected command, when the output shows what was wrong.
pub fn after_failure(project: &Path, argv: &[String], output: &str, os: Os) -> Option<Fix> {
    let has = |w: &str| output.contains(w);
    let fix = |reason: &str, argv: Vec<String>| Some(Fix { reason: reason.into(), argv, first: vec![] });
    // The command with every step that `change` returns something new for changed.
    let changed = |change: &dyn Fn(&str) -> Option<String>| {
        let old = steps(argv, os);
        let new: Vec<String> = old.iter().map(|s| change(s).unwrap_or_else(|| s.clone())).collect();
        (new != old).then(|| with_steps(argv, &new, os))
    };

    // A TypeScript file run with plain node.
    if has("ERR_UNKNOWN_FILE_EXTENSION") || has("Unknown file extension \".ts\"") {
        if let Some(script) = argv.iter().find(|a| a.ends_with(".ts") || a.ends_with(".mts")) {
            let mut fixed = vec!["npx".to_string(), "--yes".into(), "tsx".into(), script.clone()];
            fixed.extend(argv.iter().skip_while(|a| *a != script).skip(1).cloned());
            return fix("Running the TypeScript file with tsx", fixed);
        }
    }

    // A server whose port something else has, often this project's server from an earlier run.
    let old = steps(argv, os);
    let (last, before) = old.split_last()?;
    if let Some(port) = port_in_use(output, last) {
        let next = (port + 1).to_string();
        let words: Vec<&str> = last.split(' ').collect();
        let mut new = before.to_vec();
        if words.contains(&port.to_string().as_str()) {
            let port = port.to_string();
            new.push(words.iter().map(|w| if *w == port { next.as_str() } else { w }).collect::<Vec<_>>().join(" "));
        } else if ["flask", "uvicorn"].contains(&program(last)) {
            new.push(format!("{last} --port {next}"));
        } else if os == Os::Unix {
            let bare = last.strip_prefix("PORT=").and_then(|l| l.split_once(' ')).map_or(last.as_str(), |(_, rest)| rest);
            new.push(format!("PORT={next} {bare}"));
        } else {
            // Quoted, or cmd.exe makes the space before && part of the value.
            new.retain(|s| !s.starts_with("set \"PORT="));
            new.extend([format!("set \"PORT={next}\""), last.clone()]);
        }
        return fix(&format!("Port {port} is in use there; trying {next}"), with_steps(argv, &new, os));
    }

    // Python: a package that would not build, most often for a Python newer than its wheels.
    if let Some(fix) = wheel_failure(argv, output, os) {
        return Some(fix);
    }

    // Python: a module that is not installed.
    if let Some(module) = between(output, "No module named '", "'") {
        let top = module.split('.').next().unwrap_or(module);
        let package = PYTHON_PACKAGES.iter().find(|(m, _)| *m == top).map(|(_, p)| *p).unwrap_or(top);
        let bin = os.venv_bin();
        // Subprojects' requirements (gateway/requirements.txt) often hold what is missing.
        let script = Os::shell_script(argv).unwrap_or_default();
        let subs: String = sub_requirements(project).iter().filter(|r| !script.contains(r.as_str())).map(|r| format!("-r {r} ")).collect();
        let install = format!("{bin}pip install -q {subs}{package}");
        let reason = format!("Installing the missing Python package {package} into the workspace");
        let mut steps = steps(argv, os);
        let last = steps.len() - 1;
        // A command that already sets up the virtualenv keeps its Python: install just before the run.
        if !script.contains("-m venv .venv") {
            steps[last] = in_venv(&steps[last], os);
            steps.insert(last, python_setup(project, "", &[], os).unwrap_or_else(|| format!("{} -m venv .venv", os.python())));
        }
        steps.insert(steps.len() - 1, install);
        return fix(&reason, with_steps(argv, &steps, os));
    }

    // npm runs scripts with `npm run`; only a few have a command of their own.
    if let Some(name) = between(output, "Unknown command: \"", "\"").filter(|n| NOT_NPM_COMMANDS.contains(n)) {
        let wrong = format!("npm {name}");
        if let Some(argv) = changed(&|s| s.strip_prefix(&wrong).filter(|r| r.is_empty() || r.starts_with(' ')).map(|rest| format!("npm run {name}{rest}"))) {
            return fix(&format!("npm runs that script with npm run {name}"), argv);
        }
    }

    // A package manager the device does not have. npx brings it into the workspace, where
    // the project's own scripts find it too. On Windows a sandboxed job cannot start the
    // batch file npx makes, so npm, which every Node install has, takes over.
    for pm in ["pnpm", "yarn", "bun"] {
        let missing = [format!("{pm}: command not found"), format!("{pm}: not found"), format!("'{pm}' is not recognized")].iter().any(|m| has(m));
        // pnpm 12 locks its store in the Mac's shared /tmp, which a job may not write;
        // the version before it does not.
        let locked = pm == "pnpm" && has("ERR_PNPM_STORE_DIR_OPEN_OPERATION_LOCK");
        let missing = missing || locked;
        if !missing || argv.first().is_some_and(|a| a == "npx") {
            continue;
        }
        let lines = steps(argv, os);
        if os == Os::Unix {
            let root = project.join(lines.iter().find(|s| program(s) == pm).map(|s| step_folder(s)).unwrap_or_default());
            let named = package_json(&root).get("packageManager").and_then(|v| v.as_str()).unwrap_or_default().split('+').next().unwrap_or_default().to_string();
            let spec = Some(named).filter(|n| n.starts_with(&format!("{pm}@"))).unwrap_or_else(|| if locked { "pnpm@11".into() } else { pm.to_string() });
            let argv = ["npx", "--yes", "-p", &spec, "-c", &lines.join(" && ")].map(String::from).to_vec();
            let why = if locked { "The pnpm there cannot run in a job" } else { "It is not installed there" };
            return fix(&format!("{why}; bringing {spec} along"), argv);
        }
        let flag = node_folder_flag(pm);
        let to_npm = |s: &str| (program(s) == pm).then(|| if installs(s) {
            let dir = step_folder(s);
            if dir.is_empty() { "npm install".to_string() } else { format!("npm --prefix {dir} install") }
        } else {
            s.replacen(pm, "npm", 1).replacen(flag, "--prefix", 1)
        });
        return fix(&format!("{pm} is not installed there; using npm"), changed(&to_npm)?);
    }

    // A lockfile that does not match package.json: install what package.json says.
    if has("EUSAGE") || has("npm ci` can only install") {
        if let Some(argv) = changed(&|s| (program(s) == "npm" && installs(s)).then(|| s.replacen(" ci", " install", 1))) {
            return fix("package-lock.json does not match package.json; installing from package.json", argv);
        }
    }
    if ["ERR_PNPM_OUTDATED_LOCKFILE", "ERR_PNPM_LOCKFILE", "ERR_PNPM_NO_LOCKFILE", "lockfile needs to be updated", "lockfile would have been modified"].iter().any(|m| has(m)) {
        if let Some(argv) = changed(&|s| match program(s) {
            "pnpm" => Some(s.replace("--frozen-lockfile", "--no-frozen-lockfile")).filter(|_| !s.contains("--no-frozen")),
            _ => Some(s.replace(" --frozen-lockfile", "")),
        }) {
            return fix("The lockfile does not match package.json; installing from package.json", argv);
        }
    }
    // Packages that disagree on the version of one they share.
    if has("ERESOLVE") {
        if let Some(argv) = changed(&|s| (program(s) == "npm" && installs(s) && !s.contains("--legacy-peer-deps")).then(|| format!("{s} --legacy-peer-deps"))) {
            return fix("Packages ask for versions that conflict; installing the way older npm did", argv);
        }
    }

    let lines = steps(argv, os);
    let (last, _) = lines.split_last()?;
    let dir = step_folder(last);
    let root = project.join(&dir);
    let (pm, install) = node_package_manager(&root)?;
    let flag = if dir.is_empty() { String::new() } else { format!("{} {} ", node_folder_flag(pm), quote(&dir, os)) };
    let before = |at: usize, step: String| {
        let mut new = lines.clone();
        new.insert(at, step);
        with_steps(argv, &new, os)
    };
    // Build output that is not there: build, then run again.
    let missing_build = has("Could not find a production build") || BUILD_DIRS.iter().any(|dir| {
        output.lines().any(|l| {
            (l.contains("Cannot find module") || l.contains("ENOENT") || l.contains("does not exist"))
                && (l.contains(&format!("/{dir}/")) || l.contains(&format!("\\{dir}\\")) || l.contains(&format!("\"{dir}\"")))
        })
    });
    if missing_build && script(&root, "build").is_some() && !lines.iter().any(|s| s.split_whitespace().any(|w| w == "build")) {
        return fix("Building first; the build output was missing", before(lines.len() - 1, format!("{pm} {flag}run build")));
    }
    // A package or tool that is not installed.
    let missing_package = ["Cannot find module '", "Cannot find package '", "ERR_MODULE_NOT_FOUND", "command not found", ": not found", "is not recognized as an internal or external command"]
        .iter().any(|m| has(m));
    if missing_package && !lines.iter().any(|s| installs(s)) {
        return fix("Installing dependencies; a package was missing", before(0, format!("{pm} {flag}{install}")));
    }
    None
}

/// Says which language's tools the other computer lacks, when that is why a run failed.
pub fn missing_tool(output: &str) -> Option<String> {
    // A borrowed Windows PC says for itself why it has no Node (`uses_node` in bc-agent).
    if output.contains("Sidle: Node.js is not installed") {
        return Some("Node.js is not installed on the other computer. Install it there from nodejs.org, then run again; Sidle need not be restarted.".into());
    }
    if output.contains("Sidle: Node.js") || output.contains("could not be downloaded to this computer") {
        return None;
    }
    let unknown = |tool: &str| [format!("'{tool}' is not recognized"), format!("{tool}: command not found"), format!("{tool}: not found")].iter().any(|m| output.contains(m));
    let (name, site) = [
        (&["npm", "npx", "node"][..], "Node.js", "nodejs.org"),
        (&["python", "python3", "py"], "Python", "python.org"),
        (&["cargo", "rustc"], "Rust", "rustup.rs"),
        (&["go"], "Go", "go.dev"),
    ].into_iter().find(|(tools, ..)| tools.iter().any(|t| unknown(t))).map(|(_, name, site)| (name, site))?;
    // A Windows PC fetches a language it lacks, or says why not; one that does neither runs
    // a Sidle from before it could.
    if output.contains("is not recognized") {
        return Some(format!("{name} is missing there, and the Sidle on that computer is too old to fetch it. Open Sidle there, press Check for updates, and run again."));
    }
    Some(format!("{name} was not found on the other computer. Install it there from {site} and run again."))
}

/// The command as shell steps, without the shell around it.
fn steps(argv: &[String], os: Os) -> Vec<String> {
    match Os::shell_script(argv) {
        Some(script) => script.split(" && ").map(str::to_string).collect(),
        None => vec![argv.iter().map(|a| quote(a, os)).collect::<Vec<_>>().join(" ")],
    }
}

/// The steps as one command again, inside npx when `argv` was.
fn with_steps(argv: &[String], steps: &[String], os: Os) -> Vec<String> {
    let script = steps.join(" && ");
    match argv.first() {
        Some(npx) if npx == "npx" && Os::shell_script(argv).is_some() => {
            let mut argv = argv.to_vec();
            argv.pop();
            argv.push(script);
            argv
        }
        _ => os.shell(&script),
    }
}

/// The program a shell step starts, past variables set for it (`PORT=3000 npm start`).
fn program(step: &str) -> &str {
    let is_variable = |w: &str| w.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    let first = step.split_whitespace().find(|w| !is_variable(w)).unwrap_or_default();
    first.rsplit(['/', '\\']).next().unwrap_or(first)
}

/// True for a step that installs packages itself: `npm ci`, `pnpm --dir web install`,
/// `.venv/bin/pip install`, `python -m pip install`.
fn installs(step: &str) -> bool {
    let words: Vec<&str> = step.split_whitespace().collect();
    let has = |w: &str| words.contains(&w);
    if PACKAGE_MANAGERS.contains(&program(step)) {
        return !has("run") && ["install", "i", "ci", "add"].iter().any(|w| has(w));
    }
    has("install") && words.iter().any(|w| w.trim_matches('"').rsplit(['/', '\\']).next().is_some_and(|p| p == "pip" || p == "pip3" || p == "uv"))
}

/// The folder of the project a step works in: what `--prefix`, `--dir`, `--cwd` or
/// `--app-dir` names, or where its Python file is.
fn step_folder(step: &str) -> String {
    let words: Vec<&str> = step.split_whitespace().map(|w| w.trim_matches(['"', '\''])).collect();
    if let Some(i) = words.iter().position(|w| ["--prefix", "--dir", "--cwd", "--app-dir", "-C"].contains(w)) {
        return words.get(i + 1).unwrap_or(&"").to_string();
    }
    words.iter().find(|w| w.ends_with(".py")).and_then(|w| w.rsplit_once('/')).map(|(d, _)| d.to_string()).unwrap_or_default()
}

/// Whether a package.json names any package, or a lockfile pins some.
fn has_packages(root: &Path) -> bool {
    let package = package_json(root);
    ["dependencies", "devDependencies", "optionalDependencies", "workspaces"].iter().any(|k| match package.get(k) {
        Some(serde_json::Value::Object(o)) => !o.is_empty(),
        Some(serde_json::Value::Array(a)) => !a.is_empty(),
        _ => false,
    })
}

fn script(root: &Path, name: &str) -> Option<String> {
    package_json(root).get("scripts")?.get(name)?.as_str().map(str::to_string)
}

/// Whether a step needs build output that is not sent: it names a build folder or serves a
/// build, itself or in the package.json script it runs.
fn needs_build(root: &Path, step: &str) -> bool {
    let run = step.split_whitespace().filter(|_| PACKAGE_MANAGERS.contains(&program(step))).find_map(|w| script(root, w));
    let line = run.as_deref().unwrap_or(step);
    let sent = crate::pack::sent_names(root);
    SERVES_A_BUILD.iter().any(|s| line.contains(s))
        || BUILD_DIRS.iter().any(|dir| {
            let named = line.split_whitespace().any(|w| w == *dir || w.trim_start_matches("./").starts_with(&format!("{dir}/")));
            named && !line.contains("build ") && !sent.iter().any(|n| n == dir)
        })
}

/// The port a server could not have, from what Node, Flask and uvicorn say, or from the
/// command itself: Python only says the address is in use.
fn port_in_use(output: &str, step: &str) -> Option<u16> {
    let taken = |l: &&str| ["address already in use", "Address already in use"].iter().any(|m| l.contains(m)) || (l.contains("Port ") && l.contains(" is in use"));
    let mut lines = output.lines().filter(taken).peekable();
    lines.peek()?;
    let port = |text: &str| text.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse::<u16>().ok()).rfind(|p| (1024..u16::MAX).contains(p));
    lines.find_map(port).or_else(|| port(step))
}

/// `requirements.txt` files one or two folders down (`gateway/`, `services/x/`), as
/// relative paths with `/`, which pip reads on every system. Paths that would need
/// quoting are left out.
fn sub_requirements(project: &Path) -> Vec<String> {
    let skip = |n: &str| n.starts_with('.') || ["venv", "node_modules", "__pycache__"].contains(&n);
    let dirs = |dir: &Path| -> Vec<(String, std::path::PathBuf)> {
        let mut found: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .filter(|(n, _)| !skip(n))
            .collect();
        found.sort();
        found
    };
    let mut out = Vec::new();
    for (name, path) in dirs(project) {
        let mut rels = vec![(name.clone(), path.clone())];
        rels.extend(dirs(&path).into_iter().map(|(n, p)| (format!("{name}/{n}"), p)));
        for (rel, p) in rels {
            if p.join("requirements.txt").is_file() && rel.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)) {
                out.push(format!("{rel}/requirements.txt"));
            }
        }
    }
    out
}

/// The oldest Python a retry falls back to.
const OLDEST_PYTHON: u32 = 9;
/// Printed by a retry that found no older Python, followed by the package that failed.
const NO_OLDER_PYTHON: &str = "sidle: no older Python on this device for ";
/// The requirements a retry installs without the package that failed to build.
const RELAXED: &str = ".bc-requirements.txt";

/// A package failed to build its wheel. First retry the virtualenv on each older Python
/// the device has, newest first, below the one that failed; when none is left, install
/// that package's newest release instead of the pinned one, which may have a wheel.
// shortcut: Unix shells only, add the same steps with `py -3.N` once Windows needs them.
fn wheel_failure(argv: &[String], output: &str, os: Os) -> Option<Fix> {
    if os != Os::Unix {
        return None;
    }
    let script = Os::shell_script(argv)?;
    let mut steps: Vec<String> = script.split(" && ").map(str::to_string).collect();
    let venv = steps.iter().position(|s| s.ends_with("-m venv .venv"))?;
    // Package names go into the shell command, so only plain ones are used.
    let plain = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));

    if let Some(package) = between(output, "Failed building wheel for ", "\n").map(str::trim).filter(plain) {
        let minor = python_minor(output).filter(|m| *m > OLDEST_PYTHON)?;
        let older: Vec<String> = (OLDEST_PYTHON..minor).rev().map(|v| v.to_string()).collect();
        steps[venv] = format!(
            // No " && " inside: the script is split on it.
            "PY=$(for v in {}; do if command -v python3.$v; then break; fi; done); [ -n \"$PY\" ] || {{ echo \"{NO_OLDER_PYTHON}{package}\" >&2; exit 1; }}; \"$PY\" -m venv .venv",
            older.join(" ")
        );
        return Some(Fix {
            first: vec![],
            reason: format!("{package} would not build for Python 3.{minor}; trying an older Python"),
            argv: os.shell(&steps.join(" && ")),
        });
    }

    let package = between(output, NO_OLDER_PYTHON, "\n").map(str::trim).filter(plain)?;
    if script.contains(RELAXED) {
        return None;
    }
    let pip = steps.iter().position(|s| s.contains("pip install") && s.contains(" -r "))?;
    let file = between(&steps[pip], " -r ", " ").or_else(|| steps[pip].split(" -r ").nth(1))?.to_string();
    let bin = os.venv_bin();
    steps[venv] = format!("{} -m venv .venv", os.python());
    steps[pip] = format!("grep -iv '^{package}' {file} > {RELAXED}; {}", steps[pip].replacen(&format!("-r {file}"), &format!("-r {RELAXED}"), 1));
    steps.insert(pip + 1, format!("{bin}pip install -q {package}"));
    Some(Fix {
        first: vec![],
        reason: format!("No older Python to try; installing the newest {package} instead of the pinned one"),
        argv: os.shell(&steps.join(" && ")),
    })
}

/// The Python minor version a failed build ran on: 15 for `cpython-315` or `python3.15`.
fn python_minor(output: &str) -> Option<u32> {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).map(char::from).collect::<String>().parse().ok();
    output.find("cpython-3").and_then(|i| digits(&output[i + 9..]))
        .or_else(|| output.find("python3.").and_then(|i| digits(&output[i + 8..])))
}

/// A step with Python and its tools taken from the workspace virtualenv.
fn in_venv(step: &str, os: Os) -> String {
    let name = program(step);
    let bin = match name {
        "python" | "python3" => format!("{}python", os.venv_bin()),
        p if PYTHON_TOOLS.contains(&p) => format!("{}{p}", os.venv_bin()),
        _ => return step.to_string(),
    };
    step.split(' ').map(|w| if w.rsplit(['/', '\\']).next() == Some(name) { bin.as_str() } else { w }).collect::<Vec<_>>().join(" ")
}

fn quote(arg: &str, os: Os) -> String {
    if !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@+,%".contains(c)) {
        arg.to_string()
    } else if os == Os::Windows {
        // cmd.exe has no single quotes; the program's own C runtime reads \" as a quote.
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = text.find(start)? + start.len();
    let len = text[from..].find(end)?;
    Some(&text[from..from + len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let path = dir.path().join(name);
            if name.ends_with('/') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::write(path, body).unwrap();
            }
        }
        dir
    }

    /// A package.json with a dependency, so there is something to install.
    const DEPS: &str = r#"{"dependencies":{"express":"4"}}"#;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    fn line(fix: &Fix) -> &str {
        &fix.argv[2]
    }

    #[test]
    fn fixes_fit_a_windows_pc() {
        let p = project(&[("package.json", DEPS), ("package-lock.json", "")]);
        let fix = preflight(p.path(), &argv(&["node", "-e", "console.log('hi')"]), Os::Windows).unwrap();
        assert_eq!(fix.argv, argv(&["cmd", "/d", "/c", "npm ci && node -e \"console.log('hi')\""]));
        let p = project(&[("requirements.txt", "flask"), ("app.py", "")]);
        let fix = preflight(p.path(), &argv(&["python", "app.py"]), Os::Windows).unwrap();
        assert_eq!(fix.argv[3], "python -m venv .venv && .venv\\Scripts\\pip install -q -r requirements.txt && .venv\\Scripts\\python app.py");
    }

    #[test]
    fn installs_node_modules_before_node_commands() {
        let p = project(&[("package.json", DEPS), ("package-lock.json", "")]);
        let fix = preflight(p.path(), &argv(&["node", "server.js"]), Os::Unix).unwrap();
        assert_eq!(line(&fix), "npm ci && node server.js");

        assert_eq!(fix.first, ["npm ci"], "what the window shows");
        // The node_modules here is never sent, so it says nothing about the other device.
        let installed = project(&[("package.json", DEPS), ("node_modules/", "")]);
        assert_eq!(line(&preflight(installed.path(), &argv(&["npm", "run", "dev"]), Os::Unix).unwrap()), "npm install && npm run dev");
        assert_eq!(preflight(project(&[("package.json", "{}")]).path(), &argv(&["node", "server.js"]), Os::Unix), None, "nothing to install");
        assert_eq!(preflight(p.path(), &argv(&["npm", "install"]), Os::Unix), None, "already installs");
        assert_eq!(preflight(p.path(), &argv(&["cargo", "build"]), Os::Unix), None, "not a Node command");
    }

    #[test]
    fn builds_before_a_start_that_needs_build_output() {
        let pkg = r#"{"dependencies":{"x":"1"},"scripts":{"build":"tsc","start":"node dist/index.js"}}"#;
        // This computer's own build is not sent either.
        let p = project(&[("package.json", pkg), ("pnpm-lock.yaml", ""), (".gitignore", "dist"), ("dist/", "")]);
        let fix = preflight(p.path(), &argv(&["pnpm", "start"]), Os::Unix).unwrap();
        assert_eq!(line(&fix), "pnpm install --frozen-lockfile && pnpm run build && pnpm start");
        let fix = preflight(p.path(), &argv(&["node", "dist/index.js"]), Os::Unix).unwrap();
        assert!(line(&fix).contains("pnpm run build && node dist/index.js"), "{}", line(&fix));
    }

    #[test]
    fn python_runs_from_a_workspace_venv() {
        let p = project(&[("requirements.txt", "flask"), ("app.py", "")]);
        let fix = preflight(p.path(), &argv(&["python3", "app.py", "--port", "8000"]), Os::Unix).unwrap();
        assert_eq!(
            line(&fix),
            "python3 -m venv .venv && .venv/bin/pip install -q -r requirements.txt && .venv/bin/python app.py --port 8000"
        );
        let fix = preflight(p.path(), &argv(&["pytest", "-q"]), Os::Unix).unwrap();
        assert!(line(&fix).ends_with("&& .venv/bin/pytest -q"));
        assert_eq!(preflight(project(&[("app.py", "")]).path(), &argv(&["python3", "app.py"]), Os::Unix), None);
    }

    #[test]
    fn fixes_a_missing_python_module_by_package_name() {
        let p = project(&[("app.py", "")]);
        let out = "Traceback (most recent call last):\nModuleNotFoundError: No module named 'cv2'\n";
        let fix = after_failure(p.path(), &argv(&["python3", "app.py"]), out, Os::Unix).unwrap();
        assert_eq!(line(&fix), "python3 -m venv .venv && .venv/bin/pip install -q opencv-python && .venv/bin/python app.py");
        assert!(fix.reason.contains("opencv-python"));
    }

    #[test]
    fn fixes_missing_node_packages_build_output_and_ts() {
        let pkg = r#"{"dependencies":{"x":"1"},"scripts":{"build":"vite build"}}"#;
        let p = project(&[("package.json", pkg)]);
        let fix = after_failure(p.path(), &argv(&["node", "index.js"]), "Error: Cannot find module 'express'", Os::Unix).unwrap();
        assert_eq!(line(&fix), "npm install && node index.js");

        let out = "Error: Cannot find module '/work/project/dist/server.js'";
        let fix = after_failure(p.path(), &argv(&["node", "dist/server.js"]), out, Os::Unix).unwrap();
        assert_eq!(line(&fix), "npm run build && node dist/server.js");

        let out = "TypeError [ERR_UNKNOWN_FILE_EXTENSION]: Unknown file extension \".ts\"";
        let fix = after_failure(p.path(), &argv(&["node", "main.ts", "--fast"]), out, Os::Unix).unwrap();
        assert_eq!(fix.argv, argv(&["npx", "--yes", "tsx", "main.ts", "--fast"]));

        assert_eq!(after_failure(p.path(), &argv(&["node", "x.js"]), "SyntaxError: oops", Os::Unix), None);
    }

    #[test]
    fn a_failed_wheel_tries_older_pythons_then_the_newest_package() {
        let p = project(&[("requirements.txt", "psycopg2-binary==2.9.9\nflask")]);
        let cmd = argv(&["sh", "-c", "python3 -m venv .venv && .venv/bin/pip install -q -r requirements.txt pytest && .venv/bin/python -m pytest"]);
        let out = "creating build/lib.macosx-27.0-arm64-cpython-315/psycopg2\n  ERROR: Failed building wheel for psycopg2-binary\n";
        let fix = after_failure(p.path(), &cmd, out, Os::Unix).unwrap();
        assert!(line(&fix).starts_with("PY=$(for v in 14 13 12 11 10 9; do if command -v python3.$v; then break; fi; done);"), "{}", line(&fix));
        assert!(line(&fix).ends_with("\"$PY\" -m venv .venv && .venv/bin/pip install -q -r requirements.txt pytest && .venv/bin/python -m pytest"));

        // Python 3.12 fails too: the next round starts below it.
        let out = "include/python3.12/Python.h\nFailed building wheel for psycopg2-binary\n";
        let again = after_failure(p.path(), &fix.argv, out, Os::Unix).unwrap();
        assert!(line(&again).starts_with("PY=$(for v in 11 10 9;"), "{}", line(&again));

        // No older Python left: the newest release of the package instead of the pin.
        let out = "sidle: no older Python on this device for psycopg2-binary\n";
        let last = after_failure(p.path(), &again.argv, out, Os::Unix).unwrap();
        assert_eq!(
            line(&last),
            "python3 -m venv .venv && grep -iv '^psycopg2-binary' requirements.txt > .bc-requirements.txt; .venv/bin/pip install -q -r .bc-requirements.txt pytest && .venv/bin/pip install -q psycopg2-binary && .venv/bin/python -m pytest"
        );
        assert_eq!(after_failure(p.path(), &last.argv, out, Os::Unix), None, "nothing new left to try");

        // Names that are not plain package names never reach the shell.
        let out = "cpython-315\nFailed building wheel for x;rm -rf ~\n";
        assert_eq!(after_failure(p.path(), &cmd, out, Os::Unix), None);
    }

    #[test]
    fn a_missing_module_keeps_the_chosen_python_and_reads_subproject_requirements() {
        let p = project(&[("requirements-shared.txt", ""), ("gateway/", ""), ("gateway/requirements.txt", "flask-login"), ("services/", ""), ("services/geo/", ""), ("services/geo/requirements.txt", ""), ("venv/", "")]);
        let cmd = argv(&["sh", "-c", "PY=x; \"$PY\" -m venv .venv && .venv/bin/pip install -q -r requirements-shared.txt pytest && .venv/bin/python -m pytest"]);
        let fix = after_failure(p.path(), &cmd, "E   ModuleNotFoundError: No module named 'flask_login'\n", Os::Unix).unwrap();
        assert_eq!(
            line(&fix),
            "PY=x; \"$PY\" -m venv .venv && .venv/bin/pip install -q -r requirements-shared.txt pytest && .venv/bin/pip install -q -r gateway/requirements.txt -r services/geo/requirements.txt flask_login && .venv/bin/python -m pytest"
        );
    }

    #[test]
    fn quotes_arguments() {
        let p = project(&[("package.json", DEPS)]);
        let fix = preflight(p.path(), &argv(&["node", "-e", "console.log('hi there')"]), Os::Unix).unwrap();
        assert_eq!(line(&fix), "npm install && node -e 'console.log('\\''hi there'\\'')'");
    }

    #[test]
    fn a_server_that_serves_a_build_gets_one() {
        let pkg = r#"{"dependencies":{"next":"16"},"scripts":{"dev":"next dev","build":"next build","start":"next start"}}"#;
        let p = project(&[("package.json", pkg), ("package-lock.json", "")]);
        let run = |words: &[&str], os| line(&preflight(p.path(), &argv(words), os).unwrap()).to_string();
        assert_eq!(run(&["npm", "run", "start"], Os::Unix), "npm ci && npm run build && npm run start");
        assert_eq!(run(&["npm", "run", "dev"], Os::Unix), "npm ci && npm run dev");
        assert_eq!(run(&["npm", "run", "build"], Os::Unix), "npm ci && npm run build");
        // Installing by hand leaves only the build to add.
        assert_eq!(run(&["sh", "-c", "npm ci && npm run start"], Os::Unix), "npm ci && npm run build && npm run start");
        assert_eq!(preflight(p.path(), &argv(&["sh", "-c", "npm ci && npm run build && npm run start"]), Os::Unix), None);
        assert_eq!(preflight(p.path(), &argv(&["npm", "run", "start"]), Os::Windows).unwrap().argv[3], "npm ci && npm run build && npm run start");
    }

    #[test]
    fn an_app_in_a_folder_is_installed_there() {
        let p = project(&[("web/", ""), ("web/package.json", DEPS), ("web/pnpm-lock.yaml", ""), ("api/", ""), ("api/requirements.txt", "flask"), ("requirements.txt", "")]);
        let fix = preflight(p.path(), &argv(&["pnpm", "--dir", "web", "run", "dev"]), Os::Unix).unwrap();
        assert_eq!(line(&fix), "pnpm --dir web install --frozen-lockfile && pnpm --dir web run dev");
        let fix = preflight(p.path(), &argv(&["python", "api/app.py"]), Os::Unix).unwrap();
        assert_eq!(line(&fix), "python3 -m venv .venv && .venv/bin/pip install -q -r api/requirements.txt && .venv/bin/python api/app.py");
        assert_eq!(fix.first, ["pip install -r api/requirements.txt"]);
    }

    #[test]
    fn python_is_called_what_the_device_calls_it_and_gets_its_tools() {
        assert_eq!(for_device(&argv(&["python", "a.py"]), Os::Unix), ["python3", "a.py"]);
        assert_eq!(for_device(&argv(&["python3", "a.py"]), Os::Windows), ["python", "a.py"]);
        assert_eq!(for_device(&argv(&["sh", "-c", "echo hi && python a.py"]), Os::Unix)[2], "echo hi && python3 a.py");
        let p = project(&[("test_a.py", "")]);
        let fix = preflight(p.path(), &argv(&["python", "-m", "pytest"]), Os::Unix).unwrap();
        assert_eq!(line(&fix), "python3 -m venv .venv && .venv/bin/pip install -q pytest && .venv/bin/python -m pytest");
        assert_eq!(fix.first, ["pip install pytest"]);
    }

    #[test]
    fn a_missing_package_manager_is_brought_along() {
        let p = project(&[("package.json", r#"{"packageManager":"pnpm@11.7.0+sha512.abc","dependencies":{"x":"1"}}"#), ("pnpm-lock.yaml", "")]);
        let cmd = argv(&["sh", "-c", "pnpm install --frozen-lockfile && pnpm run build"]);
        let fix = after_failure(p.path(), &cmd, "sh: pnpm: command not found\n", Os::Unix).unwrap();
        assert_eq!(fix.argv, argv(&["npx", "--yes", "-p", "pnpm@11.7.0", "-c", "pnpm install --frozen-lockfile && pnpm run build"]));
        let locked = after_failure(p.path(), &cmd, "Error: ERR_PNPM_STORE_DIR_OPEN_OPERATION_LOCK\n", Os::Unix).unwrap();
        assert_eq!(locked.argv, fix.argv);
        // Later fixes keep it.
        let again = after_failure(p.path(), &fix.argv, " ERR_PNPM_OUTDATED_LOCKFILE  Cannot install", Os::Unix).unwrap();
        assert_eq!(again.argv, argv(&["npx", "--yes", "-p", "pnpm@11.7.0", "-c", "pnpm install --no-frozen-lockfile && pnpm run build"]));
        let cmd = argv(&["cmd", "/d", "/c", "pnpm --dir web install --frozen-lockfile && pnpm --dir web run build"]);
        let fix = after_failure(p.path(), &cmd, "'pnpm' is not recognized as an internal or external command,", Os::Windows).unwrap();
        assert_eq!(fix.argv[3], "npm --prefix web install && npm --prefix web run build");
    }

    #[test]
    fn a_missing_language_is_named() {
        let said = missing_tool("'npm' is not recognized as an internal or external command,").unwrap();
        assert!(said.contains("too old"), "{said}");
        let said = missing_tool("Sidle: Node.js is not installed on this computer.\r\n'npm' is not recognized as an internal").unwrap();
        assert!(said.contains("nodejs.org"), "{said}");
        assert_eq!(missing_tool("Sidle: Node.js at C:\\n could not be prepared for jobs: x.\n'npm' is not recognized"), None, "said already");
        assert!(missing_tool("sh: npm: command not found").unwrap().contains("nodejs.org"));
        assert!(missing_tool("sh: python3: command not found").unwrap().contains("Python"));
        assert_eq!(missing_tool("'vite' is not recognized as an internal or external command,"), None, "a package, not a language");
    }

    #[test]
    fn conflicts_are_settled() {
        let p = project(&[("package.json", DEPS), ("package-lock.json", "")]);
        let cmd = argv(&["sh", "-c", "npm ci && npm run build"]);
        let fixed = |cmd: &[String], out: &str| line(&after_failure(p.path(), cmd, out, Os::Unix).unwrap()).to_string();
        assert_eq!(fixed(&cmd, "npm error code EUSAGE\n"), "npm install && npm run build");
        let clash = argv(&["sh", "-c", &fixed(&cmd, "npm error code ERESOLVE\n")]);
        assert_eq!(clash[2], "npm ci --legacy-peer-deps && npm run build");
        assert_eq!(after_failure(p.path(), &clash, "npm error code ERESOLVE\n", Os::Unix), None, "nothing new left to try");
        assert_eq!(fixed(&argv(&["npm", "build"]), "Unknown command: \"build\"\n"), "npm run build");

        let busy = "Error: listen EADDRINUSE: address already in use :::3000\n    at Server";
        let next = fixed(&argv(&["sh", "-c", "npm ci && npm run start"]), busy);
        assert_eq!(next, "npm ci && PORT=3001 npm run start");
        assert_eq!(fixed(&argv(&["sh", "-c", &next]), &busy.replace("3000", "3001")), "npm ci && PORT=3002 npm run start");
        // Python's servers take the port in the command, Flask and uvicorn as an option.
        let taken = "OSError: [Errno 48] Address already in use\n";
        assert_eq!(fixed(&argv(&["python3", "-m", "http.server", "8000", "-b", "127.0.0.1"]), taken), "python3 -m http.server 8001 -b 127.0.0.1");
        let flask = fixed(&argv(&["flask", "--app", "app.py", "run"]), "Address already in use\nPort 5000 is in use by another program.");
        assert_eq!(flask, "flask --app app.py run --port 5001");
        assert_eq!(fixed(&argv(&["sh", "-c", &flask]), "Port 5001 is in use by another program."), "flask --app app.py run --port 5002");
        let uvicorn = "ERROR:    [Errno 48] error while attempting to bind on address ('127.0.0.1', 8000): address already in use";
        assert_eq!(fixed(&argv(&["uvicorn", "main:app"]), uvicorn), "uvicorn main:app --port 8001");

        let win = |script: &str, out: &str| after_failure(p.path(), &argv(&["cmd", "/d", "/c", script]), out, Os::Windows).unwrap().argv[3].clone();
        let next = win("npm ci && npm run start", busy);
        assert_eq!(next, "npm ci && set \"PORT=3001\" && npm run start");
        assert_eq!(win(&next, &busy.replace("3000", "3001")), "npm ci && set \"PORT=3002\" && npm run start");
    }
}
