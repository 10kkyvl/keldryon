extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
const Rotation = preload("res://addons/keldryon/rotation.gd")
var stored := {}


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	if await verify(OS.get_environment("PORT").to_int()):
		print("rotation=ok")
		quit()
	else:
		quit(1)


# This simulates storage. A game must save atomically before returning true.
func interrupt(record: Dictionary) -> bool:
	if not record.has("next"):
		return false
	stored = record
	return true


func persist(record: Dictionary) -> bool:
	stored = record
	return true


func verify(port: int) -> bool:
	var access := Client.new(port)
	var rotation := Rotation.new(port)
	root.add_child(access)
	root.add_child(rotation)
	var account := await access.rpc_auth_register({"name":"example_rotate_godot"})
	if not account.has("data"):
		return false
	var first := await rotation.rotate_secret(account.data, interrupt)
	if first.get("error") != "storage" or not stored.has("next"):
		return false
	var result := await rotation.resume_rotation(stored, persist)
	if not result.get("changed") or stored.has("next"):
		return false
	var player := Client.new(port, "player", stored.token)
	root.add_child(player)
	var me := await player.rpc_auth_me({})
	var sessions := await player.rpc_auth_sessions({})
	if not me.has("data") or me.data.id != account.data.id or not sessions.has("data"):
		return false
	# Only this test account is known to have no other devices.
	if sessions.data.sessions.size() != 2:
		return false
	for session in sessions.data.sessions:
		if not session.current:
			var revoked := await player.rpc_auth_revoke({"id": session.id})
			if not revoked.has("data") or not revoked.data.revoked:
				return false
	var logout := await player.rpc_auth_logout({})
	return logout.has("data") and logout.data.revoked
