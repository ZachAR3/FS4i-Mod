# Protocol layer (autoload "Link"): JSON lines over the BLE UART service, see PROTOCOL.md
extends Node

signal link_status(text : String)
signal online(on : bool)
signal message(msg : Dictionary) # every JSON object from the transmitter except the status stream
signal live(st : Dictionary) # status stream ("t":"st"), ~5 Hz
signal rssi(dbm : int) # phone-side BLE signal strength, every 2 s

var transport
var is_online := false
var _buf := PackedByteArray()


func _ready() -> void:
	transport = preload("res://Scripts/TransportFsble.gd").new()
	add_child(transport)
	transport.status_changed.connect(link_status.emit)
	transport.connected.connect(_on_connected)
	transport.disconnected.connect(_on_disconnected)
	transport.received.connect(_on_bytes)
	transport.rssi_changed.connect(rssi.emit)
	link_status.connect(func(t): print("[FSI4] status: ", t))
	start.call_deferred()


func _notification(what : int) -> void:
	# Godot stops polling the plugin in the background, so pause the status stream instead of letting it pile up
	if what == NOTIFICATION_APPLICATION_PAUSED:
		send({"cmd": "stream", "on": false})
	elif what == NOTIFICATION_APPLICATION_RESUMED:
		send({"cmd": "stream", "on": true})


func start() -> void:
	transport.start("FSi4-TX")


# The plugin splits to the negotiated MTU and keeps one write in flight
func send(obj : Dictionary) -> bool:
	return is_online && transport.write((JSON.stringify(_intify(obj)) + "\n").to_utf8_buffer())


# Godot's JSON makes every number a float ("0.0"), which the firmware's integer fields reject, so whole numbers go back to int
static func _intify(v):
	if v is Dictionary:
		var d := {}
		for k in v:
			d[k] = _intify(v[k])
		return d
	if v is Array:
		return v.map(_intify)
	if v is float && is_equal_approx(v, roundf(v)) && absf(v) < 1e15:
		return int(v)
	return v


func _on_connected() -> void:
	is_online = true
	_buf.clear()
	online.emit(true)
	# A bonded gamepad link survives the app being killed, so the stream may still be off
	send({"cmd": "stream", "on": true})
	send({"cmd": "hello"})
	send({"cmd": "get_model"})
	send({"cmd": "get_radio"})


func _on_disconnected() -> void:
	is_online = false
	# A half-received line must not be glued to the next connection's first reply
	_buf.clear()
	online.emit(false)


func _on_bytes(d : PackedByteArray) -> void:
	_buf.append_array(d)
	while true:
		var i := _buf.find(10) # '\n'
		if i < 0:
			break
		var line := _buf.slice(0, i).get_string_from_utf8()
		_buf = _buf.slice(i + 1)
		var m = _intify(JSON.parse_string(line))
		if !(m is Dictionary):
			continue
		if m.get("t", "") == "st":
			live.emit(m)
		else:
			print("[FSI4] rx ", line)
			message.emit(m)
