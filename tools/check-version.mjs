#!/usr/bin/env node
// Keep the release tag and the app/package.json + Tauri manifest versions in sync.
import fs from "node:fs";

const readJson = (p) => JSON.parse(fs.readFileSync(p, "utf8"));
const tauri = readJson("desktop/src-tauri/tauri.conf.json");
const app = readJson("app/package.json");
const cargo = fs.readFileSync("desktop/src-tauri/Cargo.toml", "utf8").match(/^version\s*=\s*"([^"]+)"/m)?.[1];
const expected = String(tauri.version || "");

if (!expected) {
  console.error("::error::desktop/src-tauri/tauri.conf.json has no version");
  process.exit(1);
}
if (String(app.version || "") !== expected) {
  console.error(`::error::app/package.json version (${app.version}) != tauri.conf.json version (${expected})`);
  process.exit(1);
}
if (cargo !== expected) {
  console.error(`::error::desktop/src-tauri/Cargo.toml version (${cargo}) != tauri.conf.json version (${expected})`);
  process.exit(1);
}

const tag = process.argv[2];
if (tag) {
  if (!tag.startsWith("v") || tag.slice(1) !== expected) {
    console.error(`::error::Release tag '${tag}' must be v${expected} (matches tauri.conf.json / package.json / Cargo.toml)`);
    process.exit(1);
  }
  console.log(`Release ${tag} matches app version ${expected}.`);
} else {
  console.log(`Version files agree: ${expected}`);
}
