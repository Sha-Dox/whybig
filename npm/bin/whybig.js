#!/usr/bin/env node
// Starts the program built for this computer.
const { spawnSync } = require("child_process");
const path = require("path");

// The Mac build runs on both Apple Silicon and Intel.
const build = process.platform === "darwin" ? "macos" : `linux-${process.arch}`;
const program = path.join(__dirname, "..", "native", build, "whybig");

const result = spawnSync(program, process.argv.slice(2), { stdio: "inherit" });
if (result.error) {
  console.error(`whybig: couldn't start ${program}: ${result.error.message}`);
}
process.exit(result.status ?? 1);
