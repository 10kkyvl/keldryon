//! Empty-project budget, monthly rollover and concurrent admission.
use super::*;

fn shared() -> Value {
    json!({"plan":"shared","units":1,"storage_gib":0,"egress_gib":0,"backup_gib":0,"ha":false})
}

fn order(policy: &Value, id: &str, units: u64) -> Value {
    json!({"revision":policy["revision"],"period":policy["period"],"request_id":id,
        "allocation":add(&shared(),json!({"units":units})),"expected_cents":550*units})
}

fn idle() -> Value {
    json!({"state":"idle","match_id":null,"queue_id":null,"region":null,"turn_seconds":null,"expires_at":null})
}

struct Checks<'a> {
    s: &'a Suite,
    g: &'a Game,
}

impl Checks<'_> {
    fn admin(&self, op: &str, body: Value) -> Result<Value> {
        rpc(self.g, &format!("admin.{op}"), body, &self.s.admin)
    }
    fn budget(&self) -> Result<Value> {
        self.admin("budget", json!({}))
    }
    fn limit(&self, revision: u64, cap: u64, enabled: bool) -> Result<Value> {
        self.admin(
            "limit",
            json!({"revision":revision,"enabled":enabled,"cap_cents":cap}),
        )
    }
    fn conflict(&self, op: &str, body: Value) -> Result<()> {
        ensure!(
            deny(self.g, &format!("admin.{op}"), body, &self.s.admin, 409)?
                == json!({"error":"conflict"})
        );
        Ok(())
    }
    fn current(&self, t: &str) -> Result<Value> {
        rpc(self.g, "match.current", json!({}), t)
    }
    fn join(&self, queue: &Value, t: &str) -> Result<Value> {
        rpc(self.g, "queue.join", queue.clone(), t)
    }
    fn decline(&self, state: &Value, t: &str) -> Result<()> {
        rpc(
            self.g,
            "match.ready",
            json!({"match_id":state["match_id"],"accept":false}),
            t,
        )?;
        Ok(())
    }
    fn full(&self, op: &str, body: &Value, t: &str) -> Result<()> {
        ensure!(deny(self.g, op, body.clone(), t, 429)? == json!({"error":"capacity_full"}));
        Ok(())
    }

    fn inputs(&self, initial: &Value) -> Result<()> {
        let player = self.g.register()?;
        let limit = json!({"revision":0,"enabled":true,"cap_cents":550});
        let request = order(initial, "test", 1);
        let invalid =
            |op: &str, body: Value| deny(self.g, &format!("admin.{op}"), body, &self.s.admin, 400);
        for (op, body) in [
            ("budget", json!({})),
            ("limit", limit.clone()),
            ("quote", shared()),
            ("reserve", request.clone()),
            ("statement", json!({})),
        ] {
            for t in [
                None,
                Some(token(&player)?),
                Some(player["secret"].as_str().context("Missing secret")?),
            ] {
                self.g.call(&format!("admin.{op}"), body.clone(), t, 401)?;
            }
            invalid(op, add(&body, json!({"actor":player["id"]})))?;
        }
        for n in array(&json!([-1, 9007199254740992u64, 1.5, true, null]))? {
            invalid("limit", add(&limit, json!({"revision":n})))?;
            invalid("reserve", add(&request, json!({"revision":n})))?;
            invalid("statement", json!({"after":n}))?;
        }
        for cap in array(&json!([-1, 100_000_001, 0.5, true]))? {
            invalid("limit", add(&limit, json!({"cap_cents":cap})))?;
        }
        for id in ["", &"x".repeat(65), "a b", "a/b", "é"] {
            invalid("reserve", add(&request, json!({"request_id":id})))?;
        }
        for period in ["", "2026-00", "2026-13", "2026-1", "2026/01"] {
            invalid("reserve", add(&request, json!({"period":period})))?;
        }
        for (field, values) in [
            ("plan", json!(["other", ""])),
            ("units", json!([0, 101, 1.5, true])),
            ("ha", json!([0, "true"])),
            ("storage_gib", json!([-1, 100_001])),
            ("backup_gib", json!([-1, 100_001])),
            ("egress_gib", json!([-1, 100_001])),
            ("slots", json!([100])),
        ] {
            for value in array(&values)? {
                let mut alloc = shared();
                alloc[field] = value.clone();
                invalid("quote", alloc.clone())?;
                invalid("reserve", add(&request, json!({"allocation":alloc})))?;
            }
        }
        ensure!(
            self.admin("quote", shared())?
                == json!({
                    "cpu_cents":300,"memory_cents":150,"db_cents":100,"storage_cents":0,
                    "egress_cents":0,"backup_cents":0,"ha_cents":0,"total_cents":550,
                    "cpu_milli":250,"memory_mib":512,"slots":1
                }),
            "Shared quote mismatch"
        );
        let largest = json!({"plan":"dedicated","units":100,"ha":true,"storage_gib":100_000,"egress_gib":100_000,"backup_gib":100_000});
        ensure!(
            self.admin("quote", largest)?
                == json!({
                    "cpu_cents":600_000,"memory_cents":240_000,"db_cents":60_000,"storage_cents":800_000,
                    "egress_cents":200_000,"backup_cents":300_000,"ha_cents":900_000,
                    "total_cents":3_100_000,"cpu_milli":200_000,"memory_mib":819_200,"slots":400
                }),
            "Dedicated quote mismatch"
        );
        self.conflict("reserve", request)?;
        ensure!(self.budget()? == *initial);
        ensure!(self.admin("statement", json!({}))? == json!({"events":[],"next":null}));
        Ok(())
    }

    fn rollover(&self, policy: &Value, request: &Value, receipt: &Value) -> Result<()> {
        let statement = self.admin("statement", json!({}))?;
        let [limit, reserve] = array(&statement["events"])? else {
            bail!("Expected exactly two events")
        };
        ensure!(
            limit["kind"] == "limit"
                && limit["details"] == json!({})
                && limit["request_id"].is_null()
                && limit["delta_cents"] == 0
        );
        ensure!(
            *reserve
                == json!({
                    "id":receipt["id"],"period":policy["period"],"revision":1,"kind":"reserve",
                    "request_id":request["request_id"],"enabled":true,"cap_cents":550,
                    "delta_cents":550,"reserved_cents":550,"slots":1,
                    "details":{"allocation":shared(),"quote":self.admin("quote",shared())?},
                    "created_at":reserve["created_at"]
                })
        );
        ensure!(
            num(&limit["created_at"])? > 0
                && num(&limit["created_at"])? <= num(&reserve["created_at"])?
        );
        // Age only the two events created by this drill.
        let previous = self.s.sql(&format!(
            "UPDATE keldryon.budget_events
            SET period = to_char((statement_timestamp() AT TIME ZONE 'UTC')
                                 - interval '1 month', 'YYYY-MM')
            WHERE id IN ({}, {}) RETURNING period",
            num(&limit["id"])?,
            num(&reserve["id"])?
        ))?;
        let periods = previous.lines().collect::<Vec<_>>();
        ensure!(periods.len() == 2 && periods[0] == periods[1] && periods[0] != policy["period"]);
        ensure!(self.budget()? == add(policy, json!({"active":1})));
        let period = json!({"period":periods[0]});
        ensure!(self.admin("reserve", add(request, period.clone()))? == add(receipt, period));
        self.conflict("reserve", request.clone())?;
        self.conflict(
            "reserve",
            add(request, json!({"period":periods[0],"request_id":"stale"})),
        )
    }

    fn join_during_expiry(
        &self,
        rule: &Value,
        newcomer: &str,
        waiting: &Value,
        ticket: &Value,
        busy: Option<&Value>,
    ) -> Result<Value> {
        let mut advance = format!(
            "UPDATE keldryon.game_queue SET deadline=now()-interval '2 seconds' WHERE queue_id={};",
            num(&ticket["queue_id"])?
        );
        if let Some(busy) = busy {
            advance.push_str(&format!(
                "UPDATE keldryon.matches SET deadline=now()-interval '1 second' WHERE match_id={};",
                num(&busy["match_id"])?
            ));
        }
        self.s.blocked(
            5,
            &format!(
                "PERFORM id FROM keldryon.accounts WHERE id={} FOR UPDATE;",
                num(&waiting["id"])?
            ),
            &advance,
            || self.join(rule, newcomer),
        )
    }

    fn fifo(&self, accounts: &[Value; 4]) -> Result<()> {
        let [expired, next, last, entrant] = accounts;
        // Distinct win gaps keep all three waiting, and all fit the entrant.
        self.s.sql(&format!(
            "INSERT INTO keldryon.wallet_ledger (match_id, account_id) VALUES
            (8000000000000001, {}),(8000000000000002, {1}),
            (8000000000000003, {1}),(8000000000000004, {2})",
            num(&next["id"])?,
            num(&last["id"])?,
            num(&entrant["id"])?
        ))?;
        let rule = json!({"region":"fifo","turn_seconds":60,"max_win_gap":1});
        let first = self.join(&rule, token(expired)?)?;
        let second = self.join(&add(&rule, json!({"max_win_gap":0})), token(next)?)?;
        let third = self.join(&rule, token(last)?)?;
        ensure!(
            [&first, &second, &third]
                .iter()
                .all(|x| x["state"] == "queued")
        );
        let t = token(entrant)?;
        let pair = self.join_during_expiry(&rule, t, expired, &first, None)?;
        ensure!(pair["state"] == "ready");
        ensure!(
            self.current(token(expired)?)? == idle()
                && self.current(token(next)?)? == pair
                && self.current(token(last)?)? == third
        );
        ensure!(
            rpc(self.g, "match.get", json!({"match_id":pair["match_id"]}), t)?["first_id"]
                == next["id"]
        );
        self.decline(&pair, t)?;
        rpc(
            self.g,
            "queue.cancel",
            json!({"queue_id":third["queue_id"]}),
            token(last)?,
        )?;
        Ok(())
    }

    fn queue_wait(&self, first: &str, second: &str, waiting: &Value, newcomer: &str) -> Result<()> {
        let rule = json!({"region":"queue-wait","turn_seconds":60});
        self.join(&rule, first)?;
        let busy = self.join(&rule, second)?;
        ensure!(busy["state"] == "ready" && self.budget()?["active"] == 1);
        let peer = token(waiting)?;
        let ticket = self.join(&rule, peer)?;
        ensure!(ticket["state"] == "queued");
        self.full("queue.join", &rule, newcomer)?;
        ensure!(self.current(peer)? == ticket);
        let joined = self.join_during_expiry(&rule, newcomer, waiting, &ticket, Some(&busy))?;
        ensure!(
            joined["state"] == "queued" && joined["queue_id"] != ticket["queue_id"],
            "Paired with an expired ticket"
        );
        ensure!(
            self.current(newcomer)? == joined
                && self.current(peer)? == idle()
                && self.budget()?["active"] == 0
        );
        ensure!(
            rpc(
                self.g,
                "queue.cancel",
                json!({"queue_id":ticket["queue_id"]}),
                peer
            )? == json!({"cancelled":false})
        );
        let pair = self.join(&rule, peer)?;
        ensure!(pair["state"] == "ready" && self.current(newcomer)? == pair);
        self.decline(&pair, peer)
    }

    fn admission(
        &self,
        policy: &Value,
        request: &Value,
        receipt: &Value,
    ) -> Result<(Value, String)> {
        let accounts = players::<4>(self.g)?;
        let [owner, guest, a, b] = &accounts;
        let (host, peer, first, second) = (token(owner)?, token(guest)?, token(a)?, token(b)?);
        self.queue_wait(first, second, owner, peer)?;
        self.fifo(&accounts)?;
        let lobby = rpc(self.g, "lobby.create", json!({"capacity":2}), host)?;
        rpc(
            self.g,
            "lobby.invite",
            add(&lobby, json!({"account_id":guest["id"]})),
            host,
        )?;
        rpc(self.g, "lobby.join", lobby.clone(), peer)?;
        let queue = json!({"region":"budget","turn_seconds":60});
        self.join(&queue, first)?;
        let pair = self.join(&queue, second)?;
        ensure!(pair["state"] == "ready" && self.budget()?["active"] == 1);
        self.full("lobby.start", &lobby, host)?;
        ensure!(self.current(peer)? == idle());
        self.decline(&pair, first)?;
        ensure!(self.budget()?["active"] == 0);

        // Lobby and queue must compete for the same last slot.
        let mut waiting = self.join(&queue, first)?;
        let [pair, mut duel] = race(|i| {
            let (op, args, t) = [
                ("queue.join", &queue, second),
                ("lobby.start", &lobby, host),
            ][i];
            self.g.call_any(op, args.clone(), Some(t), &[200, 429])
        })?;
        let full = json!({"error":"capacity_full"});
        ensure!((pair == full) != (duel == full) && self.budget()?["active"] == 1);
        if duel == full {
            self.decline(&pair, first)?;
            duel = rpc(self.g, "lobby.start", lobby.clone(), host)?;
            waiting = self.join(&queue, first)?;
        }
        let ready = add(&duel, json!({"accept":true}));
        rpc(self.g, "match.ready", ready.clone(), host)?;
        ensure!(rpc(self.g, "match.ready", ready, peer)?["state"] == "playing");
        self.full("queue.join", &queue, second)?;
        ensure!(self.current(first)? == waiting && self.current(second)? == idle());
        self.rollover(policy, request, receipt)?;
        self.full("queue.join", &queue, second)?;
        let state = rpc(
            self.g,
            "match.move",
            add(&duel, json!({"version":0,"take":2})),
            host,
        )?;
        ensure!(state["state"] == "playing" && state["remaining"] == 10);
        self.s.sql(&format!(
            "UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={}",
            num(&duel["match_id"])?
        ))?;
        ensure!(self.budget()? == *policy);
        self.full("queue.join", &queue, second)?;
        ensure!(self.current(first)? == waiting);
        for t in [peer, host] {
            rpc(self.g, "lobby.leave", lobby.clone(), t)?;
        }
        Ok((queue, second.to_owned()))
    }

    fn races(&self, policy: Value) -> Result<()> {
        for (units, level, total) in [(7, 70, 3850), (2, 90, 4950)] {
            let request = order(&policy, &format!("{units}"), units);
            ensure!(self.admin("reserve", request)?["slots_added"] == units);
            ensure!(
                self.budget()?
                    == add(
                        &policy,
                        json!({"threshold":level,"slots":total/550,"reserved_cents":total,"remaining_cents":5500-total})
                    )
            );
        }
        let reserve = |id: &str| {
            self.g.call_any(
                "admin.reserve",
                order(&policy, id, 1),
                Some(&self.s.admin),
                &[200, 409],
            )
        };
        let results = race::<2>(|i| reserve(["left", "right"][i]))?;
        let exceeded = json!({"error":"budget_exceeded"});
        ensure!(results.iter().filter(|r| **r == exceeded).count() == 1);
        let winner = results
            .iter()
            .find(|r| **r != exceeded)
            .context("Missing reservation")?;
        let id = winner["request_id"]
            .as_str()
            .context("Missing request ID")?;
        ensure!(reserve(id)? == *winner);
        // HA costs the same as two units but grants only one slot.
        let changed = add(
            &order(&policy, "2", 2),
            json!({"allocation":add(&shared(),json!({"ha":true}))}),
        );
        self.conflict("reserve", changed)?;
        ensure!(
            self.budget()?
                == add(
                    &policy,
                    json!({"reserved_cents":5500,"remaining_cents":0,"threshold":100,"slots":10})
                )
        );
        for enabled in [true, false] {
            self.conflict(
                "limit",
                json!({"revision":policy["revision"],"enabled":enabled,"cap_cents":5499}),
            )?;
        }
        let higher = self.limit(num(&policy["revision"])?, 6050, true)?;
        let lower = json!({"revision":higher["revision"],"enabled":true,"cap_cents":5500});
        let request = order(&higher, "last", 1);
        let [purchase, change] = race(|i| {
            let (op, body) = [("admin.reserve", &request), ("admin.limit", &lower)][i];
            self.g
                .call_any(op, body.clone(), Some(&self.s.admin), &[200, 409])
        })?;
        let after = self.budget()?;
        let conflict = json!({"error":"conflict"});
        if purchase == conflict {
            ensure!(change == after && after["revision"] == num(&higher["revision"])? + 1);
            ensure!(after["slots"] == 10 && after["cap_cents"] == 5500);
        } else {
            ensure!(change == conflict && purchase["amount_cents"] == 550);
            ensure!(
                after["revision"] == higher["revision"]
                    && after["slots"] == 11
                    && after["cap_cents"] == 6050
            );
        }
        ensure!(after["remaining_cents"] == 0 && after["threshold"] == 100);
        ensure!(self.admin("reserve", order(&policy, id, 1))? == *winner);
        Ok(())
    }

    fn pages(&self) -> Result<()> {
        let statement = self.admin("statement", json!({}))?;
        let events = array(&statement["events"])?;
        let last = events.last().context("Missing events")?;
        ensure!(events.len() < 50 && events[0]["period"] != last["period"]);
        let mut revision = num(&last["revision"])?;
        for i in 0..52 - events.len() {
            let policy = self.limit(revision, 100_000_000 - i as u64, true)?;
            revision += 1;
            ensure!(policy["revision"] == revision && policy["threshold"] == 0);
            if events.len() + i + 1 == 50 {
                let exact = self.admin("statement", json!({}))?;
                ensure!(array(&exact["events"])?.len() == 50 && exact["next"].is_null());
            }
        }
        let first = self.admin("statement", json!({}))?;
        let rows = array(&first["events"])?;
        ensure!(rows.starts_with(events) && rows.len() == 50 && first["next"] == rows[49]["id"]);
        let last = self.admin("statement", json!({"after":first["next"]}))?;
        let tail = array(&last["events"])?;
        ensure!(tail.len() == 2 && last["next"].is_null());
        let mut previous = 0;
        for row in rows.iter().chain(tail) {
            let id = num(&row["id"])?;
            ensure!(id > previous, "Statement ordering changed");
            previous = id;
        }
        ensure!(
            self.admin("statement", json!({"after":previous}))? == json!({"events":[],"next":null})
        );
        Ok(())
    }

    fn exercise(&self, initial: &Value) -> Result<()> {
        let policy = self.limit(0, 550, true)?;
        ensure!(
            policy
                == add(
                    initial,
                    json!({"revision":1,"enabled":true,"cap_cents":550,"remaining_cents":550})
                )
        );
        ensure!(self.limit(1, 550, true)? == policy);
        self.conflict(
            "limit",
            json!({"revision":0,"enabled":true,"cap_cents":551}),
        )?;
        let id = format!("A_-{}", "0".repeat(61));
        let request = order(&policy, &id, 1);
        for change in [json!({"revision":0}), json!({"expected_cents":549})] {
            self.conflict("reserve", add(&request, change))?;
        }
        let [receipt, duplicate] = race(|_| self.admin("reserve", request.clone()))?;
        ensure!(
            receipt == duplicate
                && receipt
                    == json!({"id":receipt["id"],"request_id":id,"period":policy["period"],"amount_cents":550,"slots_added":1})
        );
        self.conflict("reserve", order(&policy, &id, 2))?;
        ensure!(
            self.budget()?
                == add(
                    &policy,
                    json!({"reserved_cents":550,"remaining_cents":0,"slots":1,"threshold":100})
                )
        );
        let (queue, second) = self.admission(&policy, &request, &receipt)?;
        ensure!(self.limit(1, 0, true)?["threshold"] == 100);
        ensure!(self.limit(2, 0, false)?["threshold"] == 0);
        let pair = self.join(&queue, &second)?;
        ensure!(pair["state"] == "ready");
        self.decline(&pair, &second)?;
        self.races(self.limit(3, 5500, true)?)?;
        self.pages()
    }
}

pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let checks = Checks { s, g };
    let initial = checks.budget()?;
    ensure!(
        initial
            == json!({
                "period":s.sql("SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM')")?,
                "revision":0,"enabled":false,"cap_cents":0,"reserved_cents":0,
                "remaining_cents":0,"threshold":0,"slots":0,"active":0
            }),
        "Budget checks require an empty project"
    );
    checks.inputs(&initial)?;
    let result = checks.exercise(&initial);
    let current = checks.budget()?;
    let disabled = checks.limit(
        num(&current["revision"])?,
        num(&current["cap_cents"])?,
        false,
    )?;
    ensure!(
        disabled["enabled"] == false && disabled["threshold"] == 0 && checks.budget()? == disabled
    );
    result
}
