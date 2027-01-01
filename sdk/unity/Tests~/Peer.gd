extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
var port := OS.get_environment("PORT").to_int()


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	var access := Client.new(port)
	root.add_child(access)
	var account := await access.rpc_auth_register({"name": "sparks_godot"})
	if not account.has("data"):
		quit(1)
		return
	var player := Client.new(port, "player", account.data.token)
	root.add_child(player)
	var ticket := await player.rpc_queue_join({"region": "local", "turn_seconds": 60})
	if ticket.get("data", {}).get("state") != "queued":
		quit(1)
		return
	print("queued")
	while ticket.data.state == "queued":
		await create_timer(0.05).timeout
		ticket = await player.rpc_match_current({})
		if not ticket.has("data"):
			quit(1)
			return
	var id: int = ticket.data.match_id
	var ready := await player.rpc_match_ready({"match_id": id, "accept": true})
	if not ready.has("data") or ready.data.first_id != account.data.id:
		quit(1)
		return
	var version := 0
	while true:
		var reply := await player.rpc_match_get({"match_id": id})
		if not reply.has("data"):
			break
		var game: Dictionary = reply.data
		if game.state == "finished" and game.remaining == 0 and game.version == 6 \
				and version == 6 and game.winner_id == game.second_id:
			var logout := await player.rpc_auth_logout({})
			if not logout.has("data") or not logout.data.revoked:
				break
			print("finished v6 second")
			quit()
			return
		if game.state == "playing" and game.turn_id == account.data.id and game.version == version:
			var moved := await player.rpc_match_move({
				"match_id": id, "version": version, "take": 1 if version == 4 else 3
			})
			if not moved.has("data") or moved.data.version != version + 1:
				break
			version += 2
		elif game.state not in ["playing", "ready"]:
			break
		await create_timer(0.05).timeout
	quit(1)
