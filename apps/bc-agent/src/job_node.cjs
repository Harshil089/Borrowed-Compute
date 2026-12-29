// Loaded before every Node program of a Windows job (see job_node.rs).
//
// On many Windows versions an AppContainer may not ask which drive letter a file is under,
// so `realpath.native` fails with EPERM for every file, and Vite, Vitest and TypeScript
// with it. Node's own walk needs no such question. Where Windows answers, nothing changes.
const fs = require('fs');
const path = require('path');
const refused = (e) => e.code === 'EPERM' || e.code === 'EACCES';

let closed = false;
try {
  fs.realpathSync.native(__dirname);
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
  require('module').syncBuiltinESMExports();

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
