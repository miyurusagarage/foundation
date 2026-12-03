#!/usr/bin/env node

import process from "node:process";
import { query } from "@anthropic-ai/claude-agent-sdk";

const PROBE_TIMEOUT_MS = 30_000;
const CREDENTIAL_VARIABLES = [
  "ANTHROPIC_API_KEY",
  "ANTHROPIC_AUTH_TOKEN",
  "ANTHROPIC_AWS_WORKSPACE_ID",
  "ANTHROPIC_BASE_URL",
  "CLAUDE_CODE_OAUTH_TOKEN",
  "CLAUDE_CODE_USE_ANTHROPIC_AWS",
  "CLAUDE_CODE_USE_BEDROCK",
  "CLAUDE_CODE_USE_VERTEX",
  "CLAUDE_CODE_USE_FOUNDRY",
];

function cleanEnvironment() {
  const env = { ...process.env };
  for (const variable of CREDENTIAL_VARIABLES) {
    delete env[variable];
  }
  env.CLAUDE_AGENT_SDK_CLIENT_APP = "docket-connection-probe/0.1";
  env.CLAUDE_CODE_DISABLE_AUTO_MEMORY = "1";
  env.NO_COLOR = "1";
  return env;
}

function errorText(error) {
  return error instanceof Error ? error.message : String(error);
}

function classifyFailure(text) {
  const normalized = text.toLowerCase();
  if (
    [
      "oauth access token has been revoked",
      "invalid_grant",
      "unauthorized",
      "not authenticated",
      "authentication_error",
      "status code 401",
      "401 oauth",
    ].some((needle) => normalized.includes(needle))
  ) {
    return "authentication";
  }
  if (["timed out", "timeout", "aborted"].some((needle) => normalized.includes(needle))) {
    return "timeout";
  }
  if (
    ["network", "enotfound", "econnrefused", "connection failed", "could not resolve"].some(
      (needle) => normalized.includes(needle),
    )
  ) {
    return "network";
  }
  return "other";
}

async function main() {
  const claudePath = process.env.FOUNDATION_CLAUDE_BIN;
  if (!claudePath) {
    process.stdout.write(`${JSON.stringify({ ok: false, kind: "configuration" })}\n`);
    process.exitCode = 1;
    return;
  }

  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), PROBE_TIMEOUT_MS);
  let result = null;
  let failure = null;

  try {
    const messages = query({
      prompt: "Reply with exactly FOUNDATION_OK and do nothing else.",
      options: {
        pathToClaudeCodeExecutable: claudePath,
        model: "claude-opus-4-8",
        effort: "low",
        tools: [],
        allowedTools: [],
        permissionMode: "dontAsk",
        settingSources: [],
        skills: [],
        mcpServers: {},
        strictMcpConfig: true,
        persistSession: false,
        includePartialMessages: false,
        maxTurns: 1,
        abortController: controller,
        env: cleanEnvironment(),
        stderr: () => {},
      },
    });

    for await (const message of messages) {
      if (message?.type === "result") {
        result = message;
      }
    }
  } catch (error) {
    failure = errorText(error);
  } finally {
    clearTimeout(timeout);
  }

  if (!failure && result?.subtype === "success" && !result?.is_error) {
    process.stdout.write(`${JSON.stringify({ ok: true, kind: "verified" })}\n`);
    return;
  }

  const resultErrors = Array.isArray(result?.errors) ? result.errors.join("; ") : "";
  const resultText = typeof result?.result === "string" ? result.result : "";
  const kind = classifyFailure(
    failure || resultErrors || resultText || "Claude Agent SDK probe failed",
  );
  process.stdout.write(`${JSON.stringify({ ok: false, kind })}\n`);
  process.exitCode = 1;
}

main().catch((error) => {
  process.stdout.write(
    `${JSON.stringify({ ok: false, kind: classifyFailure(errorText(error)) })}\n`,
  );
  process.exitCode = 1;
});
