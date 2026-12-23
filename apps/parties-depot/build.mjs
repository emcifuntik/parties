// Builds the Worker: `wrangler` runs this before it deploys or starts it.
//
// `worker-build` would download `wasm-bindgen`, `wasm-opt` and `esbuild`
// without checking what it gets. It is given the ones that come with a lock
// file instead, and `wasm-opt` is left out.

import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));

// The version of a crate in Cargo.lock: its tool has to have the same.
function versionOf(crate) {
    const lock = readFileSync(join(here, '../../Cargo.lock'), 'utf8');
    return lock.match(new RegExp(`name = "${crate}"\\r?\\nversion = "([^"]+)"`))[1];
}

function missingTool(program, crate, version) {
    const { stdout } = spawnSync(program, ['--version'], { encoding: 'utf8', windowsHide: true });
    if (stdout?.trim().split(' ').at(-1) === version) {
        return [];
    }
    const found = stdout ? `it is ${stdout.trim()}` : 'it is not on PATH';
    return [`${program} ${version} (${found}): cargo install ${crate} --version ${version} --locked`];
}

/** What has to be installed first, one line for each with the command for it. */
export function missing() {
    const wrangler = existsSync(join(here, 'node_modules/wrangler'));
    return [
        ...(wrangler ? [] : ['wrangler: npm ci --prefix apps/parties-depot']),
        ...missingTool('worker-build', 'worker-build', versionOf('worker')),
        ...missingTool('wasm-bindgen', 'wasm-bindgen-cli', versionOf('wasm-bindgen')),
    ];
}

// The program itself, as `esbuild` finds it: its script does not start on
// Windows without a shell.
function esbuild() {
    const wrangler = createRequire(join(here, 'node_modules/wrangler/package.json'));
    const beside = createRequire(wrangler.resolve('esbuild'));
    const file = process.platform === 'win32' ? 'esbuild.exe' : 'bin/esbuild';
    return beside.resolve(`@esbuild/${process.platform}-${process.arch}/${file}`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
    const tools = missing();
    if (tools.length > 0) {
        console.error(`The Worker cannot be built. Missing:\n  ${tools.join('\n  ')}`);
        process.exit(1);
    }
    // `worker-build` asks `cargo metadata` first, which writes a lock file that
    // does not fit anew: after that `--locked` finds nothing wrong.
    const metadata = ['metadata', '--locked', '--format-version', '1'];
    const locked = spawnSync('cargo', metadata, { cwd: here, stdio: ['ignore', 'ignore', 'inherit'] });
    if (locked.status !== 0) {
        console.error('The Worker is built with what Cargo.lock says, and that could not be read.');
        process.exit(1);
    }
    const env = { ...process.env, WASM_BINDGEN_BIN: 'wasm-bindgen', ESBUILD_BIN: esbuild() };
    // What comes after the two hyphens goes to `cargo build`.
    const options = ['--release', '--no-opt', '--', '--locked'];
    const done = spawnSync('worker-build', options, { cwd: here, env, stdio: 'inherit' });
    process.exit(done.status ?? 1);
}
