// Node 26's default WebSocket dispatcher can repeat a 401 challenge. Perform
// exactly one HTTP upgrade and let Node's WebSocket own all framing and checks.
import { request } from "node:http";
import { request as secureRequest } from "node:https";

export function upgrade(port, ticket, version = 1, after) {
  const path = version === 2 ? "/v2/ws" : "/v1/ws";
  const authorization = after === undefined
    ? { Authorization: "Bearer " + ticket }
    : { Authorization: "Resume " + ticket, "X-Keldryon-After": String(after) };
  return connect(port, path, authorization);
}

export function arenaUpgrade(port, token, match) {
  const headers = { Authorization: "Bearer " + token };
  if (match !== undefined) headers["X-Keldryon-Match"] = String(match);
  return connect(port, "/arena", headers);
}

function connect(port, path, authorization) {
  const remote = typeof port === "string";
  const url = new URL(path, remote ? port : "http://127.0.0.1:" + port);
  if (remote && url.protocol !== "https:") throw new Error("Invalid origin");
  let pending;
  let stream;
  let status;
  const dispatcher = {
    dispatch({ headers }, handler) {
      if (pending) throw new Error("Duplicate upgrade");
      pending = (remote ? secureRequest : request)(url, {
        agent: false,
        headers: {
          ...headers, ...authorization,
          Connection: "Upgrade", Upgrade: "websocket",
        },
      });
      const controller = {
        abort() { pending.destroy(); },
      };
      handler.onRequestStart(controller, null);
      pending.once("upgrade", (response, socket, head) => {
        stream = socket;
        controller.rawHeaders = response.rawHeaders.map(value => Buffer.from(value));
        if (head.length) socket.unshift(head);
        handler.onRequestUpgrade(controller, response.statusCode, response.headers, socket);
      });
      pending.once("response", response => {
        status = response.statusCode;
        response.destroy();
        handler.onResponseError(controller, new Error("Upgrade rejected"));
      });
      pending.once("error", error => handler.onResponseError(controller, error));
      pending.end();
      return true;
    },
  };
  const socket = new WebSocket(url.href.replace(/^http/, "ws"), { dispatcher });
  return {
    socket,
    status: () => status,
    destroy() {
      pending?.destroy();
      stream?.destroy();
    },
  };
}
