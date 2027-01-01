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
		print("resume=ok")
	quit(0 if ok else 1)


func publish(host: Guest, seq: int) -> bool:
	if host.say(host.room, "step %d" % seq, seq) != OK:
		return false
	var echo := await host.next()
	return echo.get("event") == "message" and echo.get("seq") == seq


func exchange(host: Guest, peer: Guest, port: int) -> bool:
	if (await host.open(port, true)).get("event") != "hello":
		return false
	if (await peer.open(port, true)).get("event") != "hello":
		return false
	if host.create() != OK or (await host.next()).get("event") != "joined":
		return false
	if peer.join(host.room) != OK or (await peer.next()).get("room") != host.room:
		return false
	var original := peer.id
	peer.disconnect_for_resume()
	for seq in [1, 2]:
		if not await publish(host, seq):
			return false
	if (await peer.resume()).get("event") != "resumed" or peer.gap or peer.id != original:
		return false
	for seq in [1, 2]:
		var message := await peer.next()
		if message.get("cursor") != seq or message.get("seq") != seq:
			return false
	if peer.say(host.room, "ready", peer.next_sequence) != OK:
		return false
	if (await host.next()).get("seq") != 1:
		return false
	# Drop the connection before reading the sender's echo.
	peer.disconnect_for_resume()
	if (await peer.resume()).get("event") != "resumed" or peer.next_sequence != 2:
		return false
	var replay := await peer.next()
	if replay.get("from") != original or replay.get("cursor") != 3:
		return false
	if peer.say(host.room, "ready", 1) != OK or (await peer.next()).get("code") != "invalid_sequence":
		return false
	peer.disconnect_for_resume()
	for seq in range(3, 12):
		if not await publish(host, seq):
			return false
	if (await peer.resume()).get("event") != "resumed" or not peer.gap:
		return false
	if peer.cursor != 12 or peer.next_sequence != 2:
		return false
	# The host sends the current state after a gap.
	if not await publish(host, 12):
		return false
	var state := await peer.next()
	if state.get("cursor") != 13 or state.get("text") != "step 12":
		return false
	if peer.leave() != OK or (await peer.next()).get("event") != "left":
		return false
	peer.disconnect_for_resume()
	if (await peer.resume()).get("error") != "invalid_resume":
		return false
	peer.close()
	if (await peer.open(port, true)).get("event") != "hello" or peer.id == original:
		return false
	if peer.join(host.room) != OK or (await peer.next()).get("event") != "joined":
		return false
	if peer.cursor != 13 or peer.next_sequence != 1:
		return false
	if peer.leave() != OK or (await peer.next()).get("event") != "left":
		return false
	return host.leave() == OK and (await host.next()).get("event") == "left"
