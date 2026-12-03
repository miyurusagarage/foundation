import { execFileSync } from "node:child_process";
import {
  closeSync,
  lstatSync,
  openSync,
  readSync,
  readdirSync,
  statSync,
} from "node:fs";
import { join, relative, resolve, sep } from "node:path";

const thinMachOMagics = new Set([
  "feedface",
  "cefaedfe",
  "feedfacf",
  "cffaedfe",
]);
const fatMachOMagics = new Map([
  ["cafebabe", { littleEndian: false, archSize: 20 }],
  ["bebafeca", { littleEndian: true, archSize: 20 }],
  ["cafebabf", { littleEndian: false, archSize: 32 }],
  ["bfbafeca", { littleEndian: true, archSize: 32 }],
]);
const notarizationEnvironmentKeys = [
  "APPLE_API_ISSUER",
  "APPLE_API_KEY",
  "APPLE_API_KEY_PATH",
  "APPLE_ID",
  "APPLE_PASSWORD",
  "APPLE_TEAM_ID",
];

function readUInt32(buffer, offset, littleEndian) {
  return littleEndian ? buffer.readUInt32LE(offset) : buffer.readUInt32BE(offset);
}

function readUInt64(buffer, offset, littleEndian) {
  return littleEndian ? buffer.readBigUInt64LE(offset) : buffer.readBigUInt64BE(offset);
}

function readPrefix(filePath, length) {
  const descriptor = openSync(filePath, "r");
  try {
    const buffer = Buffer.alloc(length);
    const bytesRead = readSync(descriptor, buffer, 0, length, 0);
    return buffer.subarray(0, bytesRead);
  } finally {
    closeSync(descriptor);
  }
}

export function isMachOFile(filePath) {
  const metadata = statSync(filePath);
  if (!metadata.isFile() || metadata.size < 4) return false;

  const prefix = readPrefix(filePath, Math.min(metadata.size, 8));
  const magic = prefix.subarray(0, 4).toString("hex");
  if (thinMachOMagics.has(magic)) return true;

  const fat = fatMachOMagics.get(magic);
  if (!fat || prefix.length < 8) return false;
  const architectureCount = readUInt32(prefix, 4, fat.littleEndian);
  if (architectureCount < 1 || architectureCount > 32) return false;

  const headerSize = 8 + architectureCount * fat.archSize;
  if (headerSize > metadata.size) return false;
  const header = readPrefix(filePath, headerSize);
  for (let index = 0; index < architectureCount; index += 1) {
    const entryOffset = 8 + index * fat.archSize;
    const cpuType = readUInt32(header, entryOffset, fat.littleEndian);
    const sliceOffset = fat.archSize === 20
      ? BigInt(readUInt32(header, entryOffset + 8, fat.littleEndian))
      : readUInt64(header, entryOffset + 8, fat.littleEndian);
    const sliceSize = fat.archSize === 20
      ? BigInt(readUInt32(header, entryOffset + 12, fat.littleEndian))
      : readUInt64(header, entryOffset + 16, fat.littleEndian);
    if (
      cpuType === 0
      || sliceSize === 0n
      || sliceOffset < BigInt(headerSize)
      || sliceOffset + sliceSize > BigInt(metadata.size)
    ) {
      return false;
    }
  }
  return true;
}

export function discoverMachOFiles(rootDirectory) {
  const root = resolve(rootDirectory);
  const discovered = [];

  function visit(directory) {
    const entries = readdirSync(directory, { withFileTypes: true })
      .sort((left, right) => left.name.localeCompare(right.name));
    for (const entry of entries) {
      const candidate = join(directory, entry.name);
      if (entry.isSymbolicLink()) continue;
      if (entry.isDirectory()) {
        visit(candidate);
      } else if (entry.isFile() && isMachOFile(candidate)) {
        discovered.push(candidate);
      }
    }
  }

  if (!lstatSync(root).isDirectory()) {
    throw new Error(`Mach-O scan root is not a directory: ${root}`);
  }
  visit(root);
  return discovered;
}

function portableRelative(rootDirectory, filePath) {
  return relative(rootDirectory, filePath).split(sep).join("/");
}

export function assertNoMachOFiles(rootDirectory) {
  const discovered = discoverMachOFiles(rootDirectory);
  if (discovered.length === 0) return;
  const paths = discovered.map((filePath) => portableRelative(rootDirectory, filePath));
  throw new Error(`Mach-O code is not allowed in Resources:\n${paths.join("\n")}`);
}

function defaultRun(command, args, options = {}) {
  return execFileSync(command, args, { stdio: "inherit", ...options });
}

export function verifyCodeSignature(codePath, run = defaultRun) {
  run("codesign", ["--verify", "--deep", "--strict", "--verbose=2", codePath]);
}

export function notarizationCredentialsFromEnvironment(environment) {
  const apiValues = [
    environment.APPLE_API_ISSUER?.trim(),
    environment.APPLE_API_KEY?.trim(),
    environment.APPLE_API_KEY_PATH?.trim(),
  ];
  const appleIdValues = [
    environment.APPLE_ID?.trim(),
    environment.APPLE_PASSWORD?.trim(),
    environment.APPLE_TEAM_ID?.trim(),
  ];
  if (apiValues.every(Boolean)) {
    return {
      kind: "api-key",
      issuer: apiValues[0],
      keyId: apiValues[1],
      keyPath: apiValues[2],
    };
  }
  if (appleIdValues.every(Boolean)) {
    return {
      kind: "apple-id",
      appleId: appleIdValues[0],
      password: appleIdValues[1],
      teamId: appleIdValues[2],
    };
  }
  throw new Error(
    "Notarization credentials are incomplete. Set the full App Store Connect API-key trio or the full Apple-ID trio.",
  );
}

export function withoutTauriNotarizationCredentials(environment) {
  const filtered = { ...environment };
  for (const key of notarizationEnvironmentKeys) delete filtered[key];
  return filtered;
}

export function notarytoolCredentialArguments(credentials) {
  if (credentials.kind === "api-key") {
    return [
      "--key", credentials.keyPath,
      "--key-id", credentials.keyId,
      "--issuer", credentials.issuer,
    ];
  }
  if (credentials.kind === "apple-id") {
    return [
      "--apple-id", credentials.appleId,
      "--password", credentials.password,
      "--team-id", credentials.teamId,
    ];
  }
  throw new Error(`Unsupported notarization credential kind: ${credentials.kind}`);
}

export function notarizeAndAssessApp({
  bundlePath,
  credentials,
  createArchive,
  run = defaultRun,
}) {
  verifyCodeSignature(bundlePath, run);
  run("syspolicy_check", ["notary-submission", bundlePath]);
  const archivePath = createArchive();
  run("xcrun", [
    "notarytool", "submit", archivePath, "--wait",
    ...notarytoolCredentialArguments(credentials),
  ]);
  run("xcrun", ["stapler", "staple", bundlePath]);
  run("xcrun", ["stapler", "validate", bundlePath]);
  verifyCodeSignature(bundlePath, run);
  run("spctl", ["--assess", "--type", "execute", "--verbose=4", bundlePath]);
}
