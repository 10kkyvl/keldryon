//! Helpers shared by deterministic season, bracket and spectator drills.
use super::*;
use crate::game::Game;
use serde_json::{Value, json};

pub(super) struct Competition {
    pub cluster: Cluster,
    pub env: Env,
    binary: PathBuf,
}

impl Competition {
    pub fn new(root: &Path, args: &[String]) -> Result<Self> {
        ensure!(args.is_empty(), "pass no arguments to competition drills");
        Self::using(game::binary(root))
    }
    pub fn using(binary: PathBuf) -> Result<Self> {
        let cluster = new_cluster()?;
        let env = create_database(&cluster, "competition")?;
        game::migrate(&binary, &env)?;
        Ok(Self {
            cluster,
            env,
            binary,
        })
    }
    pub fn migrate(&self) -> Result<()> {
        game::migrate(&self.binary, &self.env)
    }
    pub fn start(&self) -> Result<Game> {
        Game::start(&self.binary, &self.env)
    }
    pub fn sql(&self, q: &str) -> Result<String> {
        self.cluster.sql_as("competition", ROLE, q)
    }
    pub fn while_blocked(
        &self,
        lock: String,
        advance: String,
        request: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        crate::pg::while_blocked(|query| self.sql(query), 5, &lock, &advance, request)
    }
}

pub(super) fn get(g: &Game, op: &str, body: Value, t: &str) -> Result<Value> {
    g.call(op, body, Some(t), 200)
}

pub(super) fn players<const N: usize>(g: &Game) -> Result<[Value; N]> {
    let data = (0..N).map(|_| g.register()).collect::<Result<Vec<_>>>()?;
    data.try_into().map_err(|_| anyhow!("invalid player count"))
}

pub(super) fn login(g: &Game, p: &Value) -> Result<Value> {
    g.call(
        "auth.login",
        json!({"name":p["name"],"secret":p["secret"]}),
        None,
        200,
    )
}

pub(super) fn reservation(policy: &Value, id: &str) -> Value {
    json!({"revision":policy["revision"],"period":policy["period"],"request_id":id,"expected_cents":550,
        "allocation":{"plan":"shared","units":1,"storage_gib":0,"egress_gib":0,"backup_gib":0,"ha":false}})
}

pub(super) fn rows<'a>(v: &'a Value, k: &str) -> Result<&'a Vec<Value>> {
    v[k].as_array()
        .with_context(|| format!("missing {k} array"))
}
