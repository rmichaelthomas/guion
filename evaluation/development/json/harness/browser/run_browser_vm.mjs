// Lane F: run the JSON programs through the built browser VM (Wasm module) and
// print every response. Run it against the module and artifacts built from main
// and from the branch, then diff the two outputs.
//   node run_browser_vm.mjs VM.wasm ARTIFACT_DIR
import { readFile } from "node:fs/promises";

const [vmPath, dir] = process.argv.slice(2);
const programs = {
  json_ops: ["transcript", "raise_key", "raise_index", "raise_object", "raise_text", "raise_len", "main"],
  json_text: ["transcript"],
  jsonl_lines: ["transcript"],
  projection: ["transcript"],
  dagcbor: ["transcript"],
};
const vm = (await WebAssembly.instantiate(new WebAssembly.Module(await readFile(vmPath)), {})).exports;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });

function invoke(artifact, entry) {
  const request = encoder.encode(
    JSON.stringify({ abi: { major: 1, minor: 0 }, entry, arguments: [], capabilities: [] }),
  );
  const a = vm.allocate_input(artifact.length);
  const r = vm.allocate_input(request.length);
  new Uint8Array(vm.memory.buffer, a, artifact.length).set(artifact);
  new Uint8Array(vm.memory.buffer, r, request.length).set(request);
  vm.execute_artifact_v1(a, artifact.length, r, request.length);
  const text = decoder.decode(
    new Uint8Array(vm.memory.buffer, vm.result_response_ptr(), vm.result_response_len()),
  );
  vm.release_input(a, artifact.length);
  vm.release_input(r, request.length);
  return text;
}

for (const [name, entries] of Object.entries(programs)) {
  const artifact = new Uint8Array(await readFile(`${dir}/${name}.gub`));
  for (const entry of entries) {
    console.log(`## ${name}.${entry}`);
    console.log(invoke(artifact, entry));
  }
}
