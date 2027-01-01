//! Revalidate the waiting session after notification or revocation.
use super::*;
pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let [a, b, c] = players(g)?;
    let first = token(&b)?;
    let login = login(g, &b)?;
    let second = token(&login)?;
    let op = "notification.wait";
    let read = |t: &str, after: u64| rpc(g, op, json!({"after":after}), t);
    let notify = |sender: &Value| {
        rpc(
            g,
            "friend.request",
            json!({"player_id":b["id"]}),
            token(sender)?,
        )
    };
    g.call(op, json!({"after":0}), None, 401)?;
    deny(g, op, json!({"after":-1}), first, 400)?;
    deny(
        g,
        op,
        json!({"after":0,"recipient_id":b["id"]}),
        token(&c)?,
        400,
    )?;
    let page = thread::scope(|scope| -> Result<_> {
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = scope.spawn(move || {
            let _ = tx.send(());
            read(first, 0)
        });
        rx.recv_timeout(Duration::from_secs(2))?;
        notify(&a)?;
        pending.join().map_err(|_| anyhow!("Poll interrupted"))?
    })?;
    let cursor = page["cursor"]
        .as_u64()
        .context("Missing notification cursor")?;
    ensure!(page["reset"] == false && page["events"].as_array().is_some_and(|x| x.len() == 1));
    ensure!(page["events"][0]["id"] == cursor && page["events"][0]["sender_id"] == a["id"]);
    ensure!(read(second, 0)? == page);
    ensure!(read(token(&c)?, cursor)? == json!({"cursor":0,"reset":true,"events":[]}));
    for (t, changed) in [(second, true), (first, false)] {
        ensure!(rpc(g, "notification.ack", json!({"id":cursor}), t)?["changed"] == changed);
    }
    // A 429 establishes that all 32 permits are in use before we revoke.
    thread::scope(|scope| -> Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        for _ in 0..33 {
            let tx = tx.clone();
            scope.spawn(move || {
                let _ = tx.send(g.call_any(op, json!({"after":cursor}), Some(first), &[401, 429]));
            });
        }
        drop(tx);
        ensure!(rx.recv_timeout(Duration::from_secs(5))?? == json!({"error":"rate_limited"}));
        rpc(g, "auth.logout", json!({}), first)?;
        for _ in 0..32 {
            ensure!(rx.recv_timeout(Duration::from_secs(5))?? == json!({"error":"unauthorized"}));
        }
        Ok(())
    })?;
    notify(&c)?;
    let newer = read(second, cursor)?;
    ensure!(
        newer["events"].as_array().is_some_and(|r| r.len() == 1)
            && newer["events"][0]["sender_id"] == c["id"]
            && newer["cursor"].as_u64().is_some_and(|n| n > cursor)
    );
    s.sql(&format!(
        "INSERT INTO keldryon.notifications(recipient_id,sender_id,kind)
        SELECT {},{},'friend.request' FROM generate_series(1,62)",
        b["id"], a["id"]
    ))?;
    ensure!(read(second, cursor)?["reset"] == false);
    notify(&g.register()?)?;
    let gap = read(second, cursor)?;
    ensure!(gap["reset"] == true && gap["events"] == json!([]));
    let latest = rpc(g, "notification.list", json!({}), second)?;
    ensure!(
        latest["notifications"]
            .as_array()
            .is_some_and(|r| r.len() == 64)
            && gap["cursor"] == latest["notifications"][0]["id"]
    );
    Ok(())
}
