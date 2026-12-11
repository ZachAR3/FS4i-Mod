# FSi4-TX companion app: the frame around the pages (header, nav, save bar, toast). Each page builds itself in code
# (Scripts/Pages, blocks in Tools.gd, theme in UI/Style.gd). Talks to the transmitter through the Link autoload
# (JSON lines over BLE, see PROTOCOL.md) and hands what arrives to the pages.
extends Control

const S := preload("res://Scripts/UI/Style.gd")

var link_text := "starting..."
var phone_rssi := 0

# Layout nodes
var frame : MarginContainer
var pill : PanelContainer
var pill_dot : Label
var pill_lbl : Label
var sub_lbl : Label
var pages := {}
var nav_group := ButtonGroup.new()
var save_bar : PanelContainer
var live_page : ScrollContainer
var model_page : ScrollContainer
var radio_page : ScrollContainer
var system_page : ScrollContainer


func _ready() -> void:
	theme = S.build()
	get_tree().root.theme = theme
	RenderingServer.set_default_clear_color(S.BG)
	Globals.demo = "--demo" in OS.get_cmdline_user_args() || FileAccess.file_exists("user://demo")

	var bg := Panel.new()
	bg.set_anchors_preset(PRESET_FULL_RECT)
	add_child(bg)
	frame = MarginContainer.new()
	frame.set_anchors_preset(PRESET_FULL_RECT)
	add_child(frame)
	var col := VBoxContainer.new()
	col.add_theme_constant_override("separation", 0)
	frame.add_child(col)

	col.add_child(_header())
	var stack := Control.new()
	stack.size_flags_vertical = SIZE_EXPAND_FILL
	stack.clip_contents = true
	col.add_child(stack)
	live_page = _add_page(stack, "Live", preload("res://Scenes/Pages/LivePage.tscn"))
	model_page = _add_page(stack, "Model", preload("res://Scenes/Pages/ModelPage.tscn"))
	radio_page = _add_page(stack, "Radio", preload("res://Scenes/Pages/RadioPage.tscn"))
	system_page = _add_page(stack, "System", preload("res://Scenes/Pages/SystemPage.tscn"))
	model_page.changed.connect(_on_model_changed)
	col.add_child(_save_bar())
	col.add_child(_nav())
	Tools.attach(self, frame)
	_show_page("Live")

	get_viewport().size_changed.connect(_apply_safe_area)
	_apply_safe_area.call_deferred()

	Link.link_status.connect(_on_link_status)
	Link.online.connect(_on_online)
	Link.rssi.connect(func(d): phone_rssi = d; _update_pill())
	Link.live.connect(_on_live)
	Link.message.connect(_on_message)
	_update_pill()
	if Globals.demo:
		_start_demo()


# Frame: header, pages, nav, save bar, toast


# The app draws edge-to-edge on Android, so keep content out of the status and nav bars
func _apply_safe_area() -> void:
	var vp := get_viewport_rect().size
	var win := Vector2(DisplayServer.window_get_size())
	var top := 10.0
	var bottom := 0.0
	if OS.get_name() == "Android" && win.x > 0:
		var k := vp.x / win.x
		var safe := DisplayServer.get_display_safe_area()
		var scr := Vector2(DisplayServer.screen_get_size())
		var off := scr.y - win.y # > 0 when the system already insets our window
		top = max(10.0, (safe.position.y - off) * k + 4)
		bottom = max(0.0, (scr.y - safe.end.y) * k)
		print("[FSI4] safe area ", safe, " screen ", scr, " window ", win, " -> top ", top, " bottom ", bottom)
	frame.add_theme_constant_override("margin_top", int(top))
	frame.add_theme_constant_override("margin_bottom", int(bottom))


func _header() -> Control:
	var m := MarginContainer.new()
	for side in ["left", "right"]:
		m.add_theme_constant_override("margin_" + side, 16)
	m.add_theme_constant_override("margin_bottom", 10)
	var v := Tools.vbox(4)
	m.add_child(v)
	var h := Tools.hbox(10)
	v.add_child(h)
	h.add_child(Tools.lbl("FSi4-TX", "Title", true))
	pill = PanelContainer.new()
	pill.size_flags_vertical = SIZE_SHRINK_CENTER
	var ph := Tools.hbox(6)
	pill.add_child(ph)
	pill_dot = Tools.lbl("●")
	pill_dot.add_theme_font_size_override("font_size", 12)
	pill_lbl = Tools.lbl("")
	pill_lbl.add_theme_font_size_override("font_size", 14)
	ph.add_child(pill_dot)
	ph.add_child(pill_lbl)
	h.add_child(pill)
	sub_lbl = Tools.lbl("", "Muted")
	sub_lbl.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	sub_lbl.custom_minimum_size.x = 50
	v.add_child(sub_lbl)
	return m


func _update_pill() -> void:
	var col := S.WARN
	var txt := "Searching"
	var lt := link_text.to_lower()
	var perm := "permission needed" in lt || "denied" in lt
	if Globals.online:
		col = S.OK
		txt = "Connected" + (" · %d dBm" % phone_rssi if phone_rssi != 0 else "")
	elif perm:
		col = S.BAD
		txt = "No permission"
	elif lt.begins_with("lost") || "is off" in lt || "missing" in lt || "error" in lt || "no bluetooth" in lt:
		col = S.BAD
		txt = "Lost" if lt.begins_with("lost") else "No Bluetooth"
	elif "connect" in lt || "setting up" in lt:
		txt = "Connecting"
	pill.add_theme_stylebox_override("panel", S.box(Color(col, 0.15), 14, 12, 6))
	pill_dot.add_theme_color_override("font_color", col)
	pill_lbl.add_theme_color_override("font_color", col.lightened(0.25))
	pill_lbl.text = txt
	if Globals.online:
		var fw := "fw %s" % Globals.hello.get("fw", "?") if Globals.hello else ""
		var nm : String = Globals.last_st.get("name", Globals.model.get("name", ""))
		var parts := PackedStringArray()
		for x in [nm, str(Globals.last_st.get("mode", Globals.hello.get("mode", ""))).to_upper(), fw]:
			if x != "":
				parts.append(x)
		sub_lbl.text = "  ·  ".join(parts)
	else:
		sub_lbl.text = link_text

	live_page.update_waiting(lt, perm)


func _add_page(stack : Control, pname : String, scene : PackedScene) -> ScrollContainer:
	var page : ScrollContainer = scene.instantiate()
	page.set_anchors_preset(PRESET_FULL_RECT)
	stack.add_child(page)
	pages[pname] = page
	return page


func _nav() -> Control:
	var p := PanelContainer.new()
	p.add_theme_stylebox_override("panel", S.box(S.CARD, 0, 8, 6))
	var h := Tools.hbox(6)
	p.add_child(h)
	var nav_style := S.box(Color(S.ACCENT, 0.16), 12, 4, 8)
	for pname in ["Live", "Model", "Radio", "System"]:
		var b := Button.new()
		b.text = pname
		b.toggle_mode = true
		b.button_group = nav_group
		b.focus_mode = FOCUS_NONE
		b.theme_type_variation = "Flat"
		b.add_theme_stylebox_override("pressed", nav_style)
		b.add_theme_stylebox_override("hover_pressed", nav_style)
		b.add_theme_font_size_override("font_size", 15)
		b.custom_minimum_size.y = 54
		b.size_flags_horizontal = SIZE_EXPAND_FILL
		b.pressed.connect(func(): _show_page(pname))
		h.add_child(b)
	return p


func _show_page(pname : String) -> void:
	for k in pages:
		pages[k].visible = k == pname
	for b in nav_group.get_buttons():
		b.set_pressed_no_signal(b.text == pname)


func _save_bar() -> Control:
	save_bar = PanelContainer.new()
	save_bar.add_theme_stylebox_override("panel", S.box(S.CARD2, 0, 14, 8))
	var h := Tools.hbox(8)
	save_bar.add_child(h)
	var l := Tools.lbl("Unsaved model changes", "", true)
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	h.add_child(l)
	h.add_child(Tools.btn("Undo", func(): model_page.set_model(JSON.parse_string(Globals.model_saved), Globals.model_idx)))
	h.add_child(Tools.btn("Save to TX", model_page.save_model, "Accent"))
	save_bar.visible = false
	return save_bar


# Demo data (desktop / screenshots)


func _start_demo() -> void:
	Globals.online = true
	link_text = "demo"
	phone_rssi = -58
	var outputs := []
	for i in 8:
		outputs.append({"reverse": i == 1, "subtrim": 0, "min": 100, "max": 100, "speed_ms": 0, "failsafe": 1000 if i == 2 else null})
	var fm := {"name": "normal", "rates": [{"rate": 100, "expo": 30}, {"rate": 100, "expo": 30}, {"rate": 100, "expo": 0}],
		"trims": [0, 0, 0, 0], "flap": 0}
	_on_message({"t": "hello", "fw": "0.4.0", "mode": "fly", "model": 0, "models": ["Trainer", "Glider", "Model 3"]})
	_on_message({"t": "model", "idx": 0, "model": {"name": "Trainer", "wing": "normal", "tail": "normal", "ail_diff": 0,
		"ail_to_rud": 0, "flap_to_ele": 0, "flight_modes": [fm, fm.duplicate(true)],
		"fm_source": {"src": "aux", "n": 2}, "throttle": {"curve": [-1000, -500, 0, 500, 1000], "cut": {"src": "aux", "n": 3}, "cut_us": 1000},
		"mixes": [], "logic": [], "outputs": outputs, "channels": ["out0", "out1", "out2", "out3", "aux0", "aux1", "aux4", "aux5"].map(model_page.src_of),
		"timers": [{"name": "Flight", "mode": {"run": "throttle_above", "pct": 10}, "countdown_s": 300}, {"name": "", "mode": {"run": "always"}, "countdown_s": 0}],
		"send_failsafe": true, "telemetry": true, "button": {"mode": "toggle"}}})
	_on_message({"t": "radio", "radio": {"cal": [{"min": 1000, "center": 1500, "max": 2000}, {"min": 1000, "center": 1500, "max": 2000},
		{"min": 1000, "center": 1500, "max": 2000}, {"min": 1000, "center": 1500, "max": 2000}], "active_model": 0, "ble_dbm": -12}})
	var t := Timer.new()
	t.wait_time = 0.2
	t.autostart = true
	add_child(t)
	# Counter in an array, lambdas capture locals by value
	var k := [0]
	t.timeout.connect(func():
		k[0] += 1
		var a : float = k[0] * 0.1
		var sticks := [roundi(sin(a) * 600), roundi(cos(a * 0.7) * 400), roundi(-300 + sin(a * 0.3) * 500), roundi(sin(a * 1.3) * 200)]
		var out := []
		for i in 8:
			out.append(1500 + (sticks[i] / 2 if i < 4 else [-500, 0, 500, 500][i - 4]))
		_on_live({"t": "st", "mode": "fly", "model": 0, "name": "Trainer", "fm": 0, "fm_name": "normal",
			"raw": [1500 + sticks[0] / 2, 1500 + sticks[1] / 2, 1500 + sticks[2] / 2, 1500 + sticks[3] / 2],
			"sticks": sticks, "out": out, "aux": [-1000, 0, -1000, -1000, -1000, -1000, -1000, -1000], "button": 1000, "ppm": true,
			"armed": true, "cut": false, "range": false, "pkts": k[0] * 76, "timers": [k[0] / 5, 125], "cal": false,
			"rx": {"v": 5.02, "rssi": -61, "lq": 98, "age_ms": 40, "n": k[0]}}))
	_update_pill()


# Link callbacks


func _on_link_status(t : String) -> void:
	link_text = t
	_update_pill()


func _on_online(on : bool) -> void:
	Globals.online = on
	if !on:
		Globals.last_st = {}
		live_page.clear()
	_update_pill()


func _on_live(st : Dictionary) -> void:
	var first := Globals.last_st.is_empty()
	Globals.last_st = st
	live_page.show_live(st, first)
	radio_page.show_live(st, first)
	system_page.update_mode_btns(str(st.get("mode", "")))
	if first:
		_update_pill()


func _on_message(m : Dictionary) -> void:
	match m.get("t", ""):
		"hello":
			Globals.hello = m
			Globals.model_names = m.get("models", [])
			# Another slot became active behind our back: unsaved edits belong to the old one
			if int(m.get("model", 0)) != Globals.model_idx:
				Globals.model_reload = true
			Globals.model_idx = int(m.get("model", 0))
			system_page.update_mode_btns(str(m.get("mode", "")))
			model_page.build()
			_update_pill()
		"models":
			Globals.model_names = m.get("names", [])
			Globals.model_idx = int(m.get("active", Globals.model_idx))
			model_page.build()
		"model":
			var idx := int(m.get("idx", 0))
			var tx_model = m.get("model", {})
			# Every reconnect asks for the model again: keep unsaved edits, only note what the TX has
			if save_bar.visible && idx == Globals.model_idx && !Globals.model_reload && tx_model is Dictionary:
				Globals.model_saved = JSON.stringify(tx_model)
				# The binding is never a pending edit, and a bind just done must survive the next save
				if tx_model.has("binding"):
					Globals.model["binding"] = tx_model["binding"].duplicate(true)
				_on_model_changed()
			else:
				model_page.set_model(tx_model, idx)
			Globals.model_reload = false
		"radio":
			Globals.radio = m.get("radio", {})
			radio_page.update_radio()
			system_page.update_about()
			Tools.send({"cmd": "rf"})
		"rf":
			model_page.apply_rf(m)
			Tools.say(radio_page.rf_vco_lbl, "VCO ref [00,50,A0,fb]: %s\nhop banks: %s" % [m.get("vco_ref", []), m.get("vco_banks", [])])
			print("[FSI4] rf ", JSON.stringify(m))
		"bind":
			var ok : bool = m.get("ok", false)
			if !ok:
				model_page.set_bind_text("Bind failed: %s" % m.get("msg", ""))
			elif m.get("two_way", true):
				model_page.set_bind_text("Bound - the receiver answered. It should respond now.")
			else:
				model_page.set_bind_text("Bound one-way (like the stock radio). If the receiver LED is solid, remove the bind jumper and power-cycle the receiver.")
			if m.has("diag"):
				model_page.set_bind_text(model_page.bind_text + "\n" + str(m["diag"]))
			Tools.toast("Bind OK" if ok else "Bind failed", S.OK if ok else S.BAD)
			if ok:
				Tools.send({"cmd": "get_model"})
		"ok":
			var cmd : String = m.get("cmd", "")
			match cmd:
				"set_model":
					Globals.model_saved = Globals.model_sent if Globals.model_sent != "" else JSON.stringify(Globals.model)
					_on_model_changed()
					model_page.build()
					Tools.toast("Model saved", S.OK)
					# The transmitter may have clamped or shortened what it stored
					Tools.send({"cmd": "get_model", "idx": Globals.model_idx})
				"select_model", "reset_model":
					Tools.send({"cmd": "hello"})
					model_page.reload_model()
					Tools.toast("Done", S.OK)
				"mode":
					Tools.toast("Transmitter is restarting...")
				"set_radio", "aux", "range", "timer_reset", "stream", "hop":
					pass
				_:
					Tools.toast(str(m.get("msg", "OK: " + cmd)))
		"err":
			Tools.toast("%s: %s" % [m.get("cmd", ""), m.get("msg", "error")], S.BAD)
			if m.get("cmd", "") == "bind":
				model_page.set_bind_text("Bind failed: %s" % m.get("msg", ""))


func _on_model_changed() -> void:
	save_bar.visible = !Globals.model.is_empty() && JSON.stringify(Globals.model) != Globals.model_saved
	live_page.set_channel_names(model_page.channel_names())
