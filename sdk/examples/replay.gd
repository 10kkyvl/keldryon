extends SceneTree
const Client = preload("res://addons/keldryon/operations.gd")


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	var port := OS.get_environment("PORT").to_int()
	var access := Client.new(port)
	root.add_child(access)
	var account := await access.rpc_auth_register({"name":"example_replay_godot"})
	if not account.has("data"):
		quit(1)
		return
	var player := Client.new(port, "player", account.data.token)
	root.add_child(player)
	var key := {"owner_id":account.data.id, "name":"slot"}
	var request := {
		"request_id": Crypto.new().generate_random_bytes(16).hex_encode(),
		"puts": [key.merged({"version":0, "data":{"level":1}})]
	}
	var first := await player.rpc_object_batch(request)
	var replay := await player.rpc_object_batch(request)
	var slot := await player.rpc_object_get(key)
	var logout := await player.rpc_auth_logout({})
	if not first.has("data") or not slot.has("data") or first != replay \
			or first.data.request_id != request.request_id or first.data.versions != [slot.data.version] \
			or slot.data.data != {"level":1} or not logout.has("data") or not logout.data.revoked:
		quit(1)
		return
	print("replay=ok")
	quit()
