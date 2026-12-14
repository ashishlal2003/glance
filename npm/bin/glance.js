#!/usr/bin/env node
// Thin launcher for Glance. Downloads the prebuilt app for your Mac from the matching GitHub
// release (verified against the release's SHA-256 digest), then opens it detached, so the
// terminal can close and Glance keeps running in the menu bar.
//
// The app always lives at ~/.glance/Glance.app (a fixed path), so "Launch at login" keeps working
// across upgrades. ~/.glance/VERSION records which release is installed.
"use strict";

const https = require("https");
const fs = require("fs");
const os = require("os");
const path = require("path");
const crypto = require("crypto");
const { spawn, spawnSync } = require("child_process");

const pkg = require("../package.json");
const REPO = "ashishlal2003/glance";
const APP_VERSION = process.env.GLANCE_APP_VERSION || pkg.version; // env override is for testing
const TAG = `v${APP_VERSION}`;
const ROOT = path.join(os.homedir(), ".glance");
const APP = path.join(ROOT, "Glance.app");
const VERSION_FILE = path.join(ROOT, "VERSION");
const LEGACY_PATTERN = `${ROOT}/v[0-9][^/]*/Glance.app`; // older launchers installed into per-version folders

const log = (m) => console.log(`glance: ${m}`);
const die = (m) => { console.error(`glance: ${m}`); process.exit(1); };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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

const isRunning = () =>
  spawnSync("pgrep", ["-f", APP]).status === 0 || spawnSync("pgrep", ["-f", LEGACY_PATTERN]).status === 0;

async function quitApp() {
  spawnSync("pkill", ["-f", APP]);
  spawnSync("pkill", ["-f", LEGACY_PATTERN]);
  for (let i = 0; i < 20 && isRunning(); i++) await sleep(150);
}

function installedVersion() {
  try { return fs.existsSync(APP) ? fs.readFileSync(VERSION_FILE, "utf8").trim() : null; } catch { return null; }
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

  // unpack to a staging folder first, so a failed download never leaves a half-installed app
  const staging = path.join(ROOT, ".staging");
  fs.rmSync(staging, { recursive: true, force: true });
  fs.mkdirSync(staging, { recursive: true });
  const r = spawnSync("tar", ["-xzf", tmp, "-C", staging]);
  fs.rmSync(tmp, { force: true });
  if (r.status !== 0 || !fs.existsSync(path.join(staging, "Glance.app"))) {
    fs.rmSync(staging, { recursive: true, force: true });
    die("could not unpack the app");
  }

  await quitApp(); // replace the old copy only once the new one is ready
  fs.rmSync(APP, { recursive: true, force: true });
  fs.renameSync(path.join(staging, "Glance.app"), APP);
  fs.rmSync(staging, { recursive: true, force: true });
  fs.writeFileSync(VERSION_FILE, APP_VERSION + "\n");

  // tidy up per-version folders left by older launchers
  try {
    for (const d of fs.readdirSync(ROOT)) {
      if (/^v\d/.test(d)) fs.rmSync(path.join(ROOT, d), { recursive: true, force: true });
    }
  } catch {}
  log(`installed Glance ${APP_VERSION} to ${APP}`);
}

async function main() {
  const args = process.argv.slice(2);
  const cmd = args[0];
  if (cmd === "--version" || cmd === "-v") return console.log(pkg.version);
  if (cmd === "help" || cmd === "--help" || cmd === "-h") {
    return console.log("glance-bar               start Glance (downloads or updates it when needed)\nglance-bar --no-launch   install or update without starting it\nglance-bar quit          quit Glance\nglance-bar --version     print the version\n\nTip: right-click the menu-bar icon and tick \"Launch at login\".");
  }
  if (process.platform !== "darwin") {
    die(`this launcher supports macOS only for now. Windows installers are on the release page:\nhttps://github.com/${REPO}/releases/tag/${TAG}`);
  }
  if (cmd === "quit") {
    await quitApp();
    return log("quit.");
  }
  const had = installedVersion();
  if (had !== APP_VERSION) {
    if (had) log(`updating Glance ${had} -> ${APP_VERSION}`);
    await install();
  }
  if (args.includes("--no-launch")) return;
  if (isRunning()) return log("already running (look for the gauge in your menu bar).");
  spawn("open", [APP], { detached: true, stdio: "ignore" }).unref();
  log("started. Look for the gauge in your menu bar. Right-click it for options (Launch at login, Restart, Quit).");
}

main().catch((e) => die(e.message));
