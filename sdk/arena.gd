# Native Godot. Web exports cannot set the authorization header.
extends Node

const Client = preload("./client.gd")
const STATE := {
	"event": "string", "match_id": "number", "ticks": "number", "positions": ["number"],
	"terminal": "boolean", "winner_id": "number?", "inputs?": ["number"],
}
const ACTIVE := {
	"seat": "number", "epoch": "number", "ready": "boolean", "accepted": ["number"],
	"mode": "string", "held": ["boolean"],
}

var _socket: WebSocketPeer
var _match: int
var _active: bool
var _tick := -1
var _reading := false
var _stopped := "closed"


func _process(_delta: float) -> void:
	if _socket and _socket.get_ready_state() != WebSocketPeer.STATE_CLOSED:
		_socket.poll()


func _exit_tree() -> void:
	close()


func _stop(code: String) -> Dictionary:
	_stopped = code
	if _socket:
		_socket.close(-1)
		_socket = null
	return {"error": code}


func close() -> void:
	if _socket:
		_stop("cancelled")


# Use only the address configured by the caller for this logical name.
func open(match_id: int, ticket: Dictionary, ports: Dictionary) -> Dictionary:
	var name_in_map = ticket.get("server")
	if not name_in_map is String or not ports.has(name_in_map):
		return {"error": "unknown_server"}
	for target in ports.values():
		if typeof(target) != typeof(ports[name_in_map]):
			return {"error": "invalid_input"}
	return await _connect_to(ports[name_in_map], ticket.get("ticket"), match_id, false)


func open_active(port: Variant, token: String, match_id: int) -> Dictionary:
	return await _connect_to(port, token, match_id, true)


func _connect_to(port: Variant, token: Variant, match_id: int, active: bool) -> Dictionary:
	if _socket or _reading:
		return {"error": "busy"}
	if not is_inside_tree():
		return {"error": "closed"}
	if Client.origin(port).is_empty():
		return {"error": "invalid_port"}
	if match_id < 1 or match_id > Client.MAX_SAFE:
		return {"error": "invalid_input"}
	var format := RegEx.create_from_string("^[a-f0-9]{%d}\\z" % (64 if active else 32))
	if not token is String or not format.search(token):
		return {"error": "invalid_credentials"}
	_active = active
	_match = match_id
	_tick = -1
	_socket = WebSocketPeer.new()
	_socket.max_queued_packets = 32
	_socket.inbound_buffer_size = 65536
	_socket.outbound_buffer_size = 65536
	var headers := PackedStringArray(["Authorization: Bearer " + token])
	if active:
		headers.append("X-Keldryon-Match: " + str(match_id))
	_socket.handshake_headers = headers
	var url := Client.origin(port).replace("http:", "ws:").replace("https:", "wss:")
	if _socket.connect_to_url(url + "/arena", Client.tls(port)) != OK:
		return _stop("transport")
	var deadline := Time.get_ticks_msec() + 6000
	_reading = true
	while _socket and _socket.get_ready_state() == WebSocketPeer.STATE_CONNECTING:
		if Time.get_ticks_msec() >= deadline:
			_reading = false
			return _stop("timeout")
		await get_tree().process_frame
	_reading = false
	if not _socket:
		return {"error": _stopped}
	if _socket.get_ready_state() != WebSocketPeer.STATE_OPEN:
		# WebSocketPeer does not expose HTTP rejection status.
		return _stop("transport")
	return {"connected": true}


func send(run: bool, seq := 0) -> Dictionary:
	if not _socket:
		return {"error": _stopped}
	if _socket.get_ready_state() != WebSocketPeer.STATE_OPEN:
		return _stop("transport")
	var command := {"run": run}
	if _active:
		if seq < 1 or seq > 512:
			return {"error": "invalid_input"}
		command.seq = seq
	elif seq != 0:
		return {"error": "invalid_input"}
	if _socket.send_text(JSON.stringify(command)) != OK:
		return _stop("transport")
	return {"sent": true}


func next() -> Dictionary:
	if _reading:
		return {"error": "busy"}
	_reading = true
	var result := await _read()
	_reading = false
	return result


func _read() -> Dictionary:
	var deadline := Time.get_ticks_msec() + 30000
	while _socket:
		if _socket.get_available_packet_count() > 0:
			var packet := _socket.get_packet()
			if not _socket.was_string_packet() or packet.size() > 8192:
				return _stop("invalid_response")
			var shape := STATE.merged(ACTIVE) if _active else STATE
			var reply := Client.decode(200, packet.get_string_from_utf8(), shape)
			if not reply.has("data") or not _valid(reply.data):
				return _stop("invalid_response")
			_tick = reply.data.ticks
			if reply.data.terminal:
				_stop("closed")
			return reply.data
		if _socket.get_ready_state() == WebSocketPeer.STATE_CLOSED:
			return _stop("transport")
		if Time.get_ticks_msec() >= deadline:
			return _stop("timeout")
		await get_tree().process_frame
	return {"error": _stopped}


static func _index(value: Variant, limit: int) -> bool:
	return value is int and value >= 0 and value <= limit


func _valid(s: Dictionary) -> bool:
	if s.event != "state" or s.match_id != _match or not _index(s.ticks, 240) or s.positions.size() != 2:
		return false
	var x = s.positions[0]
	var y = s.positions[1]
	if not _index(x, mini(s.ticks, 10)) or not _index(y, mini(s.ticks, 10)):
		return false
	var reached: bool = x == 10 or y == 10
	if s.terminal != (reached or (_active and s.mode == "fixed" and s.ticks == 240)):
		return false
	if reached and x != y:
		if not s.winner_id is int or s.winner_id < 1:
			return false
	elif s.winner_id != null:
		return false
	if s.has("inputs") != (_active or s.terminal):
		return false
	if s.has("inputs"):
		if s.inputs.size() != s.ticks:
			return false
		for mask in s.inputs:
			if not _index(mask, 3):
				return false
			x -= mask & 1
			y -= mask >> 1
		if x != 0 or y != 0:
			return false
	if not _active:
		return s.ticks == _tick + 1
	return s.ticks >= _tick and _index(s.seat, 1) and s.epoch is int and s.epoch > 0 \
		and s.mode in ["turn", "fixed"] and s.held.size() == 2 and s.accepted.size() == 2 \
		and _index(s.accepted[0], 512) and _index(s.accepted[1], 512)
