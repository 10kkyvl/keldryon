extends SceneTree

const Guest = preload("res://addons/keldryon/guest.gd")


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	var host := Guest.new()
	var peer := Guest.new()
	root.add_child(host)
	root.add_child(peer)
	var ok := await exchange(host, peer, OS.get_environment("PORT").to_int())
	peer.close()
	host.close()
	if ok:
		print("guest=ok")
	quit(0 if ok else 1)


func exchange(host: Guest, peer: Guest, port: int) -> bool:
	if (await host.open(port)).get("event") != "hello":
		return false
	if (await peer.open(port)).get("event") != "hello" or peer.id == host.id:
		return false
	if host.create() != OK or (await host.next()).get("event") != "joined":
		return false
	if peer.join(host.room) != OK or (await peer.next()).get("room") != host.room:
		return false
	var event := {"event": "message", "room": host.room, "text": "hello", "from": host.id}
	if host.say(host.room, "hello") != OK or await host.next() != event or await peer.next() != event:
		return false
	if peer.leave() != OK or await peer.next() != {"event": "left"}:
		return false
	var before := peer.id
	peer.close()
	if (await peer.open(port)).get("event") != "hello" or peer.id == before:
		return false
	return peer.say(host.room, "hello") == OK \
		and await peer.next() == {"event": "error", "code": "not_member"}
