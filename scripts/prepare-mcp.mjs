import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scriptDirectory = dirname(fileURLToPath(import.meta.url));
const rootDirectory = resolve(scriptDirectory, "..");

const rustVersion = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
const hostTriple = rustVersion.match(/^host:\s+(.+)$/m)?.[1]?.trim();
if (!hostTriple) throw new Error("Could not determine the Rust host target triple");
const targetTriple = process.env.TAURI_ENV_TARGET_TRIPLE?.trim() || hostTriple;

const cargoMetadata = JSON.parse(execFileSync(
  "cargo",
  ["metadata", "--format-version", "1", "--no-deps"],
  { cwd: rootDirectory, encoding: "utf8" }
));
const executableSuffix = process.platform === "win32" ? ".exe" : "";
const binaryDirectory = join(rootDirectory, "src-tauri", "binaries");
mkdirSync(binaryDirectory, { recursive: true });

function bundledBinaryForTarget(target) {
  return join(binaryDirectory, `docket-mcp-${target}${executableSuffix}`);
}

function buildForTarget(target) {
  const targetArguments = target === hostTriple ? [] : ["--target", target];
  execFileSync("cargo", ["build", "-p", "docket-mcp", "--release", ...targetArguments], {
    cwd: rootDirectory,
    stdio: "inherit"
  });
  return join(
    cargoMetadata.target_directory,
    ...(targetArguments.length ? [target] : []),
    "release",
    `docket-mcp${executableSuffix}`
  );
}

const preparedBinaries = [];
if (targetTriple === "universal-apple-darwin") {
  if (process.platform !== "darwin") {
    throw new Error("Universal macOS MCP sidecars must be built on macOS");
  }
  const armTarget = "aarch64-apple-darwin";
  const intelTarget = "x86_64-apple-darwin";
  const armBinary = buildForTarget(armTarget);
  const intelBinary = buildForTarget(intelTarget);
  const bundledArmBinary = bundledBinaryForTarget(armTarget);
  const bundledIntelBinary = bundledBinaryForTarget(intelTarget);
  const bundledUniversalBinary = bundledBinaryForTarget(targetTriple);
  copyFileSync(armBinary, bundledArmBinary);
  copyFileSync(intelBinary, bundledIntelBinary);
  execFileSync("lipo", ["-create", "-output", bundledUniversalBinary, armBinary, intelBinary], {
    stdio: "inherit"
  });
  preparedBinaries.push(bundledArmBinary, bundledIntelBinary, bundledUniversalBinary);
} else {
  const bundledBinary = bundledBinaryForTarget(targetTriple);
  copyFileSync(buildForTarget(targetTriple), bundledBinary);
  preparedBinaries.push(bundledBinary);
}

for (const bundledBinary of preparedBinaries) {
  if (process.platform !== "win32") chmodSync(bundledBinary, 0o755);
  if (process.platform === "darwin" && process.env.APPLE_SIGNING_IDENTITY?.trim()) {
    const identity = process.env.APPLE_SIGNING_IDENTITY.trim();
    execFileSync(
      "codesign",
      [
        "--force",
        "--options", "runtime",
        identity.includes("Developer ID Application") ? "--timestamp" : "--timestamp=none",
        "--identifier", "docket-mcp",
        "--sign", identity,
        bundledBinary
      ],
      { stdio: "inherit" }
    );
  }
  console.log(`Prepared MCP sidecar: ${bundledBinary}`);
}
