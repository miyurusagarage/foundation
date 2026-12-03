import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  cpSync,
  mkdirSync,
  readdirSync,
  rmSync,
} from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { assertNoMachOFiles } from "./macos-packaging.mjs";

const scriptDirectory = dirname(fileURLToPath(import.meta.url));
const rootDirectory = resolve(scriptDirectory, "..");
const outputDirectory = join(rootDirectory, "src-tauri", "generated", "model-runtime");
const outputNodeModules = join(outputDirectory, "node_modules");
const workerScripts = [
  "claude-connection-probe.mjs",
  "claude-model-worker.mjs",
];

function copyPackage(name) {
  const source = join(rootDirectory, "node_modules", ...name.split("/"));
  const destination = join(outputNodeModules, ...name.split("/"));
  cpSync(source, destination, {
    recursive: true,
    dereference: false,
  });
}

function assertNoSymlinks(directory) {
  const visit = (current) => {
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      const candidate = join(current, entry.name);
      if (entry.isSymbolicLink()) {
        throw new Error(`Packaged model runtime contains a symlink: ${relative(directory, candidate)}`);
      }
      if (entry.isDirectory()) visit(candidate);
    }
  };
  visit(directory);
}

rmSync(outputDirectory, { recursive: true, force: true });
mkdirSync(outputNodeModules, { recursive: true });

for (const script of workerScripts) {
  copyFileSync(join(scriptDirectory, script), join(outputDirectory, script));
}
copyPackage("@anthropic-ai/claude-agent-sdk");

assertNoSymlinks(outputDirectory);
assertNoMachOFiles(outputDirectory);

const validation = `
  import { createRequire } from "node:module";
  import { pathToFileURL } from "node:url";
  const require = createRequire(${JSON.stringify(join(outputDirectory, "package.json"))});
  await import(pathToFileURL(require.resolve("@anthropic-ai/claude-agent-sdk")).href);
`;
execFileSync(process.execPath, ["--input-type=module", "--eval", validation], {
  cwd: outputDirectory,
  stdio: "inherit",
});

console.log(`Prepared native-code-free model runtime: ${outputDirectory}`);
