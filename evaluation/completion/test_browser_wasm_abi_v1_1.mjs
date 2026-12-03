// Exercise browser ABI 1.1 host calls against a built production VM module, through the
// site loader's runWithHost. The program calls two host functions; one is answered after an
// awaited timer. This runs in Node's WebAssembly runtime; it is not a browser run.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { loadModules, run, runWithHost } from "../../site/src/playground/loader.mjs";

const [artifactPath, vmPath] = process.argv.slice(2);
if (!artifactPath || !vmPath) {
  throw new Error("usage: node test_browser_wasm_abi_v1_1.mjs HOST-CALL.gub VM.wasm");
}

const artifact = new Uint8Array(await readFile(artifactPath));
const wasmBytes = await readFile(vmPath);
const wasmModule = new WebAssembly.Module(wasmBytes);
assert.deepEqual(WebAssembly.Module.imports(wasmModule), [], "browser VM must not import ambient capabilities");
const exportedNames = new Set(WebAssembly.Module.exports(wasmModule).map((entry) => entry.name));
for (const name of ["resume_artifact_v1", "cancel_artifact_v1", "execute_artifact_v1", "allocate_input"]) {
  assert.ok(exportedNames.has(name), `missing Wasm export ${name}`);
}
const modules = await loadModules(null, wasmBytes);
assert.equal(modules.vm.guion_wasm_abi_version(), 0x0001_0001);

// The page example the documentation shows runs here, as written.
const { answerThePage } = await import("../../docs/browser-wasm-abi/examples/host-call.mjs");
const documented = await answerThePage(runWithHost, modules, artifact);
assert.equal(documented.ok, true, JSON.stringify(documented));
assert.equal(documented.value, "4");
assert.equal(documented.stdout, "asking the page\ntitle: Dune\nsaved\n");

const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
const calls = [];
const hostFunctions = {
  // Answered after an awaited timer.
  "app:fetch_title": async (id) => {
    calls.push(["app:fetch_title", id]);
    await sleep(25);
    return "Dune";
  },
  // Answered at once.
  "app:save_note": (note) => {
    calls.push(["app:save_note", note]);
    return { type: "Bool", value: true };
  },
};

const outcome = await runWithHost(modules, artifact, { steps: 1000 }, {}, hostFunctions);
assert.equal(outcome.ok, true, JSON.stringify(outcome));
assert.equal(outcome.value, "4");
assert.equal(outcome.stdout, "asking the page\ntitle: Dune\nsaved\n");
assert.ok(outcome.steps > 0);
assert.deepEqual(calls, [
  ["app:fetch_title", { type: "Int", value: "7" }],
  ["app:save_note", { type: "Text", value: "read Dune" }],
]);

// A host function that rejects ends the run with the host's message.
const failing = await runWithHost(modules, artifact, { steps: 1000 }, {}, {
  ...hostFunctions,
  "app:fetch_title": async () => {
    await sleep(5);
    throw new Error("title service is down");
  },
});
assert.equal(failing.ok, false);
assert.equal(failing.code, "R_HOST_CALL_FAILED");
assert.match(failing.message, /host function `app:fetch_title` failed: title service is down/);

// An ungranted call is denied; the run does not pause.
const denied = await runWithHost(modules, artifact, { steps: 1000 }, {}, { "app:save_note": () => true });
assert.equal(denied.ok, false);
assert.equal(denied.code, "R_HOST_CALL_DENIED");

// A wrong-typed answer ends the run with R_CALL_TYPE, and the module takes a new run afterwards.
const wrongType = await runWithHost(modules, artifact, { steps: 1000 }, {}, {
  ...hostFunctions,
  "app:fetch_title": () => ({ type: "Int", value: "1" }),
});
assert.equal(wrongType.code, "R_CALL_TYPE");
assert.equal((await runWithHost(modules, artifact, { steps: 1000 }, {}, hostFunctions)).ok, true);

// An exception that escapes the loader (a BigInt cannot be sent as JSON) cancels the waiting
// run, so the module is free again.
await assert.rejects(
  runWithHost(modules, artifact, { steps: 1000 }, {}, {
    ...hostFunctions,
    "app:fetch_title": () => ({ type: "Int", value: 1n }),
  }),
  TypeError,
);
assert.equal((await runWithHost(modules, artifact, { steps: 1000 }, {}, hostFunctions)).ok, true);

// ABI 1.0 through run() is unchanged: it grants nothing, so the host call is denied.
const plain = run(modules, artifact, { steps: 1000 });
assert.equal(plain.ok, false);
assert.equal(plain.code, "R_HOST_CALL_DENIED");

console.log(JSON.stringify({ passed: true, hostCalls: true, awaitedTimer: true, errorAnswer: true, denied: true }));
