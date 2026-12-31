#!/usr/bin/env node
// Runs the guion binary from the package npm installed for this machine.
"use strict";

const { spawn } = require("node:child_process");
const path = require("node:path");

const name = `guion-${process.platform}-${process.arch}`;
let folder;
try {
  folder = path.dirname(require.resolve(`${name}/package.json`));
} catch {
  console.error(
    `guion: the ${name} package is not installed. Either there is no Guion build for this ` +
      "platform, or optional dependencies were left out (npm --omit=optional).",
  );
  process.exit(1);
}

const binary = path.join(folder, "bin", process.platform === "win32" ? "guion.exe" : "guion");
const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });

// Stopping the launcher stops guion, so a host that ends `guion mcp` or a server leaves nothing.
const signals = ["SIGINT", "SIGTERM", "SIGHUP"];
const forward = (signal) => child.kill(signal);
for (const signal of signals) process.on(signal, forward);

child.on("error", (error) => {
  console.error(`guion: cannot start ${binary}: ${error.message}`);
  process.exit(1);
});
child.on("exit", (code, signal) => {
  if (signal) {
    for (const each of signals) process.removeListener(each, forward);
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code);
});
