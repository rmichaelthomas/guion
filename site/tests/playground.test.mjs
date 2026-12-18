import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { SITE_ROOT } from '../tools/lib/paths.mjs';
import { loadModules, compile, run, describe, LIMITS } from '../src/playground/loader.mjs';

const PLAYGROUND = path.join(SITE_ROOT, 'public', 'playground');
const SAMPLES = path.join(SITE_ROOT, 'src', 'playground', 'samples');
const modules = await loadModules(
  await readFile(path.join(PLAYGROUND, 'guion_compiler.wasm')),
  await readFile(path.join(PLAYGROUND, 'guion_vm.wasm')),
);
const samples = JSON.parse(await readFile(path.join(SAMPLES, 'samples.json'), 'utf8'));

async function execute(source, limits) {
  const compiled = compile(modules, source);
  if (!compiled.ok) return { stage: 'compile', ...compiled };
  return { stage: 'run', ...run(modules, compiled.artifact, limits) };
}

for (const sample of samples) {
  test(`sample "${sample.id}" behaves as recorded`, async () => {
    const result = await execute(await readFile(path.join(SAMPLES, `${sample.id}.gu`), 'utf8'));
    assert.equal(result.ok, sample.expect.ok, JSON.stringify(result));
    if (sample.expect.stdout !== undefined) assert.equal(result.stdout, sample.expect.stdout);
    if (sample.expect.code) assert.equal(result.code, sample.expect.code);
    if (sample.expect.line) assert.equal(result.line, sample.expect.line);
  });
}

test('limits are the documented ones', () => {
  assert.deepEqual(LIMITS, { sourceBytes: 65536, steps: 10000, outputBytes: 65536 });
});

test('a tighter step budget stops a program that would otherwise finish', async () => {
  const result = await execute(await readFile(path.join(SAMPLES, 'hello.gu'), 'utf8'), { steps: 3, outputBytes: 65536 });
  assert.equal(result.ok, false);
  assert.equal(result.code, 'R_STEP_LIMIT');
});

test('empty source is refused with a code', () => {
  const result = compile(modules, '   \n');
  assert.deepEqual([result.ok, result.code], [false, 'E_SOURCE_EMPTY']);
});

test('source over 64 KiB is refused and says the limit', () => {
  const result = compile(modules, 'x'.repeat(65537));
  assert.equal(result.ok, false);
  assert.equal(result.code, 'E_SOURCE_TOO_LARGE');
  assert.match(result.message, /65536/);
});

test('a project import is refused because the browser has no files', () => {
  const result = compile(modules, 'import "tools.gu"\nfn main() -> Int:\n    return 0\n');
  assert.deepEqual([result.ok, result.code], [false, 'E_IMPORT_PROJECT_REQUIRED']);
});

test('the module survives a failure and runs the next program', async () => {
  await execute('fn main() -> Int:\n    return 1 + "a"\n');
  const result = await execute(await readFile(path.join(SAMPLES, 'hello.gu'), 'utf8'));
  assert.equal(result.stdout, 'Hello, Guion!\n');
});

test('describe gives every outcome a headline and a detail in plain words', async () => {
  const outcomes = [];
  for (const sample of samples) outcomes.push(await execute(await readFile(path.join(SAMPLES, `${sample.id}.gu`), 'utf8')));
  outcomes.push(compile(modules, ''), compile(modules, 'x'.repeat(65537)), { ok: false, stage: 'load', code: 'E_LOAD', message: 'fetch failed' });
  for (const outcome of outcomes) {
    const text = describe(outcome);
    assert.ok(text.headline.length > 0 && text.detail.length > 0, JSON.stringify(outcome));
  }
  const denied = describe(outcomes.find((o) => o.code === 'R_HOST_UNSUPPORTED'));
  assert.match(denied.detail, /grants nothing/);
  const loop = describe(outcomes.find((o) => o.code === 'R_STEP_LIMIT'));
  assert.match(loop.detail, /10,000/);
});

test('run() calls a named entry with typed Text arguments and returns its value', async () => {
  const compiled = compile(modules, 'fn main() -> Int:\n    return 0\n\nfn greet(name: Text, punctuation: Text) -> Text:\n    return "hello " + name + punctuation\n');
  assert.equal(compiled.ok, true, JSON.stringify(compiled));
  const result = run(modules, compiled.artifact, {}, { entry: 'greet', arguments: ['world', { type: 'Text', value: '!' }] });
  assert.equal(result.ok, true, JSON.stringify(result));
  assert.equal(result.value, 'hello world!');
});

test('run() with no options still runs main with no arguments', async () => {
  const compiled = compile(modules, 'fn main() -> Int:\n    return 7\n');
  const result = run(modules, compiled.artifact);
  assert.equal(result.ok, true);
  assert.equal(result.value, '7');
});

test('run() reports an entry the program does not have', async () => {
  const compiled = compile(modules, 'fn main() -> Int:\n    return 7\n');
  const result = run(modules, compiled.artifact, {}, { entry: 'missing', arguments: [] });
  assert.equal(result.ok, false);
  assert.equal(result.code, 'R_EXPORT_UNKNOWN');
});

const BUSY = 'fn main() -> Int:\n    return 0\n\nfn busy() -> Int:\n    var n = 0\n    while n < 5000:\n        set n = n + 1\n    return n\n';

test('steps above 10,000 are refused unless allowRaisedSteps is set, and then they are used', async () => {
  const compiled = compile(modules, BUSY);
  assert.equal(compiled.ok, true, JSON.stringify(compiled));
  const refused = run(modules, compiled.artifact, { steps: 200000 }, { entry: 'busy', arguments: [] });
  assert.equal(refused.ok, false);
  assert.equal(refused.code, 'E_ABI_LIMIT');
  const allowed = run(modules, compiled.artifact, { steps: 200000, allowRaisedSteps: true }, { entry: 'busy', arguments: [] });
  assert.equal(allowed.ok, true, JSON.stringify(allowed));
  assert.equal(allowed.value, '5000');
  assert.ok(allowed.steps > 10000);
});

test('a Text argument over 64 KiB is refused unless allowRaisedSizes is set, and then it round-trips', async () => {
  const compiled = compile(modules, 'fn main() -> Int:\n    return 0\n\nfn echo(t: Text) -> Text:\n    return t\n');
  assert.equal(compiled.ok, true, JSON.stringify(compiled));
  const big = 'x'.repeat(65537);
  const refused = run(modules, compiled.artifact, {}, { entry: 'echo', arguments: [big] });
  assert.equal(refused.ok, false);
  assert.equal(refused.code, 'E_ABI_LIMIT');
  const allowed = run(modules, compiled.artifact, { allowRaisedSizes: true }, { entry: 'echo', arguments: [big] });
  assert.equal(allowed.ok, true, JSON.stringify({ ...allowed, value: undefined }));
  assert.equal(allowed.value, big);
});

test('the VM can be loaded without the compiler and still runs a built artifact', async () => {
  const compiled = compile(modules, 'fn main() -> Int:\n    return 7\n');
  const vmOnly = await loadModules(null, await readFile(path.join(PLAYGROUND, 'guion_vm.wasm')));
  assert.equal(vmOnly.compiler, null);
  const result = run(vmOnly, compiled.artifact);
  assert.equal(result.ok, true);
  assert.equal(result.value, '7');
});

// ---- Workers: the pool gives the VM's own answers --------------------------------------------
import { Worker as NodeWorker } from 'node:worker_threads';
import { canUseWorkers, runItemsParallel, runItemsSequentially, whole } from '../src/playground/parallel.mjs';

const POOL_SOURCE = 'fn score(n: Int) -> Int:\n    var total = 0\n    var i = 1\n    while i <= n:\n        set total = total + i * i\n        set i = i + 1\n    return total\n\nfn pick(n: Int) -> Int:\n    let items = [1, 2, 3]\n    return items[n]\n\nfn main() -> Int:\n    return 0\n';
const vmBytes = await readFile(path.join(PLAYGROUND, 'guion_vm.wasm'));
const workerUrl = new URL('../src/playground/parallel-worker.mjs', import.meta.url);
const nodePool = () => {
  const worker = new NodeWorker(workerUrl);
  const web = { terminate: () => worker.terminate(), postMessage: (message) => worker.postMessage(message), onmessage: null, onerror: null };
  worker.on('message', (data) => web.onmessage?.({ data }));
  worker.on('error', (error) => web.onerror?.({ message: String(error) }));
  return web;
};

test('workers need a cross-origin isolated page', () => {
  assert.equal(canUseWorkers({ Worker: class {}, crossOriginIsolated: true }), true);
  assert.equal(canUseWorkers({ Worker: class {}, crossOriginIsolated: false }), false);
  assert.equal(canUseWorkers({ crossOriginIsolated: true }), false);
});

test('without isolation the items run on this thread and give the same answers', async () => {
  const compiled = compile(modules, POOL_SOURCE);
  const items = [{ type: 'Int', value: '3' }, { type: 'Int', value: '10' }, { type: 'Int', value: '0' }];
  const sequential = runItemsSequentially(modules, compiled.artifact, 'score', items);
  const fallback = await runItemsParallel(modules, vmBytes, compiled.artifact, 'score', items, {}, { env: { crossOriginIsolated: false }, makeWorker: nodePool });
  assert.equal(fallback.mode, 'sequential');
  assert.deepEqual(fallback.results, sequential);
  assert.deepEqual(sequential.map((r) => r.value), ['14', '385', '0']);
});

test('worker threads with their own VM instances give exactly the sequential answers, faults included', async () => {
  const compiled = compile(modules, POOL_SOURCE);
  const items = Array.from({ length: 9 }, (_, n) => ({ type: 'Int', value: String(n) }));
  for (const entry of ['score', 'pick']) {
    const sequential = runItemsSequentially(modules, compiled.artifact, entry, items);
    const pooled = await runItemsParallel(modules, vmBytes, compiled.artifact, entry, items, {}, { force: true, makeWorker: nodePool, workers: 3 });
    assert.equal(pooled.mode, 'workers');
    assert.equal(pooled.workers, 3);
    assert.deepEqual(pooled.results, sequential);
  }
  const failing = runItemsSequentially(modules, compiled.artifact, 'pick', items);
  assert.deepEqual(whole(failing).ok ? null : [whole(failing).index, whole(failing).code], [3, 'R_INDEX_BOUNDS']);
});

test('a worker that cannot start falls back to this thread', async () => {
  const compiled = compile(modules, POOL_SOURCE);
  const items = [{ type: 'Int', value: '4' }, { type: 'Int', value: '5' }];
  const broken = () => ({ terminate() {}, postMessage() { this.onerror?.({ message: 'blocked' }); } });
  const result = await runItemsParallel(modules, vmBytes, compiled.artifact, 'score', items, {}, { force: true, makeWorker: broken });
  assert.equal(result.mode, 'sequential');
  assert.deepEqual(result.results.map((r) => r.value), ['30', '55']);
});

// ---- The VM's own parallel_map on workers ---------------------------------------------------
import { PARALLEL_MAP, parallelMapHost } from '../src/playground/parallel.mjs';
import { runWithHost } from '../src/playground/loader.mjs';

const OFFLOAD_SOURCE = `fn square(n: Int) -> Int:
    print("item " + int_to_text(n))
    return n * n

fn pick(n: Int) -> Int:
    let items = [1, 2, 3]
    return items[n]

fn work(n: Int) -> Int:
    var i = 0
    while i < n:
        set i = i + 1
    return i

fn values() -> Text:
    var out = ""
    match parallel_map([1, 2, 3, 4, 5], square, 3):
        Ok(found):
            for v in found:
                set out = out + int_to_text(v) + " "
        Err(e):
            set out = task_code(e)
    return out

fn failing() -> Text:
    match parallel_map([0, 1, 7, 2, 9], pick, 4):
        Ok(found):
            return "ok"
        Err(e):
            return task_code(e) + "@" + int_to_text(task_index(e))

fn tried() -> Text:
    match parallel_map([0, 1, 2, 1, 0], pick, 3):
        Ok(found):
            return int_to_text(found[0] + found[2] + found[4])
        Err(e):
            return task_code(e)

fn budget() -> Text:
    match parallel_map([200, 300, 400, 500, 600, 700], work, 3):
        Ok(found):
            return int_to_text(found[5])
        Err(e):
            return task_code(e) + "@" + int_to_text(task_index(e))

fn main() -> Int:
    return 0
`;

test('the VM hands the items of parallel_map to workers and gets the cooperative answers', async () => {
  const compiled = compile(modules, OFFLOAD_SOURCE);
  assert.equal(compiled.ok, true, JSON.stringify(compiled));
  for (const [entry, steps] of [['values', 5000], ['failing', 5000], ['tried', 5000], ['budget', 5000], ['budget', 2500], ['budget', 4200], ['budget', 800]]) {
    const limits = { steps, allowRaisedSteps: true };
    const cooperative = await runWithHost(modules, compiled.artifact, limits, { entry }, {});
    const runs = [];
    const hostFunctions = { [PARALLEL_MAP]: parallelMapHost(vmBytes, compiled.artifact, { force: true, makeWorker: nodePool, workers: 3, onRun: (run) => runs.push(run) }) };
    const pooled = await runWithHost(modules, compiled.artifact, limits, { entry }, hostFunctions);
    assert.deepEqual(pooled, cooperative, `${entry} with ${steps} steps`);
    assert.equal(runs.length, 1, `${entry}: the call went to workers`);
    assert.equal(runs[0].mode, 'workers');
  }
  const printed = await runWithHost(modules, compiled.artifact, { steps: 5000 }, { entry: 'values' }, {});
  assert.equal(printed.value, '1 4 9 16 25 ');
  assert.equal(printed.stdout, 'item 1\nitem 2\nitem 3\nitem 4\nitem 5\n');
});

test('a page without workers gives the VM no help and the same answers', async () => {
  const compiled = compile(modules, OFFLOAD_SOURCE);
  const cooperative = await runWithHost(modules, compiled.artifact, { steps: 5000 }, { entry: 'tried' }, {});
  for (const options of [{ env: { crossOriginIsolated: false, Worker: class {} }, makeWorker: nodePool }, { env: { crossOriginIsolated: true } }, { force: true, makeWorker: () => ({ terminate() {}, postMessage() { this.onerror?.({ message: 'blocked' }); } }) }]) {
    const hostFunctions = { [PARALLEL_MAP]: parallelMapHost(vmBytes, compiled.artifact, options) };
    assert.deepEqual(await runWithHost(modules, compiled.artifact, { steps: 5000 }, { entry: 'tried' }, hostFunctions), cooperative);
  }
});
