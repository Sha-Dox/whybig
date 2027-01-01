#!/usr/bin/env node
const { spawnSync } = require("child_process");
const path = require("path");

const build = process.platform === "darwin" ? "macos" : `linux-${process.arch}`;
const program = path.join(__dirname, "..", "native", build, "whybig");

const result = spawnSync(program, process.argv.slice(2), { stdio: "inherit" });
if (result.error) {
  console.error(`whybig: couldn't start ${program}: ${result.error.message}`);
}
process.exit(result.status ?? 1);
