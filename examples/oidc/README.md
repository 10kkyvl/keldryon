# Link a player through OpenID Connect

Use [the local Keycloak check](../../CONTRIBUTING.md#exercise-keycloak-sign-in) to run the full flow. It copies this directory's locked dependencies into a disposable workspace. The Rust server and player SDKs do not load these packages.

## Integrate the server-side module

The studio backend owns the confidential OIDC client and the game's [identity grant](../../docs/console.md#roles-and-tokens). Install with `npm ci --ignore-scripts` in a private copy of this directory. Use Node.js 26. Configure a single trusted issuer with discovery, an authorization code client with HTTP Basic authentication and PKCE S256, and an exact query-free callback URI. The authorization, token and key endpoints must share the issuer's origin. Use HTTPS outside the loopback fixture. Only `127.0.0.1` permits HTTP.

```js
import { studioBridge } from "./bridge.mjs";

const begin = await studioBridge({
  issuer, clientId, clientSecret, redirectUri, gameOrigin, identityToken,
});

// During the player's signed-in link request
const attempt = await begin(confirmedAccountId);
// During the callback for that same browser session
const result = await attempt.finish(callbackUrl);
```

Supply the six configuration values privately. `gameOrigin` points to the trusted Keldryon origin without a path. Take `confirmedAccountId` from the active player's authenticated session with explicit confirmation. For sign-in through an existing link, call `begin()` with no arguments.

1. Keep the attempt in a bounded server-side store tied to the initiating browser session. Redirect only that browser to `attempt.url`. Remove the attempt after five minutes or on sign-out. Use `attempt.cancel()` if the player leaves early.
2. On the callback, recover the attempt from the same session. Pass the full registered callback URL with its response query to `finish` once. Use a configured origin. Discard the attempt even on failure. Avoid logging requests, response bodies, exceptions or callback URLs.
3. Return only the resulting `provider`, `proof` and `expires_at` to that player over the game's private channel. Follow [the account guide](../../docs/auth.md#linked-identities) for `auth.link` or `auth.login_external`. The studio service never needs the player's local secret.
4. If consent is cancelled, start again only when requested. For `no_link_or_target`, let the player sign in locally and confirm a link. On provider failures, retain local sign-in. If the link reply was lost, inspect `auth.identities` before trying again.

The module uses [openid-client](https://github.com/panva/openid-client). It checks the signed ID token and derives an opaque subject from a SHA-256 digest of the JSON array `[iss, sub]`. Changing the issuer URL or the provider's subject mapping changes that identity. Preserve the original mapping across upgrades. Never fall back to matching a name or email address.
