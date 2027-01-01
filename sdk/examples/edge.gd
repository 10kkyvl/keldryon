extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
const Guest = preload("res://addons/keldryon/guest.gd")


func _initialize() -> void:
	check.call_deferred()


func check() -> void:
	var login := OS.read_string_from_stdin(256).strip_edges().split(" ")
	var ca := X509Certificate.new()
	if ca.load(OS.get_environment("EDGE_CA")) != OK:
		quit(1)
		return
	var a := Client.https(OS.get_environment("EDGE_A"), ca)
	var access := Client.new(a)
	root.add_child(access)
	var signed := await access.rpc_auth_login({"name": login[0], "secret": login[1]})
	if not signed.has("data"):
		quit(1)
		return
	var token: String = signed.data.token
	var player := Client.new(a, "player", token)
	var guest := Guest.new()
	var bad := Client.new(Client.https(OS.get_environment("EDGE_BAD"), ca), "player", token)
	root.add_child(player)
	root.add_child(guest)
	root.add_child(bad)
	var ok := await exercise(player, guest, bad, a, ca)
	guest.close()
	if ok:
		print("edge=ok")
	quit(0 if ok else 1)


func exercise(player: Client, guest: Guest, bad: Client, a: Variant, ca: X509Certificate) -> bool:
	var me := await player.rpc_auth_me({})
	if not me.has("data"):
		return false
	var profile := await player.rpc_profile_get({"owner_id": me.data.id})
	if profile.get("data", {}).get("owner_id") != me.data.id:
		return false
	if (await guest.open(a)).get("event") != "hello":
		return false
	if guest.create() != OK or (await guest.next()).get("event") != "joined":
		return false
	guest.close()
	if (await bad.rpc_auth_me({})).get("error") != "transport":
		return false
	var entry := OS.get_environment("NODE_A")
	var nodes := {entry: a}
	var move := {"match_id": OS.get_environment("MATCH_ID").to_int(), "version": 0, "take": 1}
	if (await player.routed_move(nodes, entry, move)).get("error") != "unknown_node":
		return false
	nodes[OS.get_environment("NODE_B")] = Client.https(OS.get_environment("EDGE_B"), ca)
	var result := await player.routed_move(nodes, entry, move)
	return result.get("source") == "snapshot" and result.snapshot.version == 1 and result.snapshot.last_take == 1
