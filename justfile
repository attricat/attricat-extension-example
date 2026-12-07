# Development and release tasks for attricat-extension-example.
#
# Attricat installs a zstd-compressed tar archive whose root contains the strict
# manifest and every artifact path declared by that manifest.

extension_id := "attricat-extension-example"
version := `node -p "require('./manifest.json').version"`
dist_dir := "dist"
stage_dir := "dist/package"
archive := dist_dir / extension_id + "-" + version + ".tar.zst"

default: check

fmt:
  cargo fmt --check

test:
  cargo test --workspace

check: fmt test

# Frame UI: one self-contained ES module per client_frame artifact
# (scripts/build-client.mjs), which Attricat imports into its own sandboxed,
# opaque-origin iframe and calls mount(root, attricat). Native UI: the SDK's
# Vite preset builds dist/ui.js, the one Worker for every client_native
# contribution, and records the UI kit version beside it.
build-client:
  pnpm run build

# Build a component that imports only the attricat:host@1.2.0 ABI.
# wasm32-wasip2 would import ambient WASI interfaces, which Attricat never links.
build-server:
  #!/usr/bin/env bash
  set -euo pipefail
  command -v wasm-tools >/dev/null || { echo "Install wasm-tools: cargo install wasm-tools --locked" >&2; exit 1; }
  rustup target add wasm32-unknown-unknown
  cargo build --release --target wasm32-unknown-unknown -p attricat-extension-example-server
  mkdir -p {{dist_dir}}
  wasm-tools component new target/wasm32-unknown-unknown/release/attricat_extension_example_server.wasm -o {{dist_dir}}/server.wasm
  if wasm-tools component wit {{dist_dir}}/server.wasm | grep -E '^\s*import ' | grep -v 'attricat:host/.*@1\.2\.0'; then
    echo "server.wasm imports something other than attricat:host@1.2.0" >&2; exit 1
  fi

# Every artifact path declared by the manifest must exist and be non-empty.
verify-artifacts:
  node -e "const m=require('./manifest.json'),fs=require('fs');for(const a of m.artifacts){if(!fs.existsSync(a.path)||!fs.statSync(a.path).size){console.error('Missing '+a.path);process.exit(1)}}"

build: check build-client build-server verify-artifacts

# Produce the archive accepted by Attricat's installer: the manifest at the root
# plus exactly the files it declares (and the README and icon).
pack: build
  #!/usr/bin/env bash
  set -euo pipefail
  rm -rf {{stage_dir}}
  mkdir -p {{stage_dir}}
  cp manifest.json README.md {{stage_dir}}/
  cp -R assets {{stage_dir}}/
  # A native artifact travels with the build record the installer checks.
  files=$(node -p "require('./manifest.json').artifacts.flatMap(a => a.kind === 'client_native' ? [a.path, a.path + '.build.json'] : [a.path]).join(' ')")
  for file in $files; do mkdir -p "{{stage_dir}}/$(dirname "$file")"; cp "$file" "{{stage_dir}}/$file"; done
  rm -f {{archive}}
  (cd {{stage_dir}} && tar -cf - manifest.json README.md assets $files) | zstd -q -o {{archive}}
  echo "Created {{archive}}"

# Browser + API verification against a running dev server (see e2e/verify.mjs).
# Requires ATTRICAT_WEB_URL and ATTRICAT_SESSION_FILE.
e2e:
  node e2e/verify.mjs

clean:
  rm -rf {{dist_dir}} target

# The local Shopify, Amazon and Allegro stand-ins the marketplace exports push
# to (HTTPS on 9443 for *.mock.test, inspection API on 9080).
mock-marketplace:
  node e2e/marketplace/mock-server.mjs

# Marketplace exports against a running dev server and `just mock-marketplace`
# (see e2e/marketplace/verify.mjs). Requires ATTRICAT_WEB_URL and
# ATTRICAT_SESSION_FILE.
e2e-marketplace:
  node e2e/marketplace/verify.mjs
