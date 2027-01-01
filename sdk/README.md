# Install the Keldryon SDK for Node 26

Download `keldryon-sdk.tgz` from the matching
[GitHub release](https://github.com/10kkyvl/keldryon/releases) and verify its
checksum. In your application directory, with the archive beside `package.json`,
run the following command. It adds `@keldryon/sdk` as a local dependency.
Keep the archive available for future installs.

```sh
npm install --offline --no-audit --no-fund ./keldryon-sdk.tgz
```

The package includes ES modules and TypeScript declarations. It has no runtime
dependencies. To check the installation without a server, save this example as
`check.mjs` and run `node check.mjs`. You should see `SDK ready`.

```js
import { publicClient } from "@keldryon/sdk";
import { openGuest } from "@keldryon/sdk/guest";

const client = publicClient(7350);
if (typeof client.auth.register !== "function" || typeof openGuest !== "function") {
  throw new Error("Missing SDK method");
}
console.log("SDK ready");
```

The SDK connects to a server on IPv4 loopback. Arena and guest rooms use the Node 26
WebSocket implementation. Persistent RPCs require a server with PostgreSQL.
Keep administrator keys and dedicated server tokens out of player code.

| Import | Exports |
| --- | --- |
| `@keldryon/sdk` | `publicClient`, `playerClient`, `adminClient`, `serverClient`, `RpcError` and RPC types |
| `@keldryon/sdk/arena` | `openArena`, `openActiveArena` and race types |
| `@keldryon/sdk/guest` | `openGuest`, `GuestError` and room types |
| `@keldryon/sdk/inbox` | `Inbox` |
| `@keldryon/sdk/operations` | `operations` and `scopes` |
| `@keldryon/sdk/rotation` | `rotateSecret` and `resumeRotation` |
| `@keldryon/sdk/routing` | `routedMove` |
| `@keldryon/sdk/slots` | `prepareSlot` and `loadSlot` |

See the [client guide](https://github.com/10kkyvl/keldryon/blob/main/docs/sdk.md)
for guest rooms, account sessions, retries and errors. In checkout examples,
replace `./sdk/index.ts` with `@keldryon/sdk` and use the subpaths above for helpers.

Pass an HTTPS origin such as `https://play.example.org:8443` instead of a port to public and player clients, guest rooms and active Arena connections. Configure `NODE_EXTRA_CA_CERTS` before Node starts when using a private CA. Supply a map of trusted origins to `routedMove`. An unknown owner stops the request. After a lost write inspect the returned snapshot before sending another move.
