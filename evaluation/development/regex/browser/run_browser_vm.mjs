// Lane G: run `transcript` of regex_ops.gub through the browser VM (Wasm module) and print the
// text it returns, for comparison with what the native runtime prints.
//   node run_browser_vm.mjs VM.wasm regex_ops.gub [entry]   (entry: transcript, or bytes_transcript)
import { readFile } from "node:fs/promises";

const [vmPath, artifactPath, entry = "transcript"] = process.argv.slice(2);
const vm = (await WebAssembly.instantiate(new WebAssembly.Module(await readFile(vmPath)), {})).exports;
const artifact = new Uint8Array(await readFile(artifactPath));
const request = new TextEncoder().encode(
  JSON.stringify({ abi: { major: 1, minor: 0 }, entry, arguments: [], capabilities: [] }),
);
const a = vm.allocate_input(artifact.length);
const r = vm.allocate_input(request.length);
new Uint8Array(vm.memory.buffer, a, artifact.length).set(artifact);
new Uint8Array(vm.memory.buffer, r, request.length).set(request);
vm.execute_artifact_v1(a, artifact.length, r, request.length);
const response = JSON.parse(
  new TextDecoder("utf-8", { fatal: true }).decode(
    new Uint8Array(vm.memory.buffer, vm.result_response_ptr(), vm.result_response_len()),
  ),
);
if (response.ok !== true || response.value?.type !== "Text") {
  console.error(JSON.stringify(response));
  process.exit(1);
}
process.stdout.write(response.value.value);
