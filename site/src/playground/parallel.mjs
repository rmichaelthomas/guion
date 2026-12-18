// Guion playground: run the items of an effect-free `parallel_map` on Web Workers when the page is
// cross-origin isolated, and on this thread when it is not. DOM-free, so Node can test it.
//
// What this is. The browser VM runs `parallel_map`, `try_parallel_map`, tasks and channels on one
// thread by itself (cooperatively, with a virtual clock). That needs nothing from the page. This module
// is the page-side speed-up for the common case where a page has a list and a pure function: it
// runs `entry(item)` for every item on a pool of workers, each with its own VM instance (no shared
// memory: wasm threads need a nightly toolchain, see docs/browser.md), and copies each item and each
// result by message. The outcomes are exactly those of running the items one after another in index order,
// which is what the VM's own `parallel_map` does, so the page can switch between the two freely.
//
// The items must be effect-free: a function that prints would print once per worker instance in an order
// the page does not control, so `output` is returned per item and the page joins it in index order.
import { run } from './loader.mjs';

/** Workers need a cross-origin isolated page here, so that a later shared-memory build can use the same gate. */
export function canUseWorkers(env = globalThis) {
  return env.crossOriginIsolated === true && typeof env.Worker === 'function';
}

/** One item, run on this thread. */
export function runItem(modules, artifact, entry, item, limits) {
  const outcome = run(modules, artifact, limits, { entry, arguments: [item] });
  return outcome.ok
    ? { ok: true, value: outcome.value, stdout: outcome.stdout, steps: outcome.steps }
    : { ok: false, code: outcome.code, message: outcome.message, stdout: outcome.stdout ?? '', steps: outcome.steps ?? 0 };
}

/** The reference: every item in index order on this thread. */
export function runItemsSequentially(modules, artifact, entry, items, limits = {}) {
  return items.map((item) => runItem(modules, artifact, entry, item, limits));
}

/** What a worker does with its share: `message = { vmBytes, artifact, entry, limits, share: [[index, item], ...] }`. */
export async function processShare(message, loadModules) {
  const modules = await loadModules(null, message.vmBytes);
  return message.share.map(([index, item]) => [index, runItem(modules, message.artifact, message.entry, item, message.limits ?? {})]);
}

function runShare(makeWorker, message) {
  return new Promise((resolve, reject) => {
    const worker = makeWorker();
    const done = (settle, value) => {
      worker.terminate?.();
      settle(value);
    };
    worker.onmessage = (event) => (event.data?.error ? done(reject, new Error(event.data.error)) : done(resolve, event.data.results));
    worker.onerror = (event) => done(reject, new Error(event?.message ?? 'a Guion worker failed'));
    worker.postMessage(message);
  });
}

/**
 * Run `entry(item)` for every item and return the per-item outcomes in index order, the same list
 * `runItemsSequentially` returns. With workers available the items are dealt out round-robin to
 * `workers` workers (default: the core count, at most 8, at most one per item); otherwise, or if a
 * worker cannot start, they run here. `modules` is the page's own VM (used for the fallback), `vmBytes`
 * the bytes of `guion_vm.wasm` that each worker instantiates.
 * Returns `{ results, mode: 'workers' | 'sequential', workers }`.
 */
export async function runItemsParallel(modules, vmBytes, artifact, entry, items, limits = {}, options = {}) {
  const env = options.env ?? globalThis;
  const sequential = () => ({ results: runItemsSequentially(modules, artifact, entry, items, limits), mode: 'sequential', workers: 1 });
  const makeWorker = options.makeWorker ?? (options.workerUrl && typeof env.Worker === 'function' ? () => new env.Worker(options.workerUrl, { type: 'module' }) : null);
  if (items.length < 2 || makeWorker === null || (options.force !== true && !canUseWorkers(env))) return sequential();
  const count = Math.max(1, Math.min(options.workers ?? Math.min(env.navigator?.hardwareConcurrency ?? 2, 8), items.length));
  const shares = Array.from({ length: count }, () => []);
  items.forEach((item, index) => shares[index % count].push([index, item]));
  try {
    const parts = await Promise.all(shares.map((share) => runShare(makeWorker, { vmBytes, artifact, entry, limits, share })));
    const results = new Array(items.length);
    for (const part of parts) for (const [index, result] of part) results[index] = result;
    return { results, mode: 'workers', workers: count };
  } catch {
    return sequential();
  }
}

/** `parallel_map` semantics over per-item outcomes: values in order, or the first failure by index. */
export function whole(results) {
  const values = [];
  for (let index = 0; index < results.length; index += 1) {
    const result = results[index];
    if (!result.ok) return { ok: false, index, code: result.code, message: result.message };
    values.push(result.value);
  }
  return { ok: true, values };
}

// ---- The VM's own `parallel_map`: the pause for workers ---------------------------------------
//
// A program that calls `parallel_map` or `try_parallel_map` with a function that cannot reach an outside
// effect pauses the VM at the call when the run lists `PARALLEL_MAP` among its host functions. The pause
// is a host call with one Text argument, a JSON document with the function, what it captured, the items and
// the allowance the call may use. `parallelMapHost` answers it: every item runs in a worker's own VM
// instance (`execute_item_v1`, with the whole allowance) and the answer is one Text, a JSON array of what
// each item did. The VM combines them in index order exactly as it combines the items it runs itself, and
// runs any item that does not fit what the items before it left, and every item after that one. A page
// that cannot run the items throws, and the VM runs them all itself with the same answers.
//
//   const hostFunctions = { [PARALLEL_MAP]: parallelMapHost(vmBytes, artifact, { workerUrl }) };
//   await runWithHost(modules, artifact, limits, call, hostFunctions);

/** The name a run lists in `capabilities`, and the call the VM pauses with. */
export const PARALLEL_MAP = 'guion:parallel_map';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** Run one item in the VM `modules.vm`; returns what `execute_item_v1` describes. */
export function executeItem(modules, artifact, request) {
  const { vm } = modules;
  if (typeof vm.execute_item_v1 !== 'function') throw new Error('This module cannot run a parallel item');
  const bytes = encoder.encode(JSON.stringify(request));
  const put = (data) => {
    const pointer = vm.allocate_input(data.byteLength);
    if (pointer === 0) throw new Error('The item is too large for the VM');
    new Uint8Array(vm.memory.buffer, pointer, data.byteLength).set(data);
    return pointer;
  };
  const artifactPointer = put(artifact);
  let requestPointer = 0;
  try {
    requestPointer = put(bytes);
    vm.execute_item_v1(artifactPointer, artifact.byteLength, requestPointer, bytes.byteLength);
    return JSON.parse(decoder.decode(new Uint8Array(vm.memory.buffer, vm.result_response_ptr(), vm.result_response_len()).slice()));
  } finally {
    vm.release_input(artifactPointer, artifact.byteLength);
    if (requestPointer !== 0) vm.release_input(requestPointer, bytes.byteLength);
  }
}

/** What a worker does with its share of an offloaded call: `message = { vmBytes, artifact, requests: [[index, request], ...] }`. */
export async function processItemShare(message, loadModules) {
  const modules = await loadModules(null, message.vmBytes);
  return message.requests.map(([index, request]) => [index, executeItem(modules, message.artifact, request)]);
}

/**
 * The host function that answers the VM's pause for workers. `options`: `workers` (how many, default the
 * core count, at most 8), `makeWorker` or `workerUrl` (how to start one), `env` (default `globalThis`),
 * `force` (use workers without cross-origin isolation, for tests), `maxAnswerBytes` (the largest answer
 * the VM takes: 250,000, or 7,000,000 for a run that raised its sizes), and `onRun({ mode, workers, items })`.
 * It throws when workers cannot be used, which makes the VM run the items itself.
 */
export function parallelMapHost(vmBytes, artifact, options = {}) {
  return async (wireArgument) => {
    const env = options.env ?? globalThis;
    const makeWorker = options.makeWorker ?? (options.workerUrl && typeof env.Worker === 'function' ? () => new env.Worker(options.workerUrl, { type: 'module' }) : null);
    if (makeWorker === null || (options.force !== true && !canUseWorkers(env))) throw new Error('workers are not available');
    const { items, captured, ...shared } = JSON.parse(wireArgument.value);
    const requests = items.map((item) => ({ ...shared, arguments: [...captured, item] }));
    const count = Math.max(1, Math.min(options.workers ?? Math.min(env.navigator?.hardwareConcurrency ?? 2, 8), requests.length));
    const shares = Array.from({ length: count }, () => []);
    requests.forEach((request, index) => shares[index % count].push([index, request]));
    const parts = await Promise.all(shares.map((share) => runShare(makeWorker, { vmBytes, artifact, requests: share })));
    const results = new Array(requests.length);
    for (const part of parts) for (const [index, result] of part) results[index] = result;
    const answer = JSON.stringify(results);
    if (answer.length > (options.maxAnswerBytes ?? 250_000)) throw new Error('the items are too large to send back');
    options.onRun?.({ mode: 'workers', workers: count, items: requests.length });
    return answer;
  };
}
