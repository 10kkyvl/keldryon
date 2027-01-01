# tools/player_session.py stands in for the game's account UI on a private pipe.
extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
const DENIED := {"status": 401, "error": "unauthorized"}

var port := OS.get_environment("PORT").to_int()
var access := Client.new(port)


func _initialize() -> void:
	run.call_deferred()


func next_line() -> String:
	return OS.read_string_from_stdin(128).strip_edges()


func confirmed_login(account_name: String) -> Dictionary:
	var action := next_line()
	if not action.begins_with("resume "):
		return {"error": "cancelled"}
	return await access.rpc_auth_login({
		"name": account_name, "secret": action.trim_prefix("resume ")
	})


func new_player(token: String) -> Client:
	var player := Client.new(port, "player", token)
	root.add_child(player)
	return player


func run() -> void:
	root.add_child(access)
	var previous := await play()
	if previous == 0 or not await switch_account(previous):
		quit(1)
		return
	print("session=ok")
	quit()


func play() -> int:
	print("ready")
	var match_id := next_line().to_int()
	var player := new_player(next_line())
	var me := await player.rpc_auth_me({})
	if not me.has("data"):
		return 0
	var id: int = me.data.id
	var saved := await player.rpc_profile_put({"owner_id": id, "version": 0, "data": {"level": 1}})
	if not saved.has("data"):
		return 0
	var win := await player.rpc_match_move({"match_id": match_id, "version": 4, "take": 3})
	if not win.has("data") or win.data.winner_id != id:
		return 0
	print("saved")

	for count in range(2):
		var action := "save" if count == 0 else "wait"
		if next_line() != action:
			return 0
		var reply: Dictionary
		if action == "save":
			reply = await player.rpc_profile_put({
				"owner_id": id, "version": saved.data.version, "data": {"level": 2}
			})
		else:
			reply = await player.rpc_notification_wait({"after": 0})
		if reply != DENIED:
			return 0
		player.queue_free()
		print("signed-out")
		var login := await confirmed_login(me.data.name)
		if not login.has("data") or login.data.id != id:
			return 0
		player = new_player(login.data.token)
		var current := await player.rpc_auth_me({})
		if current != me:
			return 0
		# Read a fresh view. No replay of the save or winning move.
		var profile := await player.rpc_profile_get({"owner_id": id})
		var result := await player.rpc_match_get({"match_id": match_id})
		if not result.has("data") or result.data.winner_id != id or result.data.version != 5:
			return 0
		var wallet := await player.rpc_wallet_get({})
		var inbox := await player.rpc_notification_list({})
		if profile != saved or not wallet.has("data") or wallet.data.coins != 10 \
				or not inbox.has("data") or inbox.data.notifications.size() != count:
			return 0
		print("restored")

	if next_line() != "read" or await player.rpc_auth_me({}) != DENIED:
		return 0
	player.queue_free()
	print("signed-out")
	if await confirmed_login(me.data.name) != DENIED:
		return 0
	print("denied")
	return id


func switch_account(previous: int) -> bool:
	var player := new_player(next_line())
	var me := await player.rpc_auth_me({})
	if not me.has("data") or me.data.id == previous:
		return false
	var profile := await player.rpc_profile_get({"owner_id": previous})
	var wallet := await player.rpc_wallet_get({})
	var inbox := await player.rpc_notification_list({})
	if profile != {"status": 403, "error": "forbidden"} or not wallet.has("data") \
			or wallet.data.coins != 0 or not inbox.has("data") or inbox.data.notifications != []:
		return false
	var logout := await player.rpc_auth_logout({})
	return logout.has("data") and logout.data.revoked and await player.rpc_auth_me({}) == DENIED
