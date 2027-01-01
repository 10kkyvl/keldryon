extends SceneTree

const Guest = preload("res://addons/keldryon/guest.gd")
const BAD := {"error": "invalid_response"}


func _initialize() -> void:
	run.call_deferred()


func run() -> void:
	var client := Guest.new()
	root.add_child(client)
	var success := await verify(client)
	client.close()
	if success:
		print("guest checks OK")
	quit(0 if success else 1)


func verify(client: Guest) -> bool:
	if client._accept({"event": 3, "id": 1}, true) != BAD:
		return false
	var code := "a".repeat(32)
	for invalid in [
		{"event": "message", "from": 1, "room": 42, "text": "hello"},
		{"event": "message", "from": 1, "room": code, "text": ""},
		{"event": "message", "from": 1, "room": code, "text": "я".repeat(513)}
	]:
		var joined := {"event": "joined", "room": code}
		if client._accept(joined, false) != joined:
			return false
		if client._accept(invalid, false) != BAD or client.room != "":
			return false
	var port := OS.get_environment("PORT").to_int()
	if (await client.open(port)).get("event") != "hello" or client.create() != OK:
		return false
	if (await client.next()).get("event") != "joined":
		return false
	var expected := {"event":"message", "from":client.id, "room":client.room, "text":"hello"}
	# A normal pause in play can exceed the six-second admission timeout.
	create_timer(7).timeout.connect(func(): client.say(client.room, "hello"))
	if await client.next() != expected:
		return false
	client.close()
	return await client.next() == {"error": "closed"}
