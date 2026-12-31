import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";
import { GuestError, openGuest } from "./guest.ts";

const fails = code => error => error instanceof GuestError && error.code === code;
const room = "b".repeat(32);

async function listen(t, upgrade) {
  let issued = 0;
  const sockets = new Set();
  const server = createServer((req, res) => {
    assert.ok(req.url === "/v1/guest" && req.method === "POST" && !req.headers.authorization);
    req.resume();
    res.writeHead(201);
    res.end((++issued).toString(16).padStart(32, "0"));
  });
  server.on("upgrade", (req, socket) => {
    assert.ok(req.url === "/v1/ws" && req.method === "GET");
    assert.ok(req.headers.authorization === "Bearer " + issued.toString(16).padStart(32, "0"));
    sockets.add(socket);
    socket.on("error", () => socket.destroy());
    socket.once("close", () => sockets.delete(socket));
    upgrade(req, socket, issued);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    for (const socket of sockets) socket.destroy();
    return server[Symbol.asyncDispose]();
  });
  return server.address().port;
}

function text(packet) {
  const raw = Buffer.from(JSON.stringify(packet));
  assert.ok(raw.length < 126);
  return Buffer.concat([Buffer.from([129, raw.length]), raw]);
}

function accept(req, socket, id) {
  const digest = createHash("sha1").update(req.headers["sec-websocket-key"])
    .update("258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
  socket.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n" +
    "Connection: Upgrade\r\nSec-WebSocket-Accept: " + digest + "\r\n\r\n");
  socket.write(text({ event: "hello", id }));
}

test("one request per ticket, 401 and 4001 are distinct, fresh identity on reconnect", async t => {
  let calls = 0;
  let peer;
  const port = await listen(t, (req, socket, id) => {
    calls++;
    if (id === 1) {
      socket.end("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
    } else {
      accept(req, socket, id);
      socket.once("data", () => socket.end(Buffer.from([136, 2, 3, 232])));
      peer = socket;
    }
  });
  await assert.rejects(openGuest(port), fails("invalid_ticket"));
  assert.equal(calls, 1);
  const old = await openGuest(port);
  const next = old.next();
  peer.write(Buffer.from([136, 2, 15, 161])); // 4001
  await assert.rejects(next, fails("session_expired"));
  await old.close();
  const fresh = await openGuest(port);
  assert.notEqual(fresh.id, old.id);
  let ws;
  const close = WebSocket.prototype.close;
  t.mock.method(WebSocket.prototype, "close", function (...args) {
    ws = this;
    return close.apply(this, args);
  });
  await Promise.all([fresh.close(), fresh.close()]);
  assert.equal(WebSocket.prototype.close.mock.callCount(), 1);
  for (const key of ["onmessage", "onerror", "onclose"]) assert.equal(ws[key], null);
  assert.equal(calls, 3);
});

test("no event from a departed room can be consumed after left", async t => {
  let peer;
  const port = await listen(t, (req, socket, id) => {
    accept(req, socket, id);
    peer = socket;
  });
  const guest = await openGuest(port);
  peer.write(text({ event: "joined", room }));
  assert.equal((await guest.next()).event, "joined");
  peer.write(text({ event: "left" }));
  assert.equal((await guest.next()).event, "left");
  peer.write(text({ event: "message", room, from: 2, text: "late" }));
  await assert.rejects(guest.next(), fails("invalid_response"));
  await guest.close();
});

test("an upgrade redirect cannot forward the ticket or start a second request", async t => {
  let calls = 0;
  const port = await listen(t, (_, socket) => {
    calls++;
    socket.end("HTTP/1.1 307 Temporary Redirect\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n");
  });
  await assert.rejects(openGuest(port), fails("transport"));
  assert.equal(calls, 1);
});

test("the seventeenth unread event ends the connection", async t => {
  let peer;
  const port = await listen(t, (req, socket, id) => {
    accept(req, socket, id);
    peer = socket;
  });
  const guest = await openGuest(port);
  const stopped = once(peer, "end", { signal: AbortSignal.timeout(2000) });
  peer.write(Buffer.concat(Array.from({ length: 17 }, () => text({ event: "left" }))));
  await stopped;
  await assert.rejects(guest.next(), fails("overflow"));
  await guest.close();
});
