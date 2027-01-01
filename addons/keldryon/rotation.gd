# Keep pending credentials in private storage across process restarts.
extends Node

const Client = preload("./operations.gd")
var _port: Variant
var _busy := false


func _init(port: Variant) -> void:
	_port = Client.copy_target(port)


func rotate_secret(current: Dictionary, save: Callable) -> Dictionary:
	return await _start(current, save, false)


func resume_rotation(pending: Dictionary, save: Callable) -> Dictionary:
	return await _start(pending, save, true)


func _start(record: Dictionary, save: Callable, resume: bool) -> Dictionary:
	if _busy:
		return {"error": "busy"}
	var fields := ["name", "secret", "token"]
	if resume:
		fields.append("next")
	if not is_inside_tree() or not save.is_valid() or not record.has("id") \
			or record.has("next") != resume:
		return {"error": "invalid_input"}
	for key in fields:
		if not record.get(key) is String:
			return {"error": "invalid_input"}
	_busy = true
	var player := Client.new(_port, "player", record.token)
	var access := Client.new(_port)
	add_child(player)
	add_child(access)
	var result := await _rotate(player, access, record.duplicate(true), save, resume)
	player.queue_free()
	access.queue_free()
	_busy = false
	return result


static func _matches_account(record: Dictionary, data: Dictionary) -> bool:
	return record.id == data.id and record.name == data.name


static func _denied(reply: Dictionary) -> bool:
	return reply.get("status") == 401 and reply.get("error") == "unauthorized"


func _rotate(player: Client, access: Client, pending: Dictionary, save: Callable, resume: bool) -> Dictionary:
	if not resume:
		var proposal := await player.rpc_auth_rotate_begin({"secret": pending.secret})
		if not proposal.has("data"):
			return proposal
		if not _matches_account(pending, proposal.data):
			return {"error": "invalid_response"}
		pending.next = proposal.data.secret
		pending.expires_at = proposal.data.expires_at
		if not await save.call(pending.duplicate(true)):
			return {"error": "storage"}
	var changed := true
	var reply := await player.rpc_auth_rotate_confirm({"secret": pending.next})
	if _denied(reply):
		# Confirmation may have committed before the previous save failed.
		reply = await access.rpc_auth_login({"name": pending.name, "secret": pending.next})
		if _denied(reply):
			reply = await access.rpc_auth_login({"name": pending.name, "secret": pending.secret})
			changed = false
	if not reply.has("data"):
		return reply
	if not _matches_account(pending, reply.data):
		return {"error": "invalid_response"}
	var credentials: Dictionary = reply.data
	credentials.secret = pending.next if changed else pending.secret
	if not await save.call(credentials.duplicate(true)):
		return {"error": "storage"}
	return {"credentials": credentials, "changed": changed}
