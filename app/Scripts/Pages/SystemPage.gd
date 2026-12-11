# System page: transmitter mode, about and the raw command box.
extends ScrollContainer

const MODES := [["fly", "FLY", "Radio control + app link"], ["sim", "SIM", "Bluetooth gamepad for simulators"],
	["config", "CONFIG", "Wi-Fi for firmware updates (OTA)"]]

var mode_btns := {}
var about_lbl : Label


func _ready() -> void:
	var v := Tools.page(self)
	var c := Tools.card(v, "Transmitter mode")
	c.add_child(Tools.wrap_lbl("Switching reboots the transmitter. The app reconnects by itself."))
	for m in MODES:
		var key : String = m[0]
		var b := Button.new()
		b.focus_mode = FOCUS_NONE
		b.toggle_mode = true
		b.alignment = HORIZONTAL_ALIGNMENT_LEFT
		b.text = "%s\n%s" % [m[1], m[2]]
		b.custom_minimum_size.y = 66
		b.pressed.connect(func():
			b.set_pressed_no_signal(str(Globals.last_st.get("mode", "")).to_lower() == key)
			Tools.confirm("Restart in %s mode?" % m[1], m[2] + ".", "Restart", func(): Tools.send({"cmd": "mode", "to": key})))
		c.add_child(b)
		mode_btns[key] = b

	c = Tools.card(v, "About")
	var h := Tools.hbox(12)
	about_lbl = Tools.lbl("Not connected", "", true)
	about_lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	h.add_child(about_lbl)
	h.add_child(Tools.btn("Reconnect", func():
		Link.transport.stop()
		Link.start.call_deferred()
		Tools.toast("Reconnecting...")))
	c.add_child(h)

	c = Tools.section(v, "Developer", "raw commands")
	c.add_child(Tools.wrap_lbl("Send a raw JSON command (see PROTOCOL.md). Replies are logged and shown here."))
	var raw := LineEdit.new()
	raw.placeholder_text = '{"cmd":"status"}'
	raw.custom_minimum_size.y = 44
	c.add_child(raw)
	var dev_lbl := Tools.note(c, "")
	dev_lbl.add_theme_font_size_override("font_size", 12)
	var send_raw := func(_t = ""):
		var o = JSON.parse_string(raw.text)
		if !(o is Dictionary):
			Tools.say(dev_lbl, "not valid JSON")
		elif Tools.send(o):
			Tools.say(dev_lbl, "sent " + raw.text)
	raw.text_submitted.connect(send_raw)
	c.add_child(Tools.btn("Send", send_raw))
	Link.message.connect(func(m): Tools.say(dev_lbl, JSON.stringify(m).left(400)))


# Updates from Main


func update_mode_btns(mode : String) -> void:
	mode = mode.to_lower()
	for k in mode_btns:
		mode_btns[k].set_pressed_no_signal(k == mode)


func update_about() -> void:
	about_lbl.text = "Firmware %s" % Globals.hello.get("fw", "?")
