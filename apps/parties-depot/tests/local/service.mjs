// Runs Depot in the local runtime of Cloudflare, for the tests beside it.
//
//   node tests/local/service.mjs <directory of the storage>
//
// Its environment holds RELEASE_KEY. It stands in for GitHub and for
// Cloudflare Access: it makes a key for each, serves both, and signs what the
// test asks for. Everything is on 127.0.0.1, and nothing outlives it.
//
// It writes one line of JSON when Depot runs, { address, issuers }, and then
// one for every line it reads: { key, header, claims } becomes { token }. It
// ends when there is no more to read. Where a tool is not installed the first
// line is { missing } instead, and it ends at once.

import { createServer } from 'node:http';
import { generateKeyPairSync, sign } from 'node:crypto';
import { createInterface } from 'node:readline';
import { missing } from '../../build.mjs';

const say = (value) => process.stdout.write(`${JSON.stringify(value)}\n`);
const tools = missing();
if (tools.length > 0) {
    say({ missing: tools });
    process.exit(0);
}

// Nothing goes out: no telemetry, no question about where this computer is, no
// log outside the storage of the tests.
process.env.WRANGLER_SEND_METRICS = 'false';
process.env.CLOUDFLARE_CF_FETCH_ENABLED = 'false';
process.env.WRANGLER_WRITE_LOGS = 'false';
const { unstable_startWorker: startWorker } = await import('wrangler');

const HERE = '127.0.0.1';
// What the runtime prints is not for the test to read.
console.log = console.info = console.error;

const keys = {};
for (const name of ['github', 'access', 'stranger']) {
    keys[name] = generateKeyPairSync('rsa', { modulusLength: 2048 });
}

function listOf(name) {
    const jwk = keys[name].publicKey.export({ format: 'jwk' });
    return JSON.stringify({ keys: [{ ...jwk, kid: name, alg: 'RS256', use: 'sig' }] });
}

async function listen(answer) {
    const server = createServer(answer);
    await new Promise((done) => server.listen(0, HERE, done));
    return { server, address: `http://${HERE}:${server.address().port}` };
}

const issuers = await listen((request, response) => {
    const name = { '/.well-known/jwks': 'github', '/cdn-cgi/access/certs': 'access' }[request.url];
    response.writeHead(name ? 200 : 404, { 'Content-Type': 'application/json' });
    response.end(name ? listOf(name) : '');
});

// A port nobody has: Depot has to know its address before it runs.
const { server: probe, address } = await listen();
const port = probe.address().port;
await new Promise((done) => probe.close(done));

const variables = {
    ADDRESS: address,
    RELEASE_KEY: process.env.RELEASE_KEY ?? '',
    GITHUB_ISSUER: issuers.address,
    GITHUB_REPOSITORY: 'octo/parties',
    GITHUB_REPOSITORY_ID: '74',
    GITHUB_WORKFLOW: '.github/workflows/release.yml',
    GITHUB_BRANCHES: 'main',
    ACCESS_TEAM: issuers.address,
    ACCESS_AUDIENCE: 'depot',
};
const worker = await startWorker({
    config: 'wrangler.toml',
    bindings: Object.fromEntries(
        Object.entries(variables).map(([name, value]) => [name, { type: 'plain_text', value }]),
    ),
    dev: {
        remote: false,
        watch: false,
        inspector: false,
        // Or the address of a request and its Origin become the ones of the
        // route in wrangler.toml.
        inferOriginFromRoutes: false,
        persist: process.argv[2],
        logLevel: 'warn',
        server: { hostname: HERE, port, secure: false },
    },
});
await worker.ready;
say({ address, issuers: issuers.address });

for await (const line of createInterface({ input: process.stdin })) {
    const { key, header, claims } = JSON.parse(line);
    const part = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
    const message = `${part(header)}.${part(claims)}`;
    const signature = sign('sha256', Buffer.from(message), keys[key].privateKey);
    say({ token: `${message}.${signature.toString('base64url')}` });
}
await worker.dispose();
issuers.server.close();
process.exit(0);
