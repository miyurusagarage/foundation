#!/usr/bin/env node

import { isAbsolute } from "node:path";
import process from "node:process";
import { query } from "@anthropic-ai/claude-agent-sdk";

const REQUEST_VERSION = 1;
const MAX_REQUEST_BYTES = 4 * 1024 * 1024;
const MAX_OUTPUT_BYTES = 4 * 1024 * 1024;
const MAX_DIAGNOSTIC_CHARS = 32 * 1024;
const DEFAULT_TIMEOUT_MS = 105_000;
const MAX_TIMEOUT_MS = 110_000;
const EFFORT_LEVELS = new Set(["low", "medium", "high", "xhigh", "max"]);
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
  for (const variable of CREDENTIAL_VARIABLES) delete env[variable];
  env.CLAUDE_AGENT_SDK_CLIENT_APP = "docket-model-profile/0.1";
  env.CLAUDE_CODE_DISABLE_AUTO_MEMORY = "1";
  env.NO_COLOR = "1";
  return env;
}

async function readRequest() {
  const chunks = [];
  let received = 0;
  for await (const chunk of process.stdin) {
    received += chunk.length;
    if (received > MAX_REQUEST_BYTES) throw new Error("request_limit");
    chunks.push(chunk);
  }
  if (received === 0) throw new Error("request_missing");
  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

function requiredString(value, field, maxLength = 1_000_000) {
  if (typeof value !== "string" || !value.trim() || value.length > maxLength) {
    throw new Error(`invalid_${field}`);
  }
  return value;
}

function normalizeRequest(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error("invalid_request");
  }
  if (value.version !== REQUEST_VERSION) throw new Error("invalid_version");

  const effort = value.effort ?? "high";
  if (!EFFORT_LEVELS.has(effort)) throw new Error("invalid_effort");
  const timeoutMs = Number.isInteger(value.timeoutMs) ? value.timeoutMs : DEFAULT_TIMEOUT_MS;
  if (timeoutMs < 1_000 || timeoutMs > MAX_TIMEOUT_MS) {
    throw new Error("invalid_timeout");
  }

  let responseSchema = null;
  if (value.responseSchema != null) {
    if (typeof value.responseSchema !== "object" || Array.isArray(value.responseSchema)) {
      throw new Error("invalid_response_schema");
    }
    responseSchema = value.responseSchema.schema ?? value.responseSchema;
    if (!responseSchema || typeof responseSchema !== "object" || Array.isArray(responseSchema)) {
      throw new Error("invalid_response_schema");
    }
  }

  return {
    prompt: requiredString(value.prompt, "prompt"),
    systemPrompt: requiredString(value.systemPrompt, "system_prompt"),
    model: requiredString(value.model, "model", 240),
    effort,
    responseSchema,
    timeoutMs,
  };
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
  ) return "authentication";
  if (["timed out", "timeout", "aborted"].some((needle) => normalized.includes(needle))) {
    return "timeout";
  }
  if (
    ["rate limit", "rate_limit", "usage limit", "credit balance"].some((needle) =>
      normalized.includes(needle),
    )
  ) return "rateLimit";
  if (
    ["network", "enotfound", "econnrefused", "connection failed", "could not resolve"].some(
      (needle) => normalized.includes(needle),
    )
  ) return "network";
  if (["model not found", "unknown model", "invalid model"].some((needle) => normalized.includes(needle))) {
    return "model";
  }
  if (["structured output", "json schema", "error_max_structured_output_retries"].some(
    (needle) => normalized.includes(needle),
  )) return "structuredOutput";
  if (normalized.startsWith("invalid_") || normalized.startsWith("request_")) {
    return "configuration";
  }
  return "other";
}

function writeResult(value, exitCode = 0) {
  const serialized = `${JSON.stringify(value)}\n`;
  if (Buffer.byteLength(serialized) > MAX_OUTPUT_BYTES) {
    process.stdout.write(`${JSON.stringify({ ok: false, kind: "outputLimit" })}\n`);
    process.exitCode = 1;
    return;
  }
  process.stdout.write(serialized);
  process.exitCode = exitCode;
}

async function invokeClaude(request, claudePath) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), request.timeoutMs);
  let result = null;
  let thrown = null;
  let diagnostics = "";

  try {
    const options = {
      pathToClaudeCodeExecutable: claudePath,
      model: request.model,
      effort: request.effort,
      systemPrompt: request.systemPrompt,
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
      stderr: (data) => {
        if (diagnostics.length < MAX_DIAGNOSTIC_CHARS) {
          diagnostics += String(data).slice(0, MAX_DIAGNOSTIC_CHARS - diagnostics.length);
        }
      },
    };
    if (request.responseSchema) {
      options.outputFormat = { type: "json_schema", schema: request.responseSchema };
    }

    const messages = query({ prompt: request.prompt, options });
    for await (const message of messages) {
      if (message?.type === "result") result = message;
    }
  } catch (error) {
    thrown = errorText(error);
  } finally {
    clearTimeout(timer);
  }

  if (!thrown && result?.subtype === "success" && !result?.is_error) {
    let text;
    if (request.responseSchema) {
      if (result.structured_output === undefined) {
        return { ok: false, kind: "structuredOutput" };
      }
      text = JSON.stringify(result.structured_output);
    } else {
      text = typeof result.result === "string" ? result.result : "";
    }
    if (!text.trim()) return { ok: false, kind: "emptyOutput" };
    return { ok: true, kind: "success", text };
  }

  const resultErrors = Array.isArray(result?.errors) ? result.errors.join("; ") : "";
  const resultText = typeof result?.result === "string" ? result.result : "";
  const failure = [thrown, result?.subtype, resultErrors, resultText, diagnostics]
    .filter(Boolean)
    .join("; ");
  return { ok: false, kind: classifyFailure(failure || "Claude Agent SDK invocation failed") };
}

async function main() {
  const claudePath = process.env.FOUNDATION_CLAUDE_BIN;
  if (!claudePath || !isAbsolute(claudePath)) {
    writeResult({ ok: false, kind: "configuration" }, 1);
    return;
  }

  let request;
  try {
    request = normalizeRequest(await readRequest());
  } catch (error) {
    writeResult({ ok: false, kind: classifyFailure(errorText(error)) }, 1);
    return;
  }

  const result = await invokeClaude(request, claudePath);
  writeResult(result, result.ok ? 0 : 1);
}

main().catch((error) => {
  writeResult({ ok: false, kind: classifyFailure(errorText(error)) }, 1);
});
