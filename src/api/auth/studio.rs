//! One-use proofs issued over the trusted studio backchannel after studio authentication.
use super::{ApiError, ApiResult, credential, decode, hash};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    subject: String,
    purpose: String,
    // The field is required even for login, where its value must be null.
    #[serde(deserialize_with = "Option::deserialize")]
    target_id: Option<i64>,
}

pub(in crate::api) async fn identity_proof(tx: &Transaction<'_>, input: Value) -> ApiResult {
    let request: Request = decode(input)?;
    if !(1..=128).contains(&request.subject.len())
        || !request
            .subject
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.:".contains(&c))
    {
        return Err(ApiError::bad());
    }
    let subject = hash(&request.subject);
    let account: i64 = match (request.purpose.as_str(), request.target_id) {
        ("link", Some(id @ 1..=9_007_199_254_740_991)) => id,
        ("login", None) => tx
            .query_opt(
                "SELECT account_id FROM keldryon.identity_links
             WHERE provider = 'studio' AND subject_hash = $1",
                &[&subject],
            )
            .await?
            .ok_or_else(ApiError::missing)?
            .try_get(0)?,
        _ => return Err(ApiError::bad()),
    };

    // Use the account lock for issuance, revocation and the per-account quota.
    tx.query_opt(
        "SELECT id FROM keldryon.accounts WHERE id = $1 AND NOT disabled FOR UPDATE",
        &[&account],
    )
    .await?
    .ok_or_else(ApiError::missing)?;
    let link: Option<i64> = if request.purpose == "login" {
        Some(
            tx.query_opt(
                "SELECT id FROM keldryon.identity_links
             WHERE account_id = $1 AND provider = 'studio' AND subject_hash = $2",
                &[&account, &subject],
            )
            .await?
            .ok_or_else(ApiError::missing)?
            .try_get(0)?,
        )
    } else {
        None
    };
    tx.execute(
        "DELETE FROM keldryon.studio_identity_proofs
         WHERE account_id = $1 AND expires_at <= statement_timestamp()",
        &[&account],
    )
    .await?;
    let proof = credential()?;
    let row = tx.query_opt(
        "INSERT INTO keldryon.studio_identity_proofs(proof_hash, subject_hash, account_id, link_id)
         SELECT $1, $2, $3, $4 WHERE
           (SELECT count(*) FROM keldryon.studio_identity_proofs WHERE account_id = $3) < 32
         RETURNING floor(extract(epoch FROM expires_at))::bigint",
        &[&hash(&proof), &subject, &account, &link],
    ).await?.ok_or_else(ApiError::conflict)?;
    let expires_at: i64 = row.try_get(0)?;
    Ok(json!({"provider":"studio", "proof":proof, "expires_at":expires_at}))
}
