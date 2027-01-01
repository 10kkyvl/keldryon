extends Control

const Client = preload("res://addons/keldryon/operations.gd")
const TAKES := [3, 2, 3, 2, 1, 1]

var auth: Client
var player: Client
var account: Dictionary
var showing := false
var remaining := 12


func _draw() -> void:
	for i in range(12):
		var color := Color("#f3c16d") if i < remaining else Color("#2a384e")
		draw_circle(Vector2(56 + 39 * i, 201), 11, color)


func _ready() -> void:
	if not "--pair" in OS.get_cmdline_user_args():
		$Status.text = "Run tools/godot.py --show"
		return
	showing = "--show" in OS.get_cmdline_user_args()
	account = JSON.parse_string(OS.read_string_from_stdin())
	auth = Client.new(account.port)
	add_child(auth)
	var ok := await play()
	account.clear()
	if not ok:
		$Status.text = "Check failed"
		get_tree().quit(1)
		return
	if showing:
		await get_tree().create_timer(3.0).timeout
	get_tree().quit()


func controls() -> bool:
	var shape: Dictionary = Client.MODELS["lobby.current"].output
	var largest := Client.decode(200, '{"lobby_id":9007199254740991}', shape)
	if largest.get("data", {}).get("lobby_id") != Client.MAX_SAFE:
		return false
	if not largest.data.lobby_id is int or JSON.stringify(largest.data) != '{"lobby_id":9007199254740991}':
		return false
	if Client.decode(200, '{"lobby_id":null}', shape).get("data") != {"lobby_id": null}:
		return false
	for bad in ['{}', '{"lobby_id":9007199254740992}', '{"lobby_id":"1"}', '{"lobby_id":1,"more":2}']:
		if Client.decode(200, bad, shape).get("error") != "invalid_response":
			return false
	var optional: Dictionary = Client.MODELS["wallet.history"].input
	if not Client._matches({}, optional) or Client._matches({"limit": null}, optional):
		return false
	var stale := Client.decode(409, '{"error":"conflict"}', shape)
	return stale == {"status": 409, "error": "conflict"}


func login() -> bool:
	if player != null:
		if not (await player.rpc_auth_logout({})).get("data", {}).get("revoked", false):
			return false
		player.queue_free()
	var result := await auth.rpc_auth_login({"name": account.name, "secret": account.secret})
	if result.get("data", {}).get("id") != account.id:
		return false
	player = Client.new(account.port, "player", result.data.token)
	add_child(player)
	return true


func lobby() -> Dictionary:
	if account.host:
		var key: Dictionary = (await player.rpc_lobby_create({"capacity": 2})).get("data", {})
		if key.is_empty():
			return {}
		var invite := await player.rpc_lobby_invite({"lobby_id": key.lobby_id, "account_id": account.peer})
		if not invite.get("data", {}).get("invited", false):
			return {}
		for attempt in 100:
			var roster := await player.rpc_lobby_get(key)
			if roster.get("data", {}).get("members", []).size() == 2:
				return (await player.rpc_lobby_start(key)).get("data", {})
			await get_tree().create_timer(0.05).timeout
		return {}
	for attempt in 100:
		var invitations := await player.rpc_lobby_invitations({})
		for invite in invitations.get("data", {}).get("invitations", []):
			if invite.owner_id == account.peer:
				var joined := await player.rpc_lobby_join({"lobby_id": invite.lobby_id})
				if joined.has("data"):
					return await current_match()
				return {}
		await get_tree().create_timer(0.05).timeout
	return {}


func current_match() -> Dictionary:
	for attempt in 100:
		var current := await player.rpc_match_current({})
		var id = current.get("data", {}).get("match_id")
		if id != null:
			return {"match_id": id}
		await get_tree().create_timer(0.05).timeout
	return {}


func play() -> bool:
	if not controls() or not await login():
		return false
	$Title.text = "KELDRYON   /   " + ("HOST" if account.host else "GUEST")
	var key := await lobby()
	if key.is_empty():
		return false
	var ready := await player.rpc_match_ready({"match_id": key.match_id, "accept": true})
	if not ready.has("data"):
		return false
	var recovered := false
	for attempt in 240:
		var state: Dictionary = (await player.rpc_match_get(key)).get("data", {})
		if state.is_empty():
			return false
		remaining = state.remaining
		queue_redraw()
		$Details.text = "Turn %d     •     %d remaining" % [state.version + 1, remaining]
		if state.state == "finished":
			return recovered and await finish(state)
		if state.turn_id != account.id:
			$Status.text = "Waiting for partner"
			await get_tree().create_timer(0.06).timeout
			continue
		if state.version > 0 and not recovered:
			$Status.text = "Restoring session"
			if not await login() or await current_match() != key:
				return false
			if (await player.rpc_match_get(key)).get("data") != state:
				return false
			recovered = true
		var move := {"match_id": key.match_id, "version": state.version, "take": TAKES[state.version]}
		if state.version == 1:
			var stale := move.duplicate()
			stale.version = 0
			if await player.rpc_match_move(stale) != {"status": 409, "error": "conflict"}:
				return false
			if (await player.rpc_match_get(key)).get("data") != state:
				return false
		$Status.text = "Taking %d" % move.take
		if showing:
			await get_tree().create_timer(0.85).timeout
		var result := await player.rpc_match_move(move)
		if result.get("data", {}).get("version") != state.version + 1:
			return false
	return false


func finish(state: Dictionary) -> bool:
	var won: bool = state.winner_id == account.id
	if won == account.host or state.version != TAKES.size() or state.remaining != 0:
		return false
	var balance := await player.rpc_wallet_get({})
	var history := await player.rpc_wallet_history({})
	var items: Array = history.get("data", {}).get("items", [])
	if not history.has("data") or balance.get("data", {}).get("coins") != (10 if won else 0):
		return false
	if items.size() != (1 if won else 0) or (won and items[0].match_id != state.match_id):
		return false
	if not (await player.rpc_auth_logout({})).get("data", {}).get("revoked", false):
		return false
	$Status.text = "You won" if won else "Partner won"
	$Details.text = "6 turns     •     +10 coins" if won else "6 turns     •     0 coins"
	print("PAIR_OK ", JSON.stringify(state).sha256_text())
	return true
