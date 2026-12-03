// Run the built Guion browser VM in real browser engines. For each of WebKit and Chromium this
// serves the module and an artifact from a throwaway server on 127.0.0.1, instantiates the module
// in a page with `WebAssembly.instantiateStreaming` and an empty import object, and checks the
// ABI from inside the page. This is a browser run; the Node smoke in evaluation/completion is not.
//
//   node smoke.mjs ARTIFACT.gub VM.wasm HOST-CALL.gub
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { chromium, webkit } from 'playwright';

const [artifactPath, vmPath, hostCallPath] = process.argv.slice(2);
if (!artifactPath || !vmPath || !hostCallPath) {
  console.error('usage: node smoke.mjs ARTIFACT.gub VM.wasm HOST-CALL.gub');
  process.exit(2);
}

const files = {
  '/': { type: 'text/html; charset=utf-8', body: Buffer.from('<!DOCTYPE html><title>Guion browser-engine smoke</title>') },
  '/guion_vm_wasm.wasm': { type: 'application/wasm', body: await readFile(vmPath) },
  '/artifact.gub': { type: 'application/octet-stream', body: await readFile(artifactPath) },
  '/host-call.gub': { type: 'application/octet-stream', body: await readFile(hostCallPath) },
  '/loader.mjs': { type: 'text/javascript; charset=utf-8', body: await readFile(new URL('../../site/src/playground/loader.mjs', import.meta.url)) },
};

const server = createServer((request, response) => {
  const file = files[new URL(request.url, 'http://127.0.0.1').pathname];
  if (!file) {
    response.writeHead(404).end();
    return;
  }
  response.writeHead(200, { 'content-type': file.type, 'content-length': file.body.length });
  response.end(file.body);
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const origin = `http://127.0.0.1:${server.address().port}`;

// Runs inside the page. Returns one row per assertion.
async function inPage() {
  const rows = [];
  const check = (name, pass, detail = '') => rows.push({ name, pass: Boolean(pass), detail: String(detail) });
  const { module, instance } = await WebAssembly.instantiateStreaming(fetch('/guion_vm_wasm.wasm'), {});
  const vm = instance.exports;
  const artifact = new Uint8Array(await (await fetch('/artifact.gub')).arrayBuffer());
  const encoder = new TextEncoder();
  const decoder = new TextDecoder('utf-8', { fatal: true });

  const imports = WebAssembly.Module.imports(module).length;
  check('a. module has no imports', imports === 0, `${imports} imports`);
  const major = vm.guion_wasm_abi_version() >>> 16;
  check('b. ABI major version is 1', major === 1, `0x${vm.guion_wasm_abi_version().toString(16)}`);

  const place = (bytes) => {
    const pointer = vm.allocate_input(bytes.length);
    if (pointer) new Uint8Array(vm.memory.buffer, pointer, bytes.length).set(bytes);
    return pointer;
  };
  const response = () => JSON.parse(decoder.decode(new Uint8Array(vm.memory.buffer, vm.result_response_ptr(), vm.result_response_len()).slice()));
  const run = (request) => {
    const requestBytes = encoder.encode(JSON.stringify(request));
    const artifactPointer = place(artifact);
    const requestPointer = place(requestBytes);
    if (!artifactPointer || !requestPointer) return { ok: false, code: 'ALLOCATION_REFUSED', message: `request ${requestBytes.length} bytes` };
    try {
      const status = vm.execute_artifact_v1(artifactPointer, artifact.length, requestPointer, requestBytes.length);
      const result = response();
      if (status !== (result.ok ? 0 : 1)) return { ok: false, code: 'STATUS_MISMATCH', message: String(status) };
      return result;
    } finally {
      vm.release_input(artifactPointer, artifact.length);
      vm.release_input(requestPointer, requestBytes.length);
    }
  };
  const greet = (name, limits) => ({
    abi: { major: 1, minor: 0 }, entry: 'greet', arguments: [{ type: 'Text', value: name }], capabilities: [],
    limits: { steps: 1000, outputBytes: 1024, ...limits },
  });

  const typed = run(greet('Ada', {}));
  check('c. typed greet returns the expected Text', typed.ok && typed.value?.type === 'Text' && typed.value.value === 'Hello, Ada', JSON.stringify(typed.value ?? typed.code));

  const capability = run({ ...greet('Ada', {}), capabilities: ['x'] });
  check('d. capabilities ["x"] is E_CAPABILITY_UNSUPPORTED', capability.code === 'E_CAPABILITY_UNSUPPORTED', capability.code);

  const requestBytes = encoder.encode(JSON.stringify(greet('Ada', {})));
  const artifactPointer = place(artifact);
  const requestPointer = place(requestBytes);
  vm.execute_artifact_v1(artifactPointer, artifact.length, requestPointer + 1, requestBytes.length);
  const pointer = response();
  vm.release_input(artifactPointer, artifact.length);
  vm.release_input(requestPointer, requestBytes.length);
  check('e. a mismatched pointer is E_ABI_POINTER', pointer.code === 'E_ABI_POINTER', pointer.code);

  const big = 'x'.repeat(200 * 1000);
  const refused = run(greet(big, {}));
  check('f1. a 200 KB Text is E_ABI_LIMIT without allowRaisedSizes', refused.code === 'E_ABI_LIMIT', `${refused.code}: ${refused.message}`);
  const raised = run(greet(big, { allowRaisedSizes: true }));
  check('f2. a 200 KB Text round-trips with allowRaisedSizes', raised.ok && raised.value?.value === `Hello, ${big}`, raised.ok ? `${raised.value.value.length} chars back` : `${raised.code}: ${raised.message}`);

  // ABI 1.1: the site loader's runWithHost drives a program that calls two host functions, one
  // answered after an awaited timer. The run pauses in the VM and resumes with each answer.
  const { loadModules, runWithHost } = await import('/loader.mjs');
  const hostArtifact = new Uint8Array(await (await fetch('/host-call.gub')).arrayBuffer());
  const modules = await loadModules(null, await (await fetch('/guion_vm_wasm.wasm')).arrayBuffer());
  check('g1. the module reports ABI 1.1', vm.guion_wasm_abi_version() === 0x0001_0001, `0x${vm.guion_wasm_abi_version().toString(16)}`);
  const seen = [];
  const hostFunctions = {
    'app:fetch_title': async (id) => {
      seen.push(`fetch_title(${id.value})`);
      await new Promise((resolve) => setTimeout(resolve, 25));
      return 'Dune';
    },
    'app:save_note': (note) => {
      seen.push(`save_note(${note.value})`);
      return { type: 'Bool', value: true };
    },
  };
  const hosted = await runWithHost(modules, hostArtifact, { steps: 1000 }, {}, hostFunctions);
  check('g2. a program calling two host functions finishes with the answers',
    hosted.ok && hosted.value === '4' && hosted.stdout === 'asking the page\ntitle: Dune\nsaved\n' && seen.join() === 'fetch_title(7),save_note(read Dune)',
    hosted.ok ? `${hosted.value}; ${seen.join(', ')}; ${hosted.steps} steps` : `${hosted.code}: ${hosted.message}`);
  const failing = await runWithHost(modules, hostArtifact, { steps: 1000 }, {}, {
    ...hostFunctions,
    'app:fetch_title': async () => { throw new Error('title service is down'); },
  });
  check('g3. a rejected host function ends the run with R_HOST_CALL_FAILED',
    !failing.ok && failing.code === 'R_HOST_CALL_FAILED' && failing.message.includes('title service is down'), `${failing.code}: ${failing.message}`);
  const denied = await runWithHost(modules, hostArtifact, { steps: 1000 }, {}, { 'app:save_note': () => true });
  check('g4. a host function the page did not list is R_HOST_CALL_DENIED', denied.code === 'R_HOST_CALL_DENIED', denied.code);
  const again = await runWithHost(modules, hostArtifact, { steps: 1000 }, {}, hostFunctions);
  check('g5. the module takes a new run after a failed one', again.ok && again.value === '4', again.ok ? again.value : again.code);
  return rows;
}

const results = [];
let failed = false;
for (const [name, engine] of [['WebKit', webkit], ['Chromium', chromium]]) {
  let browser;
  try {
    browser = await engine.launch();
    const page = await browser.newPage();
    await page.goto(origin);
    const rows = await page.evaluate(inPage);
    for (const row of rows) results.push({ engine: `${name} ${browser.version()}`, ...row });
  } catch (error) {
    results.push({ engine: name, name: 'launch and run', pass: false, detail: error.message.split('\n')[0] });
  } finally {
    await browser?.close();
  }
}
server.close();

console.log('| Engine | Assertion | Result | Detail |');
console.log('|---|---|---|---|');
for (const row of results) {
  if (!row.pass) failed = true;
  console.log(`| ${row.engine} | ${row.name} | ${row.pass ? 'pass' : 'FAIL'} | ${row.detail.replaceAll('|', '\\|')} |`);
}
for (const engine of ['WebKit', 'Chromium']) {
  if (!results.some((row) => row.engine.startsWith(engine) && row.pass)) failed = true;
}
process.exit(failed ? 1 : 0);
