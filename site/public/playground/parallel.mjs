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
