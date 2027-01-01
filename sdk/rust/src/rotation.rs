//! Recoverable rotation for one account. Serialize changes per account and
//! persist the entire record atomically in protected storage.
use crate::{
    AuthLoginInput, AuthRegisterOutput, AuthRotateBeginInput, AuthRotateConfirmInput, Error, Https,
    is_hex,
};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingRotation {
    pub current: AuthRegisterOutput,
    pub next: String,
    pub expires_at: i64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Credentials {
    Current(AuthRegisterOutput),
    Pending(PendingRotation),
}

pub struct Rotation {
    pub account: AuthRegisterOutput,
    /// False when the proposal was inactive and only the previous secret worked.
    pub changed: bool,
}

redact!(PendingRotation);
redact!(Credentials);
redact!(Rotation);

fn denied(e: Error) -> bool {
    e.status == 401 && e.code == "unauthorized"
}

/// Begin a change. The callback must return success only after a durable,
/// atomic write. A storage failure before confirmation leaves the old secret valid.
pub fn rotate_secret(
    port: u16,
    current: &AuthRegisterOutput,
    save: impl FnMut(&Credentials) -> io::Result<()>,
) -> Result<Rotation, Error> {
    Https::loopback(port)?.rotate_secret(current, save)
}

impl Https {
    /// Begin a change and save the proposal before confirmation.
    pub fn rotate_secret(
        &self,
        current: &AuthRegisterOutput,
        mut save: impl FnMut(&Credentials) -> io::Result<()>,
    ) -> Result<Rotation, Error> {
        let client = self.player(&current.token)?;
        let proposal = client.auth_rotate_begin(&AuthRotateBeginInput {
            secret: current.secret.clone(),
        })?;
        if proposal.id != current.id
            || proposal.name != current.name
            || !is_hex(&proposal.secret, 64)
            || proposal.secret == current.secret
        {
            return Err(Error::new(200, "invalid_response"));
        }
        let pending = PendingRotation {
            current: current.clone(),
            next: proposal.secret,
            expires_at: proposal.expires_at,
        };
        save(&Credentials::Pending(pending.clone())).map_err(|_| Error::local("storage"))?;
        self.resume_rotation(&pending, save)
    }
}

/// Resume exactly one saved proposal. On any error keep the last stored record.
/// Only a 401 unauthorized permits fallback from confirmation to login with
/// the proposed secret, then to login with the previous secret.
pub fn resume_rotation(
    port: u16,
    pending: &PendingRotation,
    save: impl FnMut(&Credentials) -> io::Result<()>,
) -> Result<Rotation, Error> {
    Https::loopback(port)?.resume_rotation(pending, save)
}

impl Https {
    /// Resume one saved proposal on the same trusted origin.
    pub fn resume_rotation(
        &self,
        pending: &PendingRotation,
        mut save: impl FnMut(&Credentials) -> io::Result<()>,
    ) -> Result<Rotation, Error> {
        let current = &pending.current;
        let client = self.player(&current.token)?;
        let confirm = client.auth_rotate_confirm(&AuthRotateConfirmInput {
            secret: pending.next.clone(),
        });
        let (id, name, token, changed) = match confirm {
            Ok(result) => (result.id, result.name, result.token, true),
            Err(error) if denied(error) => {
                let public = self.public()?;
                let login = |secret: &str| {
                    public.auth_login(&AuthLoginInput {
                        name: current.name.clone(),
                        secret: secret.to_owned(),
                    })
                };
                let (result, changed) = match login(&pending.next) {
                    Ok(result) => (result, true),
                    Err(error) if denied(error) => (login(&current.secret)?, false),
                    Err(error) => return Err(error),
                };
                (result.id, result.name, result.token, changed)
            }
            Err(error) => return Err(error),
        };
        if id != current.id || name != current.name || !is_hex(&token, 64) {
            return Err(Error::new(200, "invalid_response"));
        }
        let account = AuthRegisterOutput {
            id,
            name,
            token,
            secret: if changed {
                pending.next.clone()
            } else {
                current.secret.clone()
            },
        };
        save(&Credentials::Current(account.clone())).map_err(|_| Error::local("storage"))?;
        Ok(Rotation { account, changed })
    }
}
