import { spawn, spawnSync } from "node:child_process";
import { existsSync, readdirSync, statSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const LIVE_UI_URL = "http://127.0.0.1:5287";
const rootDirectory = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const appBinary = resolve(
  rootDirectory,
  "target/release/bundle/macos/Foundation.app/Contents/MacOS/foundation"
);
const nativeInputRoots = [
  resolve(rootDirectory, "Cargo.toml"),
  resolve(rootDirectory, "Cargo.lock"),
  resolve(rootDirectory, "crates/docket-core"),
  resolve(rootDirectory, "crates/docket-mcp"),
  resolve(rootDirectory, "crates/foundation-core"),
  resolve(rootDirectory, "src-tauri")
];

function fail(message) {
  console.error(`Foundation live UI: ${message}`);
  process.exit(1);
}

if (process.platform !== "darwin") {
  fail("the packaged live launcher currently supports the macOS Foundation.app only");
}

if (!existsSync(appBinary)) {
  fail("no packaged app found; run `npm run build:local` once");
}

{
  const result = spawnSync(
    "codesign",
    ["-d", "-r-", appBinary],
    { encoding: "utf8" }
  );
  const requirement = `${result.stdout ?? ""}${result.stderr ?? ""}`;
  if (requirement.includes("cdhash H")) {
    fail("the packaged app is ad-hoc signed; run `npm run build:local` with a stable signing identity");
  }
  if (result.status !== 0 || !requirement.includes("designated =>")) {
    fail("the packaged app does not have a verifiable macOS signing requirement");
  }
}

const binaryModifiedAt = statSync(appBinary).mtimeMs;
function latestModifiedAt(path) {
  const entry = statSync(path);
  if (!entry.isDirectory()) return entry.mtimeMs;
  return Math.max(
    entry.mtimeMs,
    ...readdirSync(path).map((name) => latestModifiedAt(resolve(path, name)))
  );
}

if (nativeInputRoots.some((path) => latestModifiedAt(path) > binaryModifiedAt)) {
  fail("the native shell is stale; run `npm run build:local` once");
}

async function probeServer() {
  try {
    const response = await fetch(LIVE_UI_URL, {
      signal: AbortSignal.timeout(1_000)
    });
    const body = await response.text();
    if (
      response.ok &&
      body.includes("<title>Foundation</title>") &&
      body.includes("/@vite/client")
    ) {
      return "foundation";
    }
    return "occupied";
  } catch {
    return "empty";
  }
}

let viteProcess;
const initialServer = await probeServer();
if (initialServer === "occupied") {
  fail("port 5287 is already serving something other than Foundation");
}

if (initialServer === "empty") {
  const npmCommand = process.platform === "win32" ? "npm.cmd" : "npm";
  viteProcess = spawn(npmCommand, ["run", "dev"], {
    cwd: rootDirectory,
    detached: true,
    stdio: "inherit"
  });

  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline && await probeServer() !== "foundation") {
    if (viteProcess.exitCode !== null) {
      fail(`Vite exited with code ${viteProcess.exitCode}`);
    }
    await new Promise((resolveDelay) => setTimeout(resolveDelay, 200));
  }

  if (await probeServer() !== "foundation") {
    stopVite();
    fail("Vite did not become ready within 20 seconds");
  }
}

console.log(`Foundation live UI: ${LIVE_UI_URL}`);
const appProcess = spawn(appBinary, ["--live-ui"], {
  cwd: rootDirectory,
  stdio: "inherit"
});

function stopVite() {
  if (!viteProcess?.pid || viteProcess.exitCode !== null) return;
  try {
    process.kill(-viteProcess.pid, "SIGTERM");
  } catch {
    // The process already exited.
  }
}

function shutdown(signal) {
  if (appProcess.exitCode === null) appProcess.kill(signal);
  stopVite();
}

process.once("SIGINT", () => shutdown("SIGINT"));
process.once("SIGTERM", () => shutdown("SIGTERM"));

const exitCode = await new Promise((resolveExit) => {
  appProcess.once("exit", (code) => resolveExit(code ?? 0));
  appProcess.once("error", (error) => {
    console.error(`Foundation live UI: failed to launch app: ${error.message}`);
    resolveExit(1);
  });
});

stopVite();
process.exitCode = exitCode;
