// A page that answers the two host functions of host-call.gu. `runWithHost` comes from the
// playground loader (site/src/playground/loader.mjs, shipped as loader.mjs beside the
// modules); `modules` is the result of loadModules(null, vmBytes); `artifact` is the
// Uint8Array of the host-call.gu artifact (`guion build host-call.gu`).
export async function answerThePage(runWithHost, modules, artifact) {
  const sleep = (milliseconds) => new Promise((resolve) => setTimeout(resolve, milliseconds));
  const hostFunctions = {
    // Called with the arguments as ABI values; may answer after an await. A plain string
    // answer is sent as Text.
    "app:fetch_title": async (id) => {
      await sleep(25);
      return id.value === "7" ? "Dune" : "unknown";
    },
    // Answered at once, as an ABI value.
    "app:save_note": (note) => ({ type: "Bool", value: note.value.length > 0 }),
  };
  // The keys of hostFunctions are sent as the request's `capabilities`. A function that
  // throws ends the run with R_HOST_CALL_FAILED and the thrown message.
  return runWithHost(modules, artifact, { steps: 1000 }, {}, hostFunctions);
}
