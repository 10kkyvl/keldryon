// Server-side example. All endpoints and credentials come from trusted configuration.
import { createHash } from "node:crypto";
import * as oidc from "openid-client";

function endpoint(value) {
  const url = new URL(value);
  const local = url.protocol === "http:" && url.hostname === "127.0.0.1";
  if ((!local && url.protocol !== "https:") || url.username || url.password || url.search || url.hash) {
    throw new Error("invalid_endpoint");
  }
  return url;
}

export async function studioBridge({ issuer, clientId, clientSecret, redirectUri, gameOrigin, identityToken }) {
  const provider = endpoint(issuer);
  const callback = endpoint(redirectUri);
  const game = endpoint(gameOrigin);
  if (!clientId || !clientSecret || !identityToken || game.pathname !== "/") {
    throw new Error("invalid_configuration");
  }

  const execute = [oidc.enableNonRepudiationChecks];
  if (provider.protocol === "http:") execute.push(oidc.allowInsecureRequests);
  const config = await oidc.discovery(provider, clientId, clientSecret,
    oidc.ClientSecretBasic(clientSecret), { execute, timeout: 5 });
  const metadata = config.serverMetadata();
  for (const name of ["authorization_endpoint", "token_endpoint", "jwks_uri"]) {
    if (endpoint(metadata[name]).origin !== provider.origin) throw new Error("unexpected_endpoint");
  }

  // Bind the returned attempt to the initiating browser session. For linking,
  // targetId must be the account the signed-in player explicitly confirmed.
  return async function begin(targetId = null) {
    if (targetId !== null && (!Number.isSafeInteger(targetId) || targetId < 1)) {
      throw new Error("invalid_target");
    }
    const verifier = oidc.randomPKCECodeVerifier();
    const state = oidc.randomState();
    const nonce = oidc.randomNonce();
    const url = oidc.buildAuthorizationUrl(config, {
      redirect_uri: callback.href, scope: "openid", response_type: "code",
      code_challenge_method: "S256", code_challenge: await oidc.calculatePKCECodeChallenge(verifier),
      state, nonce,
    });
    const deadline = performance.now() + 300_000;
    let used = false;

    async function finish(responseUrl) {
      if (used || performance.now() >= deadline) throw new Error("attempt_closed");
      used = true;
      const response = new URL(responseUrl);
      if (response.origin !== callback.origin || response.pathname !== callback.pathname ||
          response.hash || response.username || response.password) throw new Error("invalid_callback");
      let claims;
      try {
        const tokens = await oidc.authorizationCodeGrant(config, response, {
          pkceCodeVerifier: verifier, expectedState: state, expectedNonce: nonce,
        });
        claims = tokens.claims();
      } catch (error) {
        if (error instanceof oidc.AuthorizationResponseError && error.error === "access_denied") {
          throw new Error("cancelled");
        }
        throw new Error("provider_rejected");
      }
      if (!claims?.sub || claims.iss !== metadata.issuer) throw new Error("invalid_identity");
      // A subject is unique only within its issuer. Never use name or email.
      const subject = createHash("sha256").update(JSON.stringify([claims.iss, claims.sub])).digest("hex");
      const proof = await fetch(new URL("/v1/rpc/admin.identity_proof", game), {
        method: "POST", redirect: "error", signal: AbortSignal.timeout(5000),
        headers: { Authorization: "Bearer " + identityToken, "Content-Type": "application/json" },
        body: JSON.stringify({ subject, purpose: targetId === null ? "login" : "link", target_id: targetId }),
      });
      if (proof.status === 404) throw new Error("no_link_or_target");
      if (!proof.ok) throw new Error("proof_rejected");
      const { provider, proof: value, expires_at } = await proof.json();
      return { provider, proof: value, expires_at };
    }
    return { url, finish, cancel() { used = true; } };
  };
}
