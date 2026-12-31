use serde_json::{Value, json};
use std::{env, error::Error, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn rpc(op: &str, body: Value, token: &str) -> Result<Value> {
    let port: u16 = env::var("PORT").unwrap_or("7350".into()).parse()?;
    let url = format!("http://127.0.0.1:{port}/v1/rpc/{op}");
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .new_agent();
    let mut req = agent.post(&url);
    if !token.is_empty() {
        req = req.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = req.send_json(body)?;
    if response.status() != 200 {
        return Err("unexpected status".into());
    }
    Ok(response.body_mut().read_json()?)
}

fn main() -> Result<()> {
    let player = rpc("auth.register", json!({"name": "example_rust"}), "")?;
    let token = player["token"].as_str().ok_or("token")?;
    let id = player["id"].as_u64().ok_or("id")?;
    let save = json!({"owner_id": id, "version": 0, "data": {"level": 1}});
    rpc("profile.put", save, token)?;
    let profile = rpc("profile.get", json!({"owner_id": id}), token)?;
    rpc("auth.logout", json!({}), token)?;
    println!("level={}", profile["data"]["level"]);
    Ok(())
}
