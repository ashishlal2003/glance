#!/usr/bin/env node
// Thin launcher for Glance. Downloads the prebuilt app for your Mac from the matching GitHub
// release (verified against the release's SHA-256 digest), then opens it detached, so the
// terminal can close and Glance keeps running in the menu bar.
"use strict";

const https = require("https");
const fs = require("fs");
const os = require("os");
const path = require("path");
const crypto = require("crypto");
const { spawn, spawnSync } = require("child_process");

const pkg = require("../package.json");
const REPO = "ashishlal2003/glance";
const TAG = `v${pkg.version}`;
const HOME_DIR = path.join(os.homedir(), ".glance", TAG);
const APP = path.join(HOME_DIR, "Glance.app");

const log = (m) => console.log(`glance: ${m}`);
const die = (m) => { console.error(`glance: ${m}`); process.exit(1); };

function get(url, { json = false, toFile = null } = {}, hops = 0) {
  return new Promise((resolve, reject) => {
    if (hops > 5) return reject(new Error("too many redirects"));
    https.get(url, { headers: { "User-Agent": "glance-bar-launcher", Accept: json ? "application/vnd.github+json" : "*/*" } }, (res) => {
      if ([301, 302, 303, 307, 308].includes(res.statusCode) && res.headers.location) {
        res.resume();
        return resolve(get(new URL(res.headers.location, url).toString(), { json, toFile }, hops + 1));
      }
      if (res.statusCode !== 200) { res.resume(); return reject(new Error(`HTTP ${res.statusCode} for ${url}`)); }
      if (toFile) {
        const hash = crypto.createHash("sha256");
        const out = fs.createWriteStream(toFile);
        res.on("data", (c) => hash.update(c));
        res.pipe(out);
        out.on("finish", () => resolve(hash.digest("hex")));
        out.on("error", reject);
      } else {
        let body = "";
        res.on("data", (c) => (body += c));
        res.on("end", () => { try { resolve(json ? JSON.parse(body) : body); } catch (e) { reject(e); } });
      }
    }).on("error", reject);
  });
}

async function install() {
  const arch = process.arch === "arm64" ? "aarch64" : "x64";
  const name = `Glance_${arch}.app.tar.gz`;
  log(`downloading Glance ${TAG} (${arch})...`);
  const rel = await get(`https://api.github.com/repos/${REPO}/releases/tags/${TAG}`, { json: true });
  const asset = (rel.assets || []).find((a) => a.name === name);
  if (!asset) die(`release ${TAG} has no ${name}`);
  const tmp = path.join(os.tmpdir(), `glance-${process.pid}-${name}`);
  const sum = await get(asset.browser_download_url, { toFile: tmp });
  const expected = (asset.digest || "").replace(/^sha256:/, "");
  if (!expected) { fs.rmSync(tmp, { force: true }); die("release asset has no checksum to verify; refusing to install"); }
  if (sum !== expected) { fs.rmSync(tmp, { force: true }); die("checksum mismatch; refusing to install"); }
  fs.rmSync(HOME_DIR, { recursive: true, force: true });
  fs.mkdirSync(HOME_DIR, { recursive: true });
  const r = spawnSync("tar", ["-xzf", tmp, "-C", HOME_DIR]);
  fs.rmSync(tmp, { force: true });
  if (r.status !== 0 || !fs.existsSync(APP)) die("could not unpack the app");
  log(`installed to ${APP}`);
}

function running() {
  return spawnSync("pgrep", ["-f", path.join(HOME_DIR, "Glance.app")]).status === 0;
}

async function main() {
  const cmd = process.argv[2];
  if (cmd === "--version" || cmd === "-v") return console.log(pkg.version);
  if (cmd === "help" || cmd === "--help" || cmd === "-h") {
    return console.log("glance-bar            start Glance (downloads it the first time)\nglance-bar quit       quit Glance\nglance-bar --version  print the version\n\nTip: right-click the menu-bar icon and tick \"Launch at login\".");
  }
  if (process.platform !== "darwin") {
    die(`this launcher supports macOS only for now. Windows installers are on the release page:\nhttps://github.com/${REPO}/releases/tag/${TAG}`);
  }
  if (cmd === "quit") {
    spawnSync("pkill", ["-f", path.join(HOME_DIR, "Glance.app")]);
    return log("quit.");
  }
  if (!fs.existsSync(APP)) await install();
  if (running()) return log("already running (look for the gauge in your menu bar).");
  spawn("open", [APP], { detached: true, stdio: "ignore" }).unref();
  log("started. Look for the gauge in your menu bar. Right-click it for options (Launch at login, Restart, Quit).");
}

main().catch((e) => die(e.message));
