#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "Usage: $0 <version> <dist_dir> <out_dir>" >&2
  exit 1
fi

VERSION="${1#v}"
DIST_DIR="$2"
OUT_DIR="$3"
REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/blip/bin"

# Stage main wrapper package (@picogeeks/blip-speedtest)
cp "$REPO_ROOT/npm/blip/bin/blip.js" "$OUT_DIR/blip/bin/blip.js"
chmod +x "$OUT_DIR/blip/bin/blip.js"
cp "$REPO_ROOT/README.md" "$OUT_DIR/blip/README.md"
cp "$REPO_ROOT/LICENSE" "$OUT_DIR/blip/LICENSE"

node -e '
const fs = require("fs");
const [src, dst, version] = process.argv.slice(1);
const pkg = JSON.parse(fs.readFileSync(src, "utf8"));
pkg.version = version;
for (const dep of Object.keys(pkg.optionalDependencies || {})) {
  pkg.optionalDependencies[dep] = version;
}
fs.writeFileSync(dst, JSON.stringify(pkg, null, 2) + "\n");
' "$REPO_ROOT/npm/blip/package.json" "$OUT_DIR/blip/package.json" "$VERSION"

# Platform sub-packages: <dir_name> <npm_pkg> <os> <cpu> <libc> <asset_name>
stage_platform() {
  local dir_name="$1"
  local pkg_name="$2"
  local os_name="$3"
  local cpu_name="$4"
  local libc_name="$5"
  local asset_name="$6"
  local asset_path="$DIST_DIR/$asset_name"

  if [ ! -f "$asset_path" ]; then
    echo "Missing release asset: $asset_path" >&2
    exit 1
  fi

  local pkg_dir="$OUT_DIR/$dir_name"
  mkdir -p "$pkg_dir/bin"
  cp "$asset_path" "$pkg_dir/bin/blip"
  chmod +x "$pkg_dir/bin/blip"
  cp "$REPO_ROOT/LICENSE" "$pkg_dir/LICENSE"

  node -e '
const fs = require("fs");
const [dst, name, version, osName, cpuName, libcName] = process.argv.slice(1);
const pkg = {
  name,
  version,
  description: `Prebuilt ${osName}-${cpuName} binary for @picogeeks/blip-speedtest`,
  license: "MIT",
  homepage: "https://github.com/picogeeks/blip",
  repository: {
    type: "git",
    url: "git+https://github.com/picogeeks/blip.git",
  },
  os: [osName],
  cpu: [cpuName],
  files: ["bin/blip", "LICENSE"],
};
if (libcName) {
  pkg.libc = [libcName];
}
fs.writeFileSync(dst, JSON.stringify(pkg, null, 2) + "\n");
' "$pkg_dir/package.json" "$pkg_name" "$VERSION" "$os_name" "$cpu_name" "$libc_name"
}

stage_platform "blip-darwin-arm64" "@picogeeks/blip-speedtest-darwin-arm64" "darwin" "arm64" ""      "blip-macos-arm64"
stage_platform "blip-darwin-x64"   "@picogeeks/blip-speedtest-darwin-x64"   "darwin" "x64"   ""      "blip-macos-x86_64"
stage_platform "blip-linux-x64"    "@picogeeks/blip-speedtest-linux-x64"    "linux"  "x64"   ""      "blip-linux-x86_64"
stage_platform "blip-linux-arm64"  "@picogeeks/blip-speedtest-linux-arm64"  "linux"  "arm64" ""      "blip-linux-aarch64"

echo "Staged npm packages for @picogeeks/blip-speedtest@${VERSION} in ${OUT_DIR}"
