import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  assertNoMachOFiles,
  notarizationCredentialsFromEnvironment,
  notarizeAndAssessApp,
  verifyCodeSignature,
  withoutTauriNotarizationCredentials,
} from "./macos-packaging.mjs";

const LOCAL_IDENTITY = "Foundation Local Development";
const LOCAL_SIGNING_FLAG = "--local-signing";
const rootDirectory = resolve(dirname(fileURLToPath(import.meta.url)), "..");

function localSigningIdentity() {
  if (process.platform !== "darwin") return undefined;
  const identities = execFileSync(
    "security",
    ["find-identity", "-v", "-p", "codesigning"],
    { encoding: "utf8" }
  );
  return identities.includes(`"${LOCAL_IDENTITY}"`) ? LOCAL_IDENTITY : undefined;
}

const environment = { ...process.env };
const tauriArguments = process.argv.slice(2).filter((argument) => argument !== LOCAL_SIGNING_FLAG);
const localSigning = process.argv.includes(LOCAL_SIGNING_FLAG);
let notarizationCredentials;

if (process.platform === "darwin") {
  if (localSigning && !environment.APPLE_SIGNING_IDENTITY?.trim()) {
    const identity = localSigningIdentity();
    if (!identity) {
      console.error(
        `Foundation local build: install "${LOCAL_IDENTITY}" or set APPLE_SIGNING_IDENTITY.`
      );
      process.exit(1);
    }
    environment.APPLE_SIGNING_IDENTITY = identity;
  }

  if (!localSigning && !environment.APPLE_SIGNING_IDENTITY?.trim()) {
    console.error(
      "Foundation release build: APPLE_SIGNING_IDENTITY is required. " +
      "Use a Developer ID Application identity, or run npm run build:local for a non-distributable local build."
    );
    process.exit(1);
  }

  if (!localSigning) {
    const identity = environment.APPLE_SIGNING_IDENTITY.trim();
    if (!identity.includes("Developer ID Application")) {
      console.error(
        "Foundation release build: APPLE_SIGNING_IDENTITY must name a Developer ID Application certificate."
      );
      process.exit(1);
    }
    try {
      notarizationCredentials = notarizationCredentialsFromEnvironment(environment);
    } catch (error) {
      console.error(
        "Foundation release build: notarization credentials are required. " +
        "Set APPLE_API_ISSUER, APPLE_API_KEY, and APPLE_API_KEY_PATH, " +
        "or APPLE_ID, APPLE_PASSWORD, and APPLE_TEAM_ID."
      );
      console.error(error instanceof Error ? error.message : String(error));
      process.exit(1);
    }
    if (
      notarizationCredentials.kind === "api-key"
      && !existsSync(notarizationCredentials.keyPath)
    ) {
      console.error(
        `Foundation release build: APPLE_API_KEY_PATH does not exist: ${notarizationCredentials.keyPath}`
      );
      process.exit(1);
    }
  }
}

const command = process.platform === "win32" ? "tauri.cmd" : "tauri";
// Tauri notarizes immediately after signing. Keep the credentials away from
// that child so Apple's pre-submission gate runs before the first upload.
const tauriEnvironment = process.platform === "darwin" && !localSigning
  ? withoutTauriNotarizationCredentials(environment)
  : environment;
const result = spawnSync(
  command,
  ["build", "--config", "src-tauri/tauri.sidecar.conf.json", ...tauriArguments],
  { cwd: rootDirectory, env: tauriEnvironment, stdio: "inherit" }
);

if (result.error) {
  console.error(`Foundation build: failed to start Tauri: ${result.error.message}`);
  process.exit(1);
}
if (result.status !== 0) process.exit(result.status ?? 1);

if (process.platform === "darwin") {
  const cargoMetadata = JSON.parse(execFileSync(
    "cargo",
    ["metadata", "--format-version", "1", "--no-deps"],
    { cwd: rootDirectory, encoding: "utf8" }
  ));
  // Accept both `--target <name>` and `--target=<name>`, as Tauri does.
  const targetFlagIndex = tauriArguments.indexOf("--target");
  const targetName = targetFlagIndex >= 0
    ? tauriArguments[targetFlagIndex + 1]
    : tauriArguments.find((argument) => argument.startsWith("--target="))?.slice("--target=".length);
  const bundlePath = join(
    cargoMetadata.target_directory,
    ...(targetName ? [targetName] : []),
    "release",
    "bundle",
    "macos",
    "Foundation.app"
  );
  if (!existsSync(bundlePath)) {
    console.error(`Foundation build: expected application bundle was not found at ${bundlePath}`);
    process.exit(1);
  }
  assertNoMachOFiles(join(bundlePath, "Contents", "Resources"));

  if (localSigning) {
    verifyCodeSignature(bundlePath);
    console.log(
      "Foundation local build: signatures and bundle structure passed. " +
      "Developer ID notarization was intentionally not attempted."
    );
  } else {
    const notarizationDirectory = mkdtempSync(join(tmpdir(), "foundation-notarization-"));
    try {
      notarizeAndAssessApp({
        bundlePath,
        credentials: notarizationCredentials,
        createArchive() {
          const archivePath = join(notarizationDirectory, "Foundation.zip");
          execFileSync(
            "ditto",
            ["-c", "-k", "--sequesterRsrc", "--keepParent", bundlePath, archivePath],
            { stdio: "inherit" }
          );
          return archivePath;
        }
      });
    } finally {
      rmSync(notarizationDirectory, { recursive: true, force: true });
    }
  }
}
