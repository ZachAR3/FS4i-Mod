# Live page: model and state, sticks, timers, receiver, outputs and the virtual switches.
extends ScrollContainer

const S := preload("res://Scripts/UI/Style.gd")
const W := preload("res://Scripts/UI/Widgets.gd")

var pkt_rate := 0.0
var _pkt_prev := -1
var _pkt_t := 0.0
var _timing_print_ms := 0

var waiting_card : Control
var wait_title : Label
var wait_body : Label
var perm_row : HBoxContainer
var model_name_lbl : Label
var fm_lbl : Label
var chips : HBoxContainer
var stick_l : Control
var stick_r : Control
var ch_bars : Array = []
var tile_vals := {} # tile id -> [value label, sub label]
var aux_set : Array = [] # one setter per virtual switch
var button_lbl : Label # bind button value on the Live page
var sim_card : Control
var sim_lbl : Label
var pad_lbl : Label
var pair_btn : Button


func _ready() -> void:
	var v := Tools.page(self)

	var wv := Tools.card(v)
	waiting_card = wv.get_parent()
	wait_title = Tools.lbl("Waiting for the transmitter", "Title")
	wv.add_child(wait_title)
	wait_body = Tools.wrap_lbl("")
	wv.add_child(wait_body)
	perm_row = Tools.btn_row(wv, [Tools.btn("Allow access", func(): Link.transport.ask_permissions(), "Accent"),
		Tools.btn("Open settings", func(): Link.transport.open_settings())])

	# Model + state
	var c := Tools.card(v)
	var h := Tools.hbox(10)
	c.add_child(h)
	var mv := Tools.vbox(2)
	mv.size_flags_horizontal = SIZE_EXPAND_FILL
	h.add_child(mv)
	mv.add_child(Tools.lbl("MODEL", "Heading"))
	model_name_lbl = Tools.lbl("--", "Title", true)
	mv.add_child(model_name_lbl)
	fm_lbl = Tools.lbl("", "Muted", true)
	mv.add_child(fm_lbl)
	chips = Tools.hbox(6)
	chips.size_flags_vertical = SIZE_SHRINK_CENTER
	h.add_child(chips)

	# Sticks
	c = Tools.card(v, "Sticks  ·  mode 2")
	h = Tools.hbox(12)
	c.add_child(h)
	stick_l = W.StickView.new()
	stick_l.label_x = "RUD"
	stick_l.label_y = "THR"
	stick_r = W.StickView.new()
	stick_r.label_x = "AIL"
	stick_r.label_y = "ELE"
	h.add_child(stick_l)
	h.add_child(stick_r)

	# SIM mode: gamepad pairing + what Android reports for it
	var sc := Tools.card(v, "Gamepad (SIM mode)")
	sim_card = sc.get_parent()
	sim_lbl = Tools.wrap_lbl("Pair once so Android uses the transmitter as a gamepad in simulators.")
	sc.add_child(sim_lbl)
	pair_btn = Tools.btn("Pair as gamepad", func(): sim_lbl.text = Link.transport.pair_gamepad(), "Accent")
	sc.add_child(pair_btn)
	pad_lbl = Tools.wrap_lbl("", "")
	pad_lbl.add_theme_font_size_override("font_size", 13)
	sc.add_child(pad_lbl)
	sim_card.visible = false

	# Stat tiles
	var g := GridContainer.new()
	g.columns = 2
	g.add_theme_constant_override("h_separation", 12)
	g.add_theme_constant_override("v_separation", 12)
	v.add_child(g)
	_tile(g, "t0", "TIMER 1", func(): Tools.send({"cmd": "timer_reset", "n": 0}))
	_tile(g, "t1", "TIMER 2", func(): Tools.send({"cmd": "timer_reset", "n": 1}))
	_tile(g, "rx", "RECEIVER")
	_tile(g, "link", "RADIO LINK")

	# Outputs
	c = Tools.card(v, "Outputs")
	for i in 8:
		var b := W.ChannelBar.new("CH%d" % (i + 1))
		c.add_child(b)
		ch_bars.append(b)

	# Switches: 3-position ones as segments, on/off ones as toggles, the spare ones two per row
	c = Tools.card(v, "Switches")
	var spare := GridContainer.new()
	spare.columns = 2
	spare.add_theme_constant_override("h_separation", 28)
	for i in Globals.AUX.size():
		var positions : Array = Globals.AUX[i][1]
		if positions.size() > 2:
			var seg := Tools.seg(positions, -1000, func(val): Tools.send({"cmd": "aux", "n": i, "v": val}))
			seg.custom_minimum_size.x = 240
			seg.size_flags_horizontal = SIZE_SHRINK_END
			Tools.row(c, Globals.AUX[i][0], seg)
			aux_set.append(func(val): Tools.seg_set(seg, val))
			continue
		var cell : Node = c
		if i > 3:
			cell = Tools.vbox(0)
			cell.size_flags_horizontal = SIZE_EXPAND_FILL
			spare.add_child(cell)
		var sw := Tools.switch(cell, Globals.AUX[i][0], false, func(on): Tools.send({"cmd": "aux", "n": i, "v": 1000 if on else -1000}))
		aux_set.append(func(val): sw.set_on(val > 0))
	c.add_child(spare)
	button_lbl = Tools.lbl("-", "", false)
	Tools.row(c, "Bind button", button_lbl)


func _process(_dt : float) -> void:
	_update_sim_card()


# SIM mode only: pairing help until Android attaches the gamepad, then what it reports for it
func _update_sim_card() -> void:
	var sim := str(Globals.last_st.get("mode", "")).to_lower() == "sim" && Globals.online
	sim_card.visible = sim
	if !sim:
		return
	var pads := Input.get_connected_joypads()
	pair_btn.visible = pads.is_empty()
	sim_lbl.visible = pads.is_empty()
	if pads.is_empty():
		var bs : int = Link.transport.bond_state()
		pad_lbl.text = "No gamepad attached yet" + (" (pairing...)" if bs == 11 else " (paired, waiting for Android)" if bs == 12 else "")
		return
	var d : int = pads[0]
	var ax := PackedStringArray()
	for i in 8:
		ax.append("%+.2f" % Input.get_joy_axis(d, i))
	var btn := PackedStringArray()
	for i in 8:
		btn.append("1" if Input.is_joy_button_pressed(d, i) else "0")
	pad_lbl.text = "Paired - simulators see \"%s\" as a gamepad.\naxes %s\nbuttons %s" % [Input.get_joy_name(d), " ".join(ax), " ".join(btn)]
	if Engine.get_process_frames() % 120 == 0:
		print("[FSI4] pad ", pad_lbl.text.replace("\n", " | "))


func _tile(parent : Node, id : String, title : String, reset := Callable()) -> void:
	var p := PanelContainer.new()
	p.mouse_filter = MOUSE_FILTER_PASS
	p.size_flags_horizontal = SIZE_EXPAND_FILL
	parent.add_child(p)
	var v := Tools.vbox(2)
	p.add_child(v)
	var h := Tools.hbox(4)
	v.add_child(h)
	h.add_child(Tools.lbl(title, "Heading", true))
	if reset.is_valid():
		var b := Tools.btn("Reset", reset, "Flat")
		b.custom_minimum_size = Vector2(0, 26)
		b.add_theme_font_size_override("font_size", 13)
		b.add_theme_color_override("font_color", S.ACCENT)
		h.add_child(b)
	var val := Tools.lbl("--", "Big", true)
	var sub := Tools.lbl(" ", "Muted", true)
	v.add_child(val)
	v.add_child(sub)
	tile_vals[id] = [val, sub]


func _tile_set(id : String, value : String, sub : String, col := S.TEXT) -> void:
	tile_vals[id][0].text = value
	tile_vals[id][0].add_theme_color_override("font_color", col)
	tile_vals[id][1].text = sub


func _fmt_time(sec : int) -> String:
	var a : int = abs(sec)
	return "%s%d:%02d" % ["-" if sec < 0 else "", a / 60, a % 60]


# Updates from Main


func update_waiting(lt : String, perm : bool) -> void:
	waiting_card.visible = !Globals.online && !Globals.demo
	perm_row.visible = perm
	if perm:
		wait_title.text = "Allow Bluetooth access"
		wait_body.text = "Android only shows the transmitter to apps that may use Nearby devices and precise location. Tap Allow access and choose Precise, or open Settings > Permissions."
	elif "is off" in lt:
		wait_title.text = "Bluetooth is off"
		wait_body.text = "Turn Bluetooth on; the app connects by itself."
	else:
		wait_title.text = "Waiting for the transmitter"
		wait_body.text = "Switch it on from the battery in FLY or SIM mode. The app finds it by itself and reconnects if the link drops."


# The bars say what each channel carries
func set_channel_names(names : Array) -> void:
	for i in ch_bars.size():
		ch_bars[i].title = "CH%d %s" % [i + 1, str(names[i]).trim_suffix(" switch")]
		ch_bars[i].queue_redraw()


func clear() -> void:
	_pkt_prev = -1
	stick_l.clear()
	stick_r.clear()
	for b in ch_bars:
		b.clear()


func show_live(st : Dictionary, first : bool) -> void:
	# Model card: name, flight mode and state chips
	model_name_lbl.text = str(st.get("name", "--"))
	fm_lbl.text = "Flight mode %d  ·  %s" % [int(st.get("fm", 0)) + 1, st.get("fm_name", "")]
	for ch in chips.get_children():
		ch.queue_free()
	var mode := str(st.get("mode", "")).to_lower()
	chips.add_child(Tools.chip(mode.to_upper(), S.ACCENT))
	if !st.get("ppm", false):
		chips.add_child(Tools.chip("NO STICKS", S.BAD))
	elif st.get("cut", false):
		chips.add_child(Tools.chip("THR CUT", S.WARN))
	elif mode != "fly":
		pass # radio is off outside FLY, arm state means nothing
	elif st.get("armed", true):
		chips.add_child(Tools.chip("ARMED", S.OK))
	else:
		chips.add_child(Tools.chip("THR LOCK", S.WARN))
	if st.get("range", false):
		chips.add_child(Tools.chip("RANGE", S.WARN))

	# Sticks and outputs
	var s : Array = st.get("sticks", [0, 0, 0, 0])
	if s.size() >= 4:
		stick_l.set_xy(s[3], s[2])
		stick_r.set_xy(s[0], s[1])
	var outs : Array = st.get("out", [])
	for i in min(8, outs.size()):
		ch_bars[i].set_us(int(outs[i]))

	# Timer and receiver tiles
	var t : Array = st.get("timers", [0, 0])
	var tnames : Array = Globals.model.get("timers", [])
	for i in 2:
		var tname := str(tnames[i].get("name", "")) if i < tnames.size() else ""
		var sec := int(t[i]) if i < t.size() else 0
		_tile_set("t%d" % i, _fmt_time(sec), tname if tname != "" else " ", S.BAD if sec < 0 else S.TEXT)
	var rx = st.get("rx")
	if rx is Dictionary:
		var stale : bool = rx.get("age_ms", 0) > 1500
		_tile_set("rx", "%.1f V" % float(rx.get("v", 0)), "%d dBm  ·  LQ %d%%" % [int(rx.get("rssi", 0)), int(rx.get("lq", 0))],
			S.BAD if stale else S.TEXT)
	else:
		_tile_set("rx", "--", "telemetry off", S.MUTED)

	# Radio link tile: packets per second from the running counter
	var now := Time.get_ticks_msec() / 1000.0
	var p := int(st.get("pkts", 0))
	if _pkt_prev >= 0 && now > _pkt_t:
		pkt_rate = lerpf(pkt_rate, (p - _pkt_prev) / (now - _pkt_t), 0.5)
	_pkt_prev = p
	_pkt_t = now
	if mode == "sim":
		_tile_set("link", "SIM", "Bluetooth gamepad", S.ACCENT)
	else:
		var timing : Dictionary = st.get("timing", {})
		var sub := "%d packets" % p
		if !timing.is_empty():
			sub = "late %d · skip %d · max %.1f ms" % [int(timing.get("late", 0)), int(timing.get("skip", 0)), float(timing.get("gap_max", 0)) / 1000.0]
			if Time.get_ticks_msec() - _timing_print_ms >= 1000:
				_timing_print_ms = Time.get_ticks_msec()
				print("[FSI4] timing ", JSON.stringify(timing), " pkts ", p, " rf ", JSON.stringify(st.get("rf", {})), " sticks ", JSON.stringify(st.get("sticks", [])))
		_tile_set("link", "%d/s" % roundi(pkt_rate), "range check ON" if st.get("range", false) else sub,
			S.OK if pkt_rate > 50 || first else S.WARN)

	var aux : Array = st.get("aux", [])
	for i in min(aux.size(), aux_set.size()):
		aux_set[i].call(aux[i])
	if button_lbl && st.has("button"):
		var bv := int(st["button"])
		button_lbl.text = "On" if bv >= 1000 else "Off" if bv <= -1000 else str(bv)
