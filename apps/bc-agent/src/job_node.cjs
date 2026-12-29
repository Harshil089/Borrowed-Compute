// Loaded before every Node program of a Windows job (see job_node.rs).
//
// On many Windows versions an AppContainer may not ask which drive letter a file is under.
// `sidle-path.dll`, which the job's Node loads, answers that for everything in it. Should
// it not take effect, `realpath.native` fails with EPERM, or names the folder behind the
// job's drive, and Vite, Vitest and TypeScript break; then Node's own walk stands in here.
const fs = require('fs');
const path = require('path');
const refused = (e) => e.code === 'EPERM' || e.code === 'EACCES';

let closed = false;
try {
  closed = fs.realpathSync.native(__dirname).toLowerCase() !== __dirname.toLowerCase();
} catch (e) {
  closed = refused(e);
}

if (closed) {
  const walk = fs.realpathSync;
  const real = (file, options) => {
    try {
      return walk(file, options);
    } catch (e) {
      if (!refused(e)) throw e;
      // Before the one-time setup, the walk may not look at C:\ either.
      fs.statSync(file);
      return path.resolve(String(file));
    }
  };
  fs.realpathSync.native = real;
  fs.realpath.native = (file, options, done = options) => {
    let found;
    try {
      found = real(file, typeof options === 'function' ? undefined : options);
    } catch (e) {
      return process.nextTick(done, e);
    }
    process.nextTick(done, null, found);
  };
  fs.promises.realpath = async (file, options) => real(file, options);

  // Turbopack is native code that asks Windows the same question, out of reach from here.
  const [, script = '', command = 'dev'] = process.argv;
  if (/[\\/]next[\\/]dist[\\/]bin[\\/]next$/.test(script) && /^(dev|build|-.*)$/.test(command)) {
    const rest = process.argv.slice(2).filter((a) => !/^--turbo(pack)?$/.test(a));
    // Next before 16 has no such switch and uses webpack unless told otherwise.
    const asks = !rest.includes('--webpack') && fs.readFileSync(script, 'utf8').includes("'--webpack'");
    process.argv.splice(2, Infinity, ...rest, ...(asks ? ['--webpack'] : []));
    console.error('Sidle: Turbopack cannot run in the job sandbox on this version of Windows, so Next.js uses webpack.');
  }
}

// `stdio: 'ignore'` opens NUL, which those versions close to an AppContainer as well, so the
// program does not start. An empty file and a scratch file in the job's temporary folder,
// deleted with the job, stand in for it.
let quiet = false;
try {
  fs.closeSync(fs.openSync('\\\\.\\NUL', 'r+'));
} catch (e) {
  quiet = refused(e);
}

if (quiet) {
  const programs = require('child_process');
  const name = path.join(require('os').tmpdir(), `ignored-${process.pid}-${require('worker_threads').threadId}`);
  let files;
  const instead = (stdio) => {
    const each = stdio === 'ignore' ? [stdio, stdio, stdio] : stdio;
    if (!Array.isArray(each) || !each.slice(0, 3).includes('ignore')) return stdio;
    files ??= { out: fs.openSync(`${name}-out`, 'a'), in: fs.openSync(`${name}-in`, 'a+') };
    return each.map((s, i) => (s === 'ignore' && i < 3 ? (i ? files.out : files.in) : s));
  };
  const changed = (options) => (options?.stdio ? { ...options, stdio: instead(options.stdio) } : options);
  // spawn, fork, exec and execFile all come through here.
  const { spawn } = programs.ChildProcess.prototype;
  programs.ChildProcess.prototype.spawn = function (options) {
    return spawn.call(this, changed(options));
  };
  for (const f of ['spawnSync', 'execSync', 'execFileSync']) {
    const run = programs[f];
    programs[f] = (...args) => run(...args.map((a) => (Array.isArray(a) ? a : changed(a))));
  }
}

if (closed || quiet) require('module').syncBuiltinESMExports();
