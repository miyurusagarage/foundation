import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  assertNoMachOFiles,
  discoverMachOFiles,
  isMachOFile,
  notarizeAndAssessApp,
  notarizationCredentialsFromEnvironment,
  withoutTauriNotarizationCredentials,
} from "./macos-packaging.mjs";

function withFixture(run) {
  const directory = mkdtempSync(join(tmpdir(), "foundation-packaging-test-"));
  try {
    return run(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function writeThinMachO(filePath, magic = "cffaedfe") {
  writeFileSync(filePath, Buffer.from(`${magic}0000000000000000`, "hex"));
}

function fatMachO({ magic, littleEndian, arch64 }) {
  const entrySize = arch64 ? 32 : 20;
  const headerSize = 8 + entrySize;
  const buffer = Buffer.alloc(headerSize + 4);
  Buffer.from(magic, "hex").copy(buffer, 0);
  littleEndian ? buffer.writeUInt32LE(1, 4) : buffer.writeUInt32BE(1, 4);
  const write32 = littleEndian
    ? (value, offset) => buffer.writeUInt32LE(value, offset)
    : (value, offset) => buffer.writeUInt32BE(value, offset);
  write32(0x0100000c, 8);
  if (arch64) {
    littleEndian
      ? buffer.writeBigUInt64LE(BigInt(headerSize), 16)
      : buffer.writeBigUInt64BE(BigInt(headerSize), 16);
    littleEndian
      ? buffer.writeBigUInt64LE(4n, 24)
      : buffer.writeBigUInt64BE(4n, 24);
  } else {
    write32(headerSize, 16);
    write32(4, 20);
  }
  return buffer;
}

test("Mach-O detection accepts thin and validated fat headers", () => withFixture((directory) => {
  for (const [name, magic] of Object.entries({
    thin32be: "feedface",
    thin32le: "cefaedfe",
    thin64be: "feedfacf",
    thin64le: "cffaedfe",
  })) {
    const filePath = join(directory, name);
    writeThinMachO(filePath, magic);
    assert.equal(isMachOFile(filePath), true);
  }
  for (const fixture of [
    { magic: "cafebabe", littleEndian: false, arch64: false },
    { magic: "bebafeca", littleEndian: true, arch64: false },
    { magic: "cafebabf", littleEndian: false, arch64: true },
    { magic: "bfbafeca", littleEndian: true, arch64: true },
  ]) {
    const filePath = join(directory, fixture.magic);
    writeFileSync(filePath, fatMachO(fixture));
    assert.equal(isMachOFile(filePath), true);
  }

  const javaClass = join(directory, "Example.class");
  writeFileSync(javaClass, Buffer.from("cafebabe0000003d", "hex"));
  assert.equal(isMachOFile(javaClass), false);
}));

test("discovery is content-based, deterministic, and does not follow symlinks", () => withFixture((directory) => {
  const native = join(directory, "native");
  const outside = join(directory, "outside");
  mkdirSync(native);
  mkdirSync(outside);
  writeThinMachO(join(native, "addon.node"));
  chmodSync(join(native, "addon.node"), 0o644);
  writeThinMachO(join(native, "library.dylib"));
  chmodSync(join(native, "library.dylib"), 0o644);
  writeThinMachO(join(native, "runner"));
  chmodSync(join(native, "runner"), 0o755);
  writeFileSync(join(native, "fake.node"), "not native code\n");
  writeFileSync(join(native, "script"), "#!/bin/sh\nexit 0\n");
  chmodSync(join(native, "script"), 0o755);
  writeThinMachO(join(outside, "escaped"));
  symlinkSync(join(outside, "escaped"), join(native, "alias"));

  assert.deepEqual(
    discoverMachOFiles(native).map((filePath) => filePath.slice(native.length + 1)),
    ["addon.node", "library.dylib", "runner"],
  );
}));

test("Resources guard reports every native-code path", () => withFixture((directory) => {
  mkdirSync(join(directory, "nested"));
  writeThinMachO(join(directory, "nested", "sharp.node"));
  assert.throws(
    () => assertNoMachOFiles(directory),
    /nested\/sharp\.node/,
  );
}));

test("release verification gates submission on syspolicy_check", () => {
  const calls = [];
  const credentials = {
    kind: "apple-id",
    appleId: "developer@example.com",
    password: "secret",
    teamId: "TEAM",
  };
  notarizeAndAssessApp({
    bundlePath: "/build/Foundation.app",
    credentials,
    createArchive() {
      calls.push(["archive", []]);
      return "/build/Foundation.zip";
    },
    run(command, args) {
      calls.push([command, args]);
    },
  });
  assert.deepEqual(calls.map(([command, args]) => [command, args.slice(0, 2)]), [
    ["codesign", ["--verify", "--deep"]],
    ["syspolicy_check", ["notary-submission", "/build/Foundation.app"]],
    ["archive", []],
    ["xcrun", ["notarytool", "submit"]],
    ["xcrun", ["stapler", "staple"]],
    ["xcrun", ["stapler", "validate"]],
    ["codesign", ["--verify", "--deep"]],
    ["spctl", ["--assess", "--type"]],
  ]);

  const blockedCalls = [];
  assert.throws(() => notarizeAndAssessApp({
    bundlePath: "/build/Foundation.app",
    credentials,
    createArchive() {
      blockedCalls.push(["archive", []]);
      return "/build/Foundation.zip";
    },
    run(command, args) {
      blockedCalls.push([command, args]);
      if (command === "syspolicy_check") throw new Error("exit 70");
    },
  }), /exit 70/);
  assert.deepEqual(blockedCalls.map(([command]) => command), ["codesign", "syspolicy_check"]);
});

test("notarization credentials are validated and removed from the Tauri child", () => {
  const environment = {
    APPLE_ID: "developer@example.com",
    APPLE_PASSWORD: "app-password",
    APPLE_TEAM_ID: "TEAM",
    APPLE_SIGNING_IDENTITY: "Developer ID Application: Example (TEAM)",
  };
  assert.equal(notarizationCredentialsFromEnvironment(environment).kind, "apple-id");
  const filtered = withoutTauriNotarizationCredentials(environment);
  assert.equal(filtered.APPLE_ID, undefined);
  assert.equal(filtered.APPLE_PASSWORD, undefined);
  assert.equal(filtered.APPLE_TEAM_ID, undefined);
  assert.equal(filtered.APPLE_SIGNING_IDENTITY, environment.APPLE_SIGNING_IDENTITY);
  assert.throws(
    () => notarizationCredentialsFromEnvironment({ APPLE_ID: "partial" }),
    /incomplete/,
  );
});

test("installed syspolicy_check supports the notarization preflight", {
  skip: process.platform !== "darwin" || spawnSync("/usr/bin/syspolicy_check", ["help"]).error,
}, () => {
  execFileSync("/usr/bin/syspolicy_check", ["help", "notary-submission"], { stdio: "ignore" });
});
