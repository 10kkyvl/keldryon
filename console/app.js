"use strict";

(() => {
  const $ = id => document.getElementById(id);
  const date = seconds => new Date(seconds * 1000).toLocaleString("en-GB");
  const text = (id, value) => { $(id).textContent = value; };
  const messages = {
    unauthorized: "Token rejected or revoked. Check your console token.",
    forbidden: "Your role does not permit that action.",
    admin_disabled: "Administration is disabled. Set KELDRYON_ADMIN_TOKEN and restart the server.",
    database_disabled: "The database is disabled. Configure KELDRYON_DATABASE_URL and restart the server.",
    unavailable: "The service is unavailable. Check server readiness and retry.",
    invalid_input: "Check the values and try again.",
    budget_exceeded: "The reservation exceeds the remaining budget. Refresh and get a new estimate.",
    budget_conflict: "The policy, month, price or available budget changed. Refresh and review the new values.",
    not_found: "The requested record was not found. Refresh to update the list.",
    conflict: "The record changed. Refresh to see the latest state."
  };
  const options = { mode: "same-origin", credentials: "omit", cache: "no-store", redirect: "error" };
  let token = "";
  let role = "";
  let pending;
  let probe;
  let prefix = "";
  let cursors = [0];
  let next = null;
  let budget;
  let reservation;
  let retry = false;
  let statementPages = [0];
  let statement;
  let incidentFilters = {};
  let incidentPages = [0];
  let incidentPage;

  async function readiness() {
    probe?.abort();
    const current = new AbortController();
    probe = current;
    const timer = setTimeout(() => current.abort(), 4000);
    text("health", "Checking server");
    delete $("health").dataset.ready;
    try {
      const res = await fetch("/readyz", { ...options, signal: current.signal });
      if (probe !== current) return;
      text("health", res.ok ? "Server ready" : "Not ready");
      $("health").dataset.ready = res.ok;
    } catch {
      if (probe !== current) return;
      text("health", "Unreachable");
      $("health").dataset.ready = false;
    } finally {
      clearTimeout(timer);
    }
  }

  async function rpc(operation, body = {}) {
    const { signal } = pending;
    const response = await fetch("/v1/rpc/admin." + operation, {
      ...options, signal, method: "POST", body: JSON.stringify(body),
      headers: { "Content-Type": "application/json", Authorization: "Bearer " + token }
    });
    const result = await response.json();
    signal.throwIfAborted();
    if (!response.ok) throw new Error(result.error);
    return result;
  }

  function signedIn(active) {
    document.querySelector(".cover").hidden = active;
    $("dashboard").hidden = $("logout").hidden = !active;
  }

  function signOut() {
    token = prefix = role = "";
    $("issued").close();
    $("grant").reset();
    cursors = [0];
    next = null;
    pending?.abort();
    pending = null;
    $("confirmation").close();
    $("details").close();
    $("eventDetails").close();
    budget = statement = incidentPage = undefined;
    incidentFilters = {};
    incidentPages = [0];
    $("incidentFilter").reset();
    for (const id of ["exportIncidents", "prevIncidents", "nextIncidents"]) $(id).disabled = true;
    text("incidentRows", "");
    text("incidentPage", "");
    statementPages = [0];
    retry = false;
    clearQuote();
    $("policy").reset();
    $("allocation").reset();
    $("usage").value = 0;
    $("usage").max = 1;
    delete $("balance").dataset.level;
    for (const id of ["reserve", "earlier", "later", "export"]) $(id).disabled = false;
    $("cap").min = 0;
    $("revoke").onclick = $("access").onclick = $("confirm").onclick = null;
    signedIn(false);
    $("login").reset();
    $("search").reset();
    $("login").querySelector("button").disabled = false;
    $("dashboard").removeAttribute("aria-busy");
    for (const id of ["role", "issuedToken", "issuedTitle", "cases", "grants", "rows", "events", "identity", "player", "list", "question", "impact",
                      "updated", "page", "notice", "error", "loginError", "period", "mode",
                      "threshold", "capacity", "statement", "statementPage", "eventJson"]) text(id, "");
    for (const item of document.querySelectorAll("dd")) item.textContent = "";
    showTab("players");
    $("token").focus();
  }

  // Serialize actions and discard completions after sign-out, including during refresh.
  async function run(action) {
    if (pending) return;
    const task = new AbortController();
    pending = task;
    const timer = setTimeout(() => task.abort(), 15000);
    $("login").querySelector("button").disabled = true;
    $("dashboard").setAttribute("aria-busy", "true");
    for (const id of ["loginError", "error", "notice"]) text(id, "");
    try {
      await action();
    } catch (err) {
      if (pending !== task) return;
      const message = Object.hasOwn(messages, err.message)
        ? messages[err.message] : "Could not complete the request. Check the server and refresh.";
      if ($("dashboard").hidden || ["unauthorized", "admin_disabled", "database_disabled"].includes(err.message)) {
        signOut();
        text("loginError", message);
      } else {
        text("error", message);
        $("error").scrollIntoView({ block: "nearest" });
      }
    } finally {
      clearTimeout(timer);
      if (pending === task) {
        pending = null;
        $("login").querySelector("button").disabled = false;
        $("dashboard").removeAttribute("aria-busy");
      }
    }
  }

  function element(tag, content, className) {
    const node = document.createElement(tag);
    node.textContent = content;
    if (className) node.className = className;
    return node;
  }

  function row(target, ...values) {
    const body = $(target);
    const labels = body.closest("table").tHead.rows[0].cells;
    const tr = body.insertRow();
    values.forEach((value, i) => {
      const cell = tr.insertCell();
      cell.dataset.title = labels[i].textContent;
      cell.append(value);
    });
  }

  async function players(filter, pages) {
    const pageChanged = pages.length !== cursors.length;
    const result = await rpc("players", { prefix: filter, after: pages.at(-1) });
    prefix = filter;
    cursors = pages;
    next = result.next;
    $("prefix").value = filter;
    text("rows", "");
    for (const player of result.players) {
      const name = element("button", player.name);
      name.onclick = () => run(() => openPlayer(player));
      const label = document.createDocumentFragment();
      label.append(name, element("small", "#" + player.id));
      const badge = player.disabled ? element("span", "Disabled", "badge blocked")
                                    : element("span", "Enabled", "badge");
      row("rows", label, badge, player.sessions, date(player.created_at));
    }
    $("empty").hidden = result.players.length > 0;
    $("previous").disabled = pages.length === 1;
    $("next").disabled = next === null;
    text("page", "Page " + pages.length + " · " + result.players.length + " shown");
    showTab("players");
    if (pageChanged) {
      $("search").scrollIntoView({ block: "start" });
      $("rows").querySelector("button")?.focus({ preventScroll: true });
    }
  }

  async function audit() {
    const { events } = await rpc("audit");
    text("events", "");
    for (const e of events) {
      const action = { disable: "Disabled", enable: "Enabled", revoke: "Revoked sessions" }[e.action];
      row("events", action, "#" + e.account_id, e.revoked, date(e.created_at));
    }
    $("noEvents").hidden = events.length > 0;
    showTab("audit");
  }

  function readIncidentFilters() {
    const filters = {};
    if ($("incidentAction").value) filters.action = $("incidentAction").value;
    if ($("operationId").value) filters.operation_id = $("operationId").value;
    if ($("incidentFrom").value) filters.from_ms = Date.parse($("incidentFrom").value);
    if ($("incidentTo").value) filters.to_ms = Date.parse($("incidentTo").value);
    return filters;
  }

  function invalidateIncidents() {
    for (const id of ["exportIncidents", "prevIncidents", "nextIncidents"]) $(id).disabled = true;
    text("incidentPage", "Apply filters to update these results.");
  }

  async function incidents(filters, pages, exporting = false) {
    const query = { ...filters, after: pages.at(-1) };
    const result = await rpc("incidents", query);
    const changed = exporting && JSON.stringify(result) !== JSON.stringify(incidentPage);
    incidentFilters = filters;
    incidentPages = pages;
    incidentPage = result;
    text("incidentRows", "");
    for (const e of result.events) {
      const operation = element("button", e.operation_id);
      operation.onclick = () => run(() => {
        invalidateIncidents();
        $("incidentFilter").reset();
        $("operationId").value = e.operation_id;
        return incidents({ operation_id: e.operation_id }, [0]);
      });
      const actor = element("div", e.role);
      if (e.target_role) actor.append(element("small", "Target: " + e.target_role));
      row("incidentRows", operation, new Date(e.created_at).toISOString(), e.action, actor, e.outcome);
    }
    text("incidentPage", result.events.length
      ? "Page " + pages.length + " · " + result.events.length + " events · " +
        (result.next === null ? "End of history" : "More available")
      : "No matching events.");
    $("prevIncidents").disabled = pages.length === 1;
    $("nextIncidents").disabled = result.next === null;
    $("exportIncidents").disabled = result.events.length === 0;
    showTab("incidents");
    if (JSON.stringify(filters) !== JSON.stringify(readIncidentFilters())) {
      invalidateIncidents();
    } else if (changed) {
      text("notice", "History changed. Review the refreshed page before exporting again.");
    } else if (exporting && result.events.length) {
      download("incidents-page-" + pages.length + ".json", result);
    }
  }

  function showTab(active) {
    for (const id of ["players", "audit", "incidents", "budget", "reports", "staff"]) {
      $(id).hidden = id !== active;
      $(id + "Tab").setAttribute("aria-pressed", id === active);
    }
  }

  async function refresh() {
    readiness();
    const totals = await rpc("overview");
    for (const item of document.querySelectorAll("#metrics dd")) item.textContent = totals[item.id].toLocaleString("en-US");
    text("updated", "Updated " + new Date().toLocaleTimeString("en-GB"));
    if (!$("budget").hidden) await loadBudget();
    else if (!$("audit").hidden) await audit();
    else if (!$("incidents").hidden) await incidents(readIncidentFilters(), [0]);
    else if (!$("staff").hidden) await staff();
    else if (!$("reports").hidden) await reports();
    else await players(prefix, cursors);
    signedIn(true);
  }

  const usd = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" });
  const money = cents => usd.format(cents / 100);
  const dollars = cents => (cents / 100).toFixed(2);
  const slots = n => n + (n === 1 ? " slot" : " slots");

  function clearQuote() {
    reservation = undefined;
    $("resources").disabled = false;
    $("quote").hidden = true;
    $("quoteHelp").hidden = false;
    for (const id of ["specs", "costs", "total", "terms"]) text(id, "");
    text("reserve", "Reserve slots");
  }

  function showBudget(current) {
    budget = current;
    if (!retry) clearQuote();
    text("period", current.period + " UTC");
    text("mode", current.enabled ? "Limits on" : "Self-hosted");
    text("reserved", money(current.reserved_cents));
    text("remaining", money(current.remaining_cents));
    text("monthly", money(current.cap_cents));
    $("usage").max = current.cap_cents || 1;
    $("usage").value = current.cap_cents ? current.reserved_cents : Number(current.enabled);
    $("balance").dataset.level = current.threshold;
    text("threshold", {
      0: "", 70: "At least 70% of the monthly cap is reserved.",
      90: "At least 90% reserved. Check the balance before reserving more.",
      100: "100% limit · No budget left for new reservations."
    }[current.threshold]);
    const full = current.enabled && current.active >= current.slots;
    text("capacity", current.active + (current.active === 1 ? " active match" : " active matches") +
      " · " + slots(current.slots) + " reserved" +
      (full ? " · New matches blocked" : current.enabled ? "" : " · No match limit"));
    $("cap").min = dollars(current.reserved_cents);
    $("cap").value = dollars(current.cap_cents);
    $("enabled").checked = current.enabled;
  }

  async function loadStatement(pages) {
    const result = await rpc("statement", { after: pages.at(-1) });
    const pageChanged = pages.length !== statementPages.length;
    statementPages = pages;
    statement = result;
    text("statement", "");
    for (const event of result.events) {
      const label = event.kind === "reserve" ? "Reservation" : event.enabled ? "Limits on" : "Limits off";
      const details = element("button", "#" + event.id + " · " + label);
      details.onclick = () => {
        text("eventJson", JSON.stringify(event, null, 2));
        $("eventDetails").showModal();
      };
      row("statement", details, event.period, money(event.cap_cents), money(event.delta_cents),
          money(event.reserved_cents), event.slots, date(event.created_at));
    }
    $("earlier").disabled = pages.length === 1;
    $("later").disabled = result.next === null;
    $("export").disabled = result.events.length === 0;
    text("statementPage", result.events.length ? "Page " + pages.length + " · " +
      result.events.length + " shown · " + (result.next === null ? "End of history" : "More available")
      : "No budget events yet.");
    if (pageChanged) {
      $("eventHeading").scrollIntoView({ block: "start" });
      $("statement").querySelector("button")?.focus({ preventScroll: true });
    }
  }

  function download(name, data) {
    const file = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
    const link = document.createElement("a");
    link.download = name;
    link.href = URL.createObjectURL(file);
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  }

  async function loadBudget() {
    showBudget(await rpc("budget"));
    if (role === "owner") await loadStatement(statementPages);
    showTab("budget");
  }

  function confirmBudget(title, impact, label, action) {
    if (pending) return;
    text("question", title);
    text("impact", impact);
    text("confirm", label);
    $("confirm").className = "primary";
    $("confirm").onclick = () => run(async () => {
      $("confirmation").close();
      $("confirm").onclick = null;
      try {
        await action();
      } catch (err) {
        if (err.message === "conflict") throw new Error("budget_conflict");
        throw err;
      }
      $("notice").scrollIntoView({ block: "nearest" });
      await loadBudget();
    });
    $("confirmation").showModal();
  }

  function reviewPolicy(event) {
    event.preventDefault();
    const policy = { revision: budget.revision, enabled: $("enabled").checked,
      cap_cents: Math.round($("cap").valueAsNumber * 100) };
    const impact = policy.enabled
      ? "New matches require free slots. With zero slots, all new matches are blocked. Existing matches can finish."
      : "New matches will be unrestricted. This month’s reservations stay on record.";
    confirmBudget(policy.enabled ? "Apply match limits?" : "Allow unlimited matches?",
      "Monthly cap: " + money(policy.cap_cents) + ". " + impact, "Apply policy", async () => {
        showBudget(await rpc("limit", policy));
        text("notice", "Match policy saved.");
      });
  }

  async function estimate() {
    clearQuote();
    const allocation = {
      plan: $("plan").value, units: $("units").valueAsNumber, ha: $("ha").checked,
      storage_gib: $("storage").valueAsNumber, egress_gib: $("egress").valueAsNumber,
      backup_gib: $("backup").valueAsNumber
    };
    const task = pending;
    $("resources").disabled = true;
    let quote;
    try {
      quote = await rpc("quote", allocation);
    } finally {
      if (pending === task) $("resources").disabled = false;
    }
    reservation = {
      expectedSlots: quote.slots,
      request: { allocation, period: budget.period, revision: budget.revision,
        expected_cents: quote.total_cents, request_id: crypto.randomUUID() }
    };
    text("specs", slots(quote.slots) + " · " + quote.cpu_milli + " mCPU · " + quote.memory_mib + " MiB");
    const costs = { CPU: quote.cpu_cents, Memory: quote.memory_cents, Database: quote.db_cents,
      Storage: quote.storage_cents, Egress: quote.egress_cents, Backup: quote.backup_cents,
      Standby: quote.ha_cents };
    for (const [label, cents] of Object.entries(costs)) {
      $("costs").append(element("dt", label), element("dd", money(cents)));
    }
    text("total", money(quote.total_cents));
    const blocked = !budget.enabled ? "Enable match limits to reserve slots."
      : quote.total_cents > budget.remaining_cents ? "Estimate exceeds the remaining budget." : "";
    $("reserve").disabled = Boolean(blocked);
    text("terms", role === "owner" ? blocked || "Full rate for the rest of " + budget.period + " UTC."
      : "Only the owner can reserve slots.");
    $("quoteHelp").hidden = true;
    $("quote").hidden = false;
    $("estimate").scrollIntoView({ block: "nearest" });
  }

  function reviewReservation() {
    const { request, expectedSlots } = reservation;
    const { units, plan } = request.allocation;
    const label = retry ? "Retry reservation" : "Reserve slots";
    confirmBudget(label + "?", units + " × " + plan + " for " + money(request.expected_cents) +
      " through " + request.period + " UTC. Reservations cannot be cancelled. " +
      (retry ? "The same request ID prevents a duplicate." : "No payment will be taken."), label, async () => {
        const task = pending;
        // Keep the exact request after a lost response, even across refreshes and tab changes.
        retry = true;
        $("resources").disabled = true;
        let receipt;
        try {
          receipt = await rpc("reserve", request);
          // An unrelated or incomplete receipt cannot resolve an uncertain write.
          if (receipt.request_id !== request.request_id || receipt.period !== request.period ||
              receipt.amount_cents !== request.expected_cents ||
              !Number.isSafeInteger(receipt.id) || receipt.id < 1 ||
              !Number.isSafeInteger(receipt.slots_added) || receipt.slots_added < 1 ||
              receipt.slots_added !== expectedSlots) {
            throw new Error("invalid_response");
          }
        } catch (err) {
          if (pending !== task) throw err;
          if (["conflict", "budget_exceeded", "invalid_input"].includes(err.message)) {
            retry = false;
            clearQuote();
          } else {
            text("reserve", "Retry reservation");
            text("terms", "Outcome unknown. Retry with the same request ID before leaving this page.");
            text("notice", "Check Budget events or retry the same reservation below.");
          }
          throw err;
        }
        retry = false;
        clearQuote();
        text("notice", "Reservation #" + receipt.id + " confirmed · " + money(receipt.amount_cents) +
          " · " + slots(receipt.slots_added) + " added.");
      });
  }

  async function openPlayer(player) {
    const { sessions } = await rpc("sessions", { id: player.id });
    text("identity", "Account #" + player.id);
    text("player", player.name);
    text("list", "");
    if (!sessions.length) $("list").append(element("li", "No active sessions."));
    for (const s of sessions) {
      $("list").append(element("li", "#" + s.id + " · Started " + date(s.created_at) + "\nExpires " + date(s.expires_at)));
    }
    $("revoke").disabled = !sessions.length;
    $("revoke").onclick = () => confirmChange(player, "revoke");
    text("access", player.disabled ? "Enable player" : "Disable player");
    $("access").className = player.disabled ? "primary" : "danger";
    $("access").onclick = () => confirmChange(player, player.disabled ? "enable" : "disable");
    $("details").showModal();
  }

  function confirmChange({ id, name }, action) {
    const [label, impact] = {
      disable: ["Disable player", "This blocks sign-in, removes the player from the queue and revokes all sessions."],
      enable: ["Enable player", "This restores sign-in. Revoked sessions stay invalid."],
      revoke: ["Revoke all sessions", "This ends every account session. The player can sign in again."]
    }[action];
    text("question", label + "?");
    text("impact", name + " (#" + id + ") · " + impact);
    text("confirm", label);
    $("confirm").className = action === "enable" ? "primary" : "danger";
    $("confirm").onclick = () => run(async () => {
      $("confirmation").close();
      $("details").close();
      text("notice", "Updating account…");
      $("notice").scrollIntoView({ block: "nearest" });
      const task = pending;
      let result;
      try {
        result = action === "revoke"
          ? await rpc("revoke", { id })
          : await rpc("access", { id, disabled: action === "disable" });
      } catch (err) {
        if (pending === task) text("notice", "Check the audit log before retrying.");
        throw err;
      }
      const status = action === "revoke" ? "" : result.disabled ? "is disabled. " : "is enabled. ";
      text("notice", name + " · " + status + "Sessions revoked: " + result.revoked + ".");
      await refresh();
    });
    $("confirmation").showModal();
  }

  function confirmDecision(label, impact, action) {
    if (pending) return;
    text("question", label + "?");
    text("impact", impact);
    text("confirm", label);
    $("confirm").className = "danger";
    $("confirm").onclick = () => run(async () => {
      $("confirmation").close();
      $("confirm").onclick = null;
      await action();
    });
    $("confirmation").showModal();
  }

  async function staff() {
    const result = await rpc("staff");
    text("grants", "");
    for (const entry of result.staff) {
      const revoke = element("button", "Revoke token");
      revoke.onclick = () => confirmDecision("Revoke token",
        "Token #" + entry.id + " (" + entry.role + ") will stop working on the next request.",
        async () => {
          await rpc("revoke_staff", { id: entry.id });
          text("notice", "Token #" + entry.id + " revoked.");
          await staff();
        });
      row("grants", "#" + entry.id, entry.role, date(entry.created_at), revoke);
    }
    $("noStaff").hidden = result.staff.length > 0;
    showTab("staff");
  }

  async function reports() {
    const { reports: entries } = await rpc("reports");
    text("cases", "");
    for (const item of entries) {
      const actions = element("div", "", "bar");
      for (const decision of ["dismiss", "remove"]) {
        const label = decision === "remove" ? "Remove" : "Dismiss";
        const button = element("button", label);
        button.onclick = () => confirmDecision(label + " #" + item.message_id,
          decision === "remove" ? "The original message will be erased." : "This closes the report without removing the message.",
          async () => {
            await rpc("resolve", { message_id: item.message_id, decision });
            text("notice", "Report #" + item.message_id + " closed.");
            await reports();
          });
        actions.append(button);
      }
      row("cases", "#" + item.message_id, "#" + item.sender_id, element("bdi", item.text), date(item.created_at), actions);
    }
    $("noReports").hidden = entries.length > 0;
    showTab("reports");
  }

  $("grant").onsubmit = event => {
    event.preventDefault();
    run(async () => {
      const issued = await rpc("grant", { role: $("grantRole").value });
      text("issuedTitle", "Token #" + issued.id + " · " + issued.role);
      text("issuedToken", issued.token);
      $("issued").showModal();
      await staff();
    });
  };
  $("issued").onclose = () => text("issuedToken", "");
  $("closeIssued").onclick = () => $("issued").close();
  $("staffTab").onclick = () => run(staff);
  $("reportsTab").onclick = () => run(reports);

  $("login").onsubmit = event => {
    event.preventDefault();
    run(async () => {
      token = $("token").value;
      $("token").value = "";
      const identity = await rpc("me");
      role = identity.role;
      const owner = role === "owner";
      const operator = owner || role === "operator";
      if (!operator && role !== "support") throw new Error("unauthorized");
      text("role", role + (owner ? "" : " #" + identity.id));
      for (const id of ["access", "staffTab", "policy", "reserve", "history"]) $(id).hidden = !owner;
      for (const id of ["reportsTab", "incidentsTab", "revoke"]) $(id).hidden = !operator;
      text("estimateTitle", owner ? "Reservation" : "Estimate");
      await refresh();
    });
  };
  $("logout").onclick = signOut;
  window.addEventListener("pagehide", signOut);
  $("refresh").onclick = () => run(refresh);
  $("playersTab").onclick = () => run(() => players(prefix, cursors));
  $("auditTab").onclick = () => run(audit);
  $("incidentsTab").onclick = () => run(() => incidents(readIncidentFilters(), [0]));
  $("incidentFilter").oninput = invalidateIncidents;
  $("incidentFilter").onsubmit = event => {
    event.preventDefault();
    run(() => incidents(readIncidentFilters(), [0]));
  };
  $("clearIncidents").onclick = () => run(() => {
    invalidateIncidents();
    $("incidentFilter").reset();
    return incidents({}, [0]);
  });
  $("prevIncidents").onclick = () => run(() => incidents(incidentFilters, incidentPages.slice(0, -1)));
  $("nextIncidents").onclick = () => run(() => incidents(incidentFilters, [...incidentPages, incidentPage.next]));
  // Fetch again even for an unchanged page. A revoked grant must not export cached rows.
  $("exportIncidents").onclick = () => run(() => incidents(incidentFilters, incidentPages, true));
  $("budgetTab").onclick = () => run(loadBudget);
  $("policy").onsubmit = reviewPolicy;
  $("allocation").oninput = clearQuote;
  $("allocation").onsubmit = event => {
    event.preventDefault();
    run(estimate);
  };
  $("reserve").onclick = reviewReservation;
  $("earlier").onclick = () => run(() => loadStatement(statementPages.slice(0, -1)));
  $("later").onclick = () => run(() => loadStatement([...statementPages, statement.next]));
  $("export").onclick = () => download("budget-page-" + statementPages.length + ".json", statement);
  $("closeEvent").onclick = () => $("eventDetails").close();
  $("search").onsubmit = event => {
    event.preventDefault();
    run(() => players($("prefix").value, [0]));
  };
  $("clearSearch").onclick = () => run(() => players("", [0]));
  $("previous").onclick = () => run(() => players(prefix, cursors.slice(0, -1)));
  $("next").onclick = () => run(() => players(prefix, [...cursors, next]));
  $("close").onclick = () => $("details").close();
  $("cancel").onclick = () => $("confirmation").close();
  readiness();
})();
