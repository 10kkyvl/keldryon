// Node 26's default WebSocket dispatcher can repeat a 401 challenge. Perform
// exactly one HTTP upgrade and let Node's WebSocket own all framing and checks.
import { request } from "node:http";

export function upgrade(port, ticket) {
  let pending;
  let stream;
  let rejected = false;
  const dispatcher = {
    dispatch({ headers }, handler) {
      if (pending) throw new Error("Duplicate upgrade");
      pending = request({
        hostname: "127.0.0.1", port, path: "/v1/ws", agent: false,
        headers: {
          ...headers, Authorization: "Bearer " + ticket,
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
        rejected = response.statusCode === 401;
        response.destroy();
        handler.onResponseError(controller, new Error("Upgrade rejected"));
      });
      pending.once("error", error => handler.onResponseError(controller, error));
      pending.end();
      return true;
    },
  };
  const socket = new WebSocket(`ws://127.0.0.1:${port}/v1/ws`, { dispatcher });
  return {
    socket,
    rejected: () => rejected,
    destroy() {
      pending?.destroy();
      stream?.destroy();
    },
  };
}
