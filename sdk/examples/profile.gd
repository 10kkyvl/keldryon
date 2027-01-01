extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	var port := OS.get_environment("PORT").to_int()
	var access := Client.new(port)
	root.add_child(access)
	var account := await access.rpc_auth_register({"name": "example_sdk_godot"})
	if not account.has("data"):
		quit(1)
		return
	var player := Client.new(port, "player", account.data.token)
	root.add_child(player)
	var id: int = account.data.id
	var saved := await player.rpc_profile_put({
		"owner_id": id, "version": 0, "data": {"level": 1}
	})
	var profile := await player.rpc_profile_get({"owner_id": id})
	var logout := await player.rpc_auth_logout({})
	if not saved.has("data") or not profile.has("data") or not logout.has("data") \
			or not logout.data.revoked or profile.data.version != saved.data.version \
			or profile.data.owner_id != id or profile.data.data != {"level": 1}:
		quit(1)
		return
	print("level=1")
	quit()
