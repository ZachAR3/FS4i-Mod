# Bluetooth transport on our own Java plugin "FSBLE" (android_plugin/).
# The plugin scans, connects, subscribes, reconnects and chunks writes itself, here we only poll its event queue.
extends Node

signal status_changed(text : String)
signal connected
signal disconnected
signal received(data : PackedByteArray)
signal rssi_changed(dbm : int)

var ble : Object = null


func _process(_dt : float) -> void:
	if ble == null:
		return
	var events : String = ble.poll()
	# One "kind|data" event per line
	for line in events.split("\n", false):
		var bar := line.find("|")
		var data := line.substr(bar + 1)
		match line.substr(0, bar):
			"status": status_changed.emit(data)
			"up":
				status_changed.emit("connected")
				connected.emit()
			"down":
				status_changed.emit("lost: " + data)
				disconnected.emit()
			"rx": received.emit(Marshalls.base64_to_raw(data))
			"rssi": rssi_changed.emit(int(data))


func start(device_name : String) -> void:
	if !Engine.has_singleton("FSBLE"):
		status_changed.emit("Bluetooth plugin missing (FSBLE) - Android build only")
		return
	ble = Engine.get_singleton("FSBLE")
	ble.start(device_name)


func stop() -> void:
	if ble:
		ble.stop()


func ask_permissions() -> void:
	if ble:
		ble.askPermissions()


func open_settings() -> void:
	if ble:
		ble.openSettings()


func pair_gamepad() -> String:
	return ble.pairGamepad() if ble else "Android only"


# 10 none, 11 bonding, 12 bonded, -1 not connected
func bond_state() -> int:
	return ble.bondState() if ble else -1


func write(data : PackedByteArray) -> bool:
	return ble != null && ble.send(data)
