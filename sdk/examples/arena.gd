extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
const Arena = preload("res://addons/keldryon/arena.gd")


func _initialize() -> void:
	play.call_deferred()


func play() -> void:
	var token := OS.read_string_from_stdin(128).strip_edges()
	var port := OS.get_environment("PORT").to_int()
	var player := Client.new(port, "player", token)
	var arena := Arena.new()
	root.add_child(player)
	root.add_child(arena)
	var id := OS.get_environment("MATCH_ID").to_int()
	var ports := {"local": OS.get_environment("ARENA_PORT").to_int()}
	var opened: Dictionary
	if OS.get_environment("ACTIVE") == "1":
		opened = await arena.open_active(port, token, id)
	else:
		var seat := await player.rpc_arena_ticket({"match_id": id})
		if not seat.has("data"):
			quit(1)
			return
		opened = await arena.open(id, seat.data, ports)
	var ok := false
	if opened.has("connected"):
		ok = await race(arena, player, OS.get_environment("RUN") == "1")
	arena.close()
	if ok:
		print("arena=ok")
	quit(0 if ok else 1)


func race(arena: Arena, player: Client, run: bool) -> bool:
	while true:
		var state := await arena.next()
		if state.has("error"):
			return false
		if state.terminal:
			var pair := await player.rpc_match_get({"match_id": state.match_id})
			return pair.has("data") and state.winner_id == pair.data.first_id and state.positions == [10, 0]
		if state.has("accepted"):
			if not state.ready:
				continue
			var seq: int = state.accepted[state.seat] + 1
			if seq == 1 or (state.mode == "turn" and run):
				if arena.send(run, seq).has("error"):
					return false
		elif state.ticks == 0 and arena.send(run).has("error"):
			return false
	return false
