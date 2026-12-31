use super::{ApiError, ApiResult, decode, hash, issue, session, unauthorized, verify_secret};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::SystemTime;
use tokio_postgres::Transaction;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct External {
    provider: String,
    proof: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    provider: String,
    proof: String,
    secret: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unlink {
    id: i64,
    secret: String,
}

struct Verified {
    subject_hash: Vec<u8>,
    issued_at: SystemTime,
    expires_at: SystemTime,
}

impl Verified {
    fn from_row(row: tokio_postgres::Row) -> Result<Self, ApiError> {
        Ok(Self {
            subject_hash: row.try_get(0)?,
            issued_at: row.try_get(1)?,
            expires_at: row.try_get(2)?,
        })
    }
}

trait Provider {
    async fn verify(
        tx: &Transaction<'_>,
        proof: &str,
        target: Option<i64>,
    ) -> Result<Verified, ApiError>;
}

struct TestProvider;

impl Provider for TestProvider {
    async fn verify(
        tx: &Transaction<'_>,
        proof: &str,
        target: Option<i64>,
    ) -> Result<Verified, ApiError> {
        // The fixture supplies the subject and purpose. Consume only on successful commit.
        let row = tx
            .query_opt(
                "DELETE FROM keldryon.test_identity_proofs
             WHERE proof_hash = $1 AND target_id IS NOT DISTINCT FROM $2
               AND issued_at <= clock_timestamp() AND expires_at > clock_timestamp()
             RETURNING subject_hash, issued_at, expires_at",
                &[&hash(proof), &target],
            )
            .await?
            .ok_or_else(unauthorized)?;
        Verified::from_row(row)
    }
}

struct StudioProvider;

impl Provider for StudioProvider {
    async fn verify(
        tx: &Transaction<'_>,
        proof: &str,
        target: Option<i64>,
    ) -> Result<Verified, ApiError> {
        let digest = hash(proof);
        // Unlink cascades to login proofs. Always lock the account before the proof.
        // For linking, session() already holds this lock.
        let account: i64 = match target {
            Some(id) => id,
            None => tx
                .query_opt(
                    "SELECT id FROM keldryon.accounts WHERE NOT disabled AND id =
                 (SELECT account_id FROM keldryon.studio_identity_proofs
                  WHERE proof_hash = $1 AND link_id IS NOT NULL) FOR UPDATE",
                    &[&digest],
                )
                .await?
                .ok_or_else(unauthorized)?
                .try_get(0)?,
        };
        let row = tx
            .query_opt(
                "DELETE FROM keldryon.studio_identity_proofs
             WHERE proof_hash = $1 AND account_id = $2 AND (link_id IS NULL) = $3
               AND issued_at <= clock_timestamp() AND expires_at > clock_timestamp()
             RETURNING subject_hash, issued_at, expires_at",
                &[&digest, &account, &target.is_some()],
            )
            .await?
            .ok_or_else(unauthorized)?;
        Verified::from_row(row)
    }
}

async fn verify(
    tx: &Transaction<'_>,
    provider: &str,
    proof: &str,
    target: Option<i64>,
) -> Result<Verified, ApiError> {
    match provider {
        "test" => TestProvider::verify(tx, proof, target).await,
        "studio" => StudioProvider::verify(tx, proof, target).await,
        _ => Err(unauthorized()),
    }
}

async fn login(tx: &Transaction<'_>, external: External) -> ApiResult {
    let verified = verify(tx, &external.provider, &external.proof, None).await?;
    let account = tx
        .query_opt(
            "SELECT id, name FROM keldryon.accounts WHERE NOT disabled AND id =
         (SELECT account_id FROM keldryon.identity_links WHERE provider = $1 AND subject_hash = $2)
         FOR UPDATE",
            &[&external.provider, &verified.subject_hash],
        )
        .await?
        .ok_or_else(unauthorized)?;
    let id: i64 = account.try_get(0)?;
    let name: String = account.try_get(1)?;
    // A wait for the account can span unlink, relink or proof expiry.
    let link = tx
        .query_opt(
            "SELECT id FROM keldryon.identity_links
         WHERE account_id = $1 AND provider = $2 AND subject_hash = $3
           AND linked_at <= $4 AND clock_timestamp() < $5",
            &[
                &id,
                &external.provider,
                &verified.subject_hash,
                &verified.issued_at,
                &verified.expires_at,
            ],
        )
        .await?
        .ok_or_else(unauthorized)?;
    issue(tx, id, &name, Some(link.try_get(0)?)).await
}

async fn link(tx: &Transaction<'_>, token: Option<&str>, request: Link) -> ApiResult {
    let current = session(tx, token, true).await?;
    let account = current.account_id;
    verify_secret(tx, account, &request.secret).await?;
    let verified = verify(tx, &request.provider, &request.proof, Some(account)).await?;
    let row = tx
        .query_opt(
            "INSERT INTO keldryon.identity_links(account_id, provider, subject_hash)
         SELECT $1, $2, $3 WHERE clock_timestamp() < $4 AND
         (SELECT count(*) FROM keldryon.identity_links WHERE account_id = $1) < 8
         RETURNING id",
            &[
                &account,
                &request.provider,
                &verified.subject_hash,
                &verified.expires_at,
            ],
        )
        .await?
        .ok_or_else(ApiError::conflict)?;
    let id: i64 = row.try_get(0)?;
    Ok(json!({"id": id, "provider": request.provider}))
}

pub(super) async fn handle(
    tx: &Transaction<'_>,
    token: Option<&str>,
    op: &str,
    input: Value,
) -> ApiResult {
    match op {
        "auth.login_external" => login(tx, decode(input)?).await,
        "auth.link" => link(tx, token, decode(input)?).await,
        "auth.unlink" => {
            let current = session(tx, token, true).await?;
            let request: Unlink = decode(input)?;
            verify_secret(tx, current.account_id, &request.secret).await?;
            if !(1..=9_007_199_254_740_991).contains(&request.id) {
                return Err(ApiError::bad());
            }
            // The required local secret has no link ID and cannot be removed.
            let deleted = tx
                .execute(
                    "DELETE FROM keldryon.identity_links WHERE account_id = $1 AND id = $2",
                    &[&current.account_id, &request.id],
                )
                .await?;
            Ok(json!({"unlinked": deleted == 1}))
        }
        "auth.identities" => {
            let current = session(tx, token, false).await?;
            decode::<super::Empty>(input)?;
            let rows = tx.query(
                "SELECT id, provider FROM keldryon.identity_links WHERE account_id = $1 ORDER BY id",
                &[&current.account_id],
            ).await?;
            let mut links = Vec::with_capacity(rows.len());
            for row in rows {
                let id: i64 = row.try_get(0)?;
                let provider: String = row.try_get(1)?;
                links.push(json!({"id": id, "provider": provider}));
            }
            Ok(json!({"links": links}))
        }
        _ => Err(ApiError::missing()),
    }
}
