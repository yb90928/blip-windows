#!/usr/bin/env node
"use strict";

const { spawnSync } = require("child_process");

const PLATFORMS = {
  "darwin-arm64": "@picogeeks/blip-speedtest-darwin-arm64",
  "darwin-x64": "@picogeeks/blip-speedtest-darwin-x64",
  "linux-x64": "@picogeeks/blip-speedtest-linux-x64",
  "linux-arm64": "@picogeeks/blip-speedtest-linux-arm64",
};

const key = `${process.platform}-${process.arch}`;
const pkg = PLATFORMS[key];

if (!pkg) {
  console.error(
    `@picogeeks/blip-speedtest does not ship a prebuilt npm binary for ${key}.\n` +
      "Supported targets: macOS (arm64, x64) and Linux (x64, arm64).\n" +
      "Install from source instead: cargo install blip-speedtest"
  );
  process.exit(1);
}

let binaryPath;
try {
  binaryPath = require.resolve(`${pkg}/bin/blip`);
} catch {
  console.error(
    `Could not locate optional platform package "${pkg}".\n` +
      "If you installed with --no-optional, reinstall without that flag:\n" +
      "  npm install -g @picogeeks/blip-speedtest"
  );
  process.exit(1);
}

const result = spawnSync(binaryPath, process.argv.slice(2), {
  stdio: "inherit",
});

if (result.error) {
  console.error(`Failed to execute ${binaryPath}: ${result.error.message}`);
  process.exit(1);
}

if (result.signal) {
  process.kill(process.pid, result.signal);
} else {
  process.exit(result.status ?? 1);
}
