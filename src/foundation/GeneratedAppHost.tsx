import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties
} from "react";
import type {
  FoundationAppDescriptor,
  FoundationCapabilityGrant,
  GeneratedAppBundle,
  GeneratedAppMethod,
  GeneratedAppRequest,
  GeneratedAppRequestContext
} from "./types";
import "./foundation.css";

const CHANNEL = "foundation-app-runtime";
const PROTOCOL_VERSION = 1;
const MAX_REQUEST_BYTES = 256_000;
const READY_TIMEOUT_MS = 10_000;
const READY_PROBE_INTERVAL_MS = 500;
const HOST_REQUEST_TIMEOUT_MS = 15_000;
const RUNTIME_REQUEST_TIMEOUT_MS = 20_000;

const METHOD_CAPABILITIES: Record<GeneratedAppMethod, string> = {
  "appState.get": "foundation.state.read",
  "appState.set": "foundation.state.write",
  "docket.note.get": "docket.knowledge.read",
  "artifact.list": "foundation.artifacts.read",
  "artifact.open": "foundation.artifacts.read"
};

const GENERATED_APP_METHODS = new Set<GeneratedAppMethod>(
  Object.keys(METHOD_CAPABILITIES) as GeneratedAppMethod[]
);

type RuntimeMessage =
  | {
      channel: typeof CHANNEL;
      version: typeof PROTOCOL_VERSION;
      sessionId: string;
      type: "foundation:ready";
    }
  | {
      channel: typeof CHANNEL;
      version: typeof PROTOCOL_VERSION;
      sessionId: string;
      type: "foundation:navigate";
      route: string;
    }
  | {
      channel: typeof CHANNEL;
      version: typeof PROTOCOL_VERSION;
      sessionId: string;
      type: "foundation:request";
      request: GeneratedAppRequest;
    };

export interface GeneratedAppHostProps {
  app: FoundationAppDescriptor;
  installationId: string;
  bundle: GeneratedAppBundle;
  grants: FoundationCapabilityGrant[];
  route?: string;
  className?: string;
  onRequest?: (context: GeneratedAppRequestContext) => Promise<unknown> | unknown;
  onNavigate?: (route: string) => void;
  onReady?: () => void;
}

function createSessionId() {
  return globalThis.crypto?.randomUUID?.()
    ?? `foundation_${Date.now()}_${Math.random().toString(36).slice(2)}`;
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object"
    ? value as Record<string, unknown>
    : null;
}

function isRuntimeMessage(value: unknown, sessionId: string): value is RuntimeMessage {
  const message = record(value);
  if (
    !message
    || message.channel !== CHANNEL
    || message.version !== PROTOCOL_VERSION
    || message.sessionId !== sessionId
  ) {
    return false;
  }
  if (message.type === "foundation:ready") return true;
  if (message.type === "foundation:navigate") {
    return typeof message.route === "string" && message.route.length <= 512;
  }
  if (message.type !== "foundation:request") return false;
  const request = record(message.request);
  if (
    !request
    || typeof request.id !== "string"
    || request.id.length < 1
    || request.id.length > 128
    || typeof request.method !== "string"
    || !GENERATED_APP_METHODS.has(request.method as GeneratedAppMethod)
    || !record(request.params)
  ) {
    return false;
  }
  try {
    return JSON.stringify(request.params).length <= MAX_REQUEST_BYTES;
  } catch {
    return false;
  }
}

function serialized(value: unknown) {
  return JSON.stringify(value)
    .replaceAll("<", "\\u003c")
    .replaceAll(">", "\\u003e")
    .replaceAll("&", "\\u0026")
    .replaceAll("\u2028", "\\u2028")
    .replaceAll("\u2029", "\\u2029");
}

function runtimeScript(
  app: FoundationAppDescriptor,
  sessionId: string,
  route: string
) {
  return `
(() => {
  "use strict";
  const channel = ${serialized(CHANNEL)};
  const version = ${PROTOCOL_VERSION};
  const sessionId = ${serialized(sessionId)};
  const requestTimeoutMs = ${RUNTIME_REQUEST_TIMEOUT_MS};
  const pending = new Map();
  let sequence = 0;
  let context = Object.freeze({
    app: ${serialized({
      id: app.id,
      name: app.name,
      version: app.version,
      releaseId: app.releaseId
    })},
    route: ${serialized(route)}
  });

  function post(type, payload = {}) {
    window.parent.postMessage({ channel, version, sessionId, type, ...payload }, "*");
  }

  function announceReady() {
    if (document.readyState === "loading") return;
    post("foundation:ready");
  }

  function request(method, params = {}) {
    const id = "request_" + Date.now() + "_" + (++sequence);
    return new Promise((resolve, reject) => {
      const timeoutId = window.setTimeout(() => {
        pending.delete(id);
        reject(new Error("Foundation request timed out."));
      }, requestTimeoutMs);
      pending.set(id, { resolve, reject, timeoutId });
      try {
        post("foundation:request", { request: { id, method, params } });
      } catch (error) {
        window.clearTimeout(timeoutId);
        pending.delete(id);
        reject(error instanceof Error ? error : new Error("Foundation request failed."));
      }
    });
  }

  window.addEventListener("message", (event) => {
    const message = event.data;
    if (
      event.source !== window.parent
      || !message
      || message.channel !== channel
      || message.version !== version
      || message.sessionId !== sessionId
    ) return;

    if (message.type === "foundation:connect") {
      announceReady();
      return;
    }
    if (message.type === "foundation:context") {
      context = Object.freeze({ ...context, ...message.context });
      window.dispatchEvent(new CustomEvent("foundation:context", { detail: context }));
      return;
    }
    if (message.type !== "foundation:response" || typeof message.requestId !== "string") return;
    const waiter = pending.get(message.requestId);
    if (!waiter) return;
    pending.delete(message.requestId);
    window.clearTimeout(waiter.timeoutId);
    if (message.ok) waiter.resolve(message.result);
    else waiter.reject(new Error(typeof message.error === "string" ? message.error : "Foundation request failed."));
  });

  window.addEventListener("pagehide", () => {
    for (const waiter of pending.values()) window.clearTimeout(waiter.timeoutId);
    pending.clear();
  }, { once: true });

  const api = Object.freeze({
    request,
    navigate(route) {
      if (typeof route !== "string" || route.length > 512) {
        throw new Error("Foundation routes must be strings shorter than 513 characters.");
      }
      post("foundation:navigate", { route });
    },
    getContext() {
      return context;
    }
  });

  Object.defineProperty(window, "foundation", {
    value: api,
    configurable: false,
    enumerable: true,
    writable: false
  });

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", announceReady, { once: true });
  } else {
    announceReady();
  }
})();
`;
}

function buildSourceDocument(
  app: FoundationAppDescriptor,
  bundle: GeneratedAppBundle,
  sessionId: string,
  route: string
) {
  const script = runtimeScript(app, sessionId, route);
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <meta name="referrer" content="no-referrer">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; media-src data: blob:; font-src data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'">
    <title>${app.name.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;")}</title>
    <script>${script.replaceAll("</script", "<\\/script")}</script>
    <style>
      html, body { margin: 0; min-height: 100%; }
      ${bundle.css ?? ""}
    </style>
  </head>
  <body>
    ${bundle.html}
    ${bundle.javascript ? `<script>${bundle.javascript.replaceAll("</script", "<\\/script")}</script>` : ""}
  </body>
</html>`;
}

function capabilityGranted(
  method: GeneratedAppMethod,
  grants: FoundationCapabilityGrant[]
) {
  const required = METHOD_CAPABILITIES[method];
  return grants.some((grant) => grant.id === required);
}

function hostStyle(app: FoundationAppDescriptor) {
  return {
    "--foundation-app-accent": app.theme.accent
  } as CSSProperties;
}

type RuntimeStatus = "loading" | "ready" | "failed";

interface PendingHostRequest {
  frameWindow: Window;
  sessionId: string;
  timeoutId: number;
}

export function GeneratedAppHost({
  app,
  installationId,
  bundle,
  grants,
  route = "/",
  className = "",
  onRequest,
  onNavigate,
  onReady
}: GeneratedAppHostProps) {
  const frameRef = useRef<HTMLIFrameElement>(null);
  const pendingRequests = useRef(new Map<string, PendingHostRequest>());
  const readySession = useRef<string | null>(null);
  const readyTimers = useRef<{
    sessionId: string;
    timeoutId: number;
    probeId: number;
  } | null>(null);
  const [runtimeAttempt, setRuntimeAttempt] = useState(0);
  const runtime = useMemo(
    () => {
      const sessionId = createSessionId();
      return {
        sessionId,
        sourceDocument: buildSourceDocument(app, bundle, sessionId, route)
      };
    },
    // Routes are context updates. Keeping them out of this dependency list is what
    // prevents in-app navigation from destroying the iframe's local state.
    [
      app.id,
      app.name,
      app.releaseId,
      app.version,
      bundle.css,
      bundle.html,
      bundle.javascript,
      installationId,
      runtimeAttempt
    ]
  );
  const { sessionId, sourceDocument } = runtime;
  const [runtimeState, setRuntimeState] = useState<{
    sessionId: string;
    status: RuntimeStatus;
  }>(() => ({ sessionId, status: "loading" }));
  const runtimeStatus = runtimeState.sessionId === sessionId
    ? runtimeState.status
    : "loading";

  const clearReadyTimers = useCallback(() => {
    const timers = readyTimers.current;
    if (!timers) return;
    window.clearTimeout(timers.timeoutId);
    window.clearInterval(timers.probeId);
    readyTimers.current = null;
  }, []);

  const clearPendingRequests = useCallback(() => {
    for (const pending of pendingRequests.current.values()) {
      window.clearTimeout(pending.timeoutId);
    }
    pendingRequests.current.clear();
  }, []);

  useEffect(() => {
    readySession.current = null;
    clearReadyTimers();
    clearPendingRequests();
    setRuntimeState({ sessionId, status: "loading" });

    const connect = () => {
      frameRef.current?.contentWindow?.postMessage({
        channel: CHANNEL,
        version: PROTOCOL_VERSION,
        sessionId,
        type: "foundation:connect"
      }, "*");
    };
    connect();

    const probeId = window.setInterval(connect, READY_PROBE_INTERVAL_MS);
    const timeoutId = window.setTimeout(() => {
      const timers = readyTimers.current;
      if (!timers || timers.sessionId !== sessionId) return;
      window.clearInterval(timers.probeId);
      readyTimers.current = null;
      if (readySession.current !== sessionId) {
        setRuntimeState({ sessionId, status: "failed" });
      }
    }, READY_TIMEOUT_MS);
    readyTimers.current = { sessionId, timeoutId, probeId };

    return () => {
      if (readyTimers.current?.sessionId === sessionId) clearReadyTimers();
      clearPendingRequests();
    };
  }, [clearPendingRequests, clearReadyTimers, sessionId]);

  useEffect(() => {
    const receive = (event: MessageEvent<unknown>) => {
      const frameWindow = frameRef.current?.contentWindow;
      if (!frameWindow || event.source !== frameWindow) return;
      if (!isRuntimeMessage(event.data, sessionId)) return;

      const message = event.data;
      if (message.type === "foundation:ready") {
        if (readySession.current === sessionId) return;
        readySession.current = sessionId;
        clearReadyTimers();
        setRuntimeState({ sessionId, status: "ready" });
        onReady?.();
        return;
      }
      if (message.type === "foundation:navigate") {
        onNavigate?.(message.route);
        return;
      }

      const { request } = message;
      if (pendingRequests.current.has(request.id)) return;

      const respond = (
        ok: boolean,
        value: { result?: unknown; error?: string }
      ) => {
        const pending = pendingRequests.current.get(request.id);
        if (!pending || pending !== hostRequest) return;
        window.clearTimeout(pending.timeoutId);
        pendingRequests.current.delete(request.id);
        if (
          pending.sessionId !== sessionId
          || pending.frameWindow !== frameRef.current?.contentWindow
        ) return;

        const response = {
          channel: CHANNEL,
          version: PROTOCOL_VERSION,
          sessionId,
          type: "foundation:response",
          requestId: request.id,
          ok,
          ...value
        };
        try {
          frameWindow.postMessage(response, "*");
        } catch {
          if (!ok) return;
          frameWindow.postMessage({
            channel: CHANNEL,
            version: PROTOCOL_VERSION,
            sessionId,
            type: "foundation:response",
            requestId: request.id,
            ok: false,
            error: "The Foundation response could not be delivered."
          }, "*");
        }
      };

      const hostRequest: PendingHostRequest = {
        frameWindow,
        sessionId,
        timeoutId: 0
      };
      hostRequest.timeoutId = window.setTimeout(() => {
        respond(false, { error: "Foundation request timed out." });
      }, HOST_REQUEST_TIMEOUT_MS);
      pendingRequests.current.set(request.id, hostRequest);

      if (!capabilityGranted(request.method, grants)) {
        respond(false, {
          error: `This app was not granted ${METHOD_CAPABILITIES[request.method]}.`
        });
        return;
      }
      if (!onRequest) {
        respond(false, { error: "This Foundation capability is not connected." });
        return;
      }

      void Promise.resolve()
        .then(() => onRequest({
          appId: app.id,
          installationId,
          sessionId,
          grants,
          request
        }))
        .then((result) => respond(true, { result }))
        .catch((error) => respond(false, {
          error: error instanceof Error ? error.message : "Foundation request failed."
        }));
    };

    window.addEventListener("message", receive);
    return () => window.removeEventListener("message", receive);
  }, [
    app.id,
    clearReadyTimers,
    grants,
    installationId,
    onNavigate,
    onReady,
    onRequest,
    sessionId
  ]);

  useEffect(() => {
    const frameWindow = frameRef.current?.contentWindow;
    if (!frameWindow || runtimeStatus !== "ready") return;
    frameWindow.postMessage({
      channel: CHANNEL,
      version: PROTOCOL_VERSION,
      sessionId,
      type: "foundation:context",
      context: {
        route,
        theme: app.theme
      }
    }, "*");
  }, [app.theme, route, runtimeStatus, sessionId]);

  return (
    <div
      className={`generatedAppHost ${runtimeStatus} ${className}`.trim()}
      style={hostStyle(app)}
    >
      {runtimeStatus === "loading" ? (
        <div className="generatedAppLoading" role="status">
          <span />
          Opening {app.name}…
        </div>
      ) : null}
      {runtimeStatus === "failed" ? (
        <div className="generatedAppFailure" role="alert">
          <strong>{app.name} didn’t start</strong>
          <span>The app did not finish connecting to Docket.</span>
          <button type="button" onClick={() => setRuntimeAttempt((attempt) => attempt + 1)}>
            Try again
          </button>
        </div>
      ) : null}
      <iframe
        key={sessionId}
        ref={frameRef}
        className="generatedAppFrame"
        title={app.name}
        sandbox="allow-scripts"
        referrerPolicy="no-referrer"
        srcDoc={sourceDocument}
      />
    </div>
  );
}

declare global {
  interface Window {
    foundation?: Readonly<{
      request: (method: GeneratedAppMethod, params?: Record<string, unknown>) => Promise<unknown>;
      navigate: (route: string) => void;
      getContext: () => {
        app: { id: string; name: string; version: string; releaseId?: string };
        route: string;
      };
    }>;
  }
}
