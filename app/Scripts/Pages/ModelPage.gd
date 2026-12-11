# Model page: everything in the active model, rebuilt from Globals.model by build().
extends ScrollContainer

signal changed # the model was edited, or what the transmitter has saved changed

const S := preload("res://Scripts/UI/Style.gd")
const W := preload("res://Scripts/UI/Widgets.gd")
const RATE_AXES := ["Aileron", "Elevator", "Rudder"]
const AXIS_COLS := [S.ACCENT, S.OK, S.WARN]
# Rate presets: name, then one [flight mode name, rate %, expo %] per flight mode. Starting points from the
# EdgeTX wizard and from E-flite, ParkZone and Precision Aerobatics set-up sheets
const RATE_PRESETS := [
	["Trainer", [["Low", 70, 30], ["High", 100, 30]]],
	["Sport", [["Low", 70, 15], ["High", 100, 20]]],
	["Aerobatic", [["Low", 50, 25], ["Mid", 75, 40], ["3D", 100, 65]]],
	["Glider", [["Low", 70, 5], ["High", 100, 10]]],
	["Flying wing", [["Low", 70, 0], ["High", 100, 10]]],
	["Linear", [["Normal", 100, 0]]],
]
# Throttle curves: output at 0, 25, 50, 75, 100 % stick (-1000 = idle, 1000 = full)
const THR_CURVES := [
	["Linear", [-1000, -500, 0, 500, 1000]],
	["Soft low end", [-1000, -700, -300, 300, 1000]],
	["Soft top end", [-1000, -300, 300, 700, 1000]],
	["Limited to 80 %", [-1000, -600, -200, 200, 600]],
]

var picked := {} # list key -> index its dropdown shows
var split_axes := false # rates and expo edited per axis instead of one value for all three
var fm_tabs : Array = [] # the flight mode tab rows on the Model page
var bind_text := "" # survives the Model page being rebuilt
var model_box : VBoxContainer
var bind_lbl : Label


func _ready() -> void:
	model_box = Tools.page(self)
	build()


func set_model(m, idx : int) -> void:
	if !(m is Dictionary):
		return
	# JSON.parse_string makes every number a float, which would never match model_saved again
	Globals.model = Link._intify(m)
	Globals.model_idx = idx
	Globals.model_saved = JSON.stringify(Globals.model)
	build()
	changed.emit()


# Reply to every rf command: keep the cached radio and model in step, so a later set_radio / "Save to TX" doesn't put old values back
func apply_rf(m : Dictionary) -> void:
	if !Globals.radio.is_empty():
		for k in [["rf_power", "power"], ["rf_pa_mode", "pa_mode"], ["rf_freq_offset", "freq_offset"], ["rf_vco_per_hop", "vco_per_hop"]]:
			if m.has(k[1]):
				Globals.radio[k[0]] = m[k[1]]
	if !Globals.model.is_empty() && !Globals.model_saved.is_empty():
		var saved = Link._intify(JSON.parse_string(Globals.model_saved))
		for k in ["send_settings", "servo_hz"]:
			if m.has(k):
				Globals.model[k] = m[k]
				if saved is Dictionary:
					saved[k] = m[k]
		if saved is Dictionary:
			Globals.model_saved = JSON.stringify(saved)
		changed.emit()


func build() -> void:
	var keep := scroll_vertical
	for ch in model_box.get_children():
		model_box.remove_child(ch)
		ch.queue_free()
	fm_tabs.clear()
	_model_card()
	if !Globals.model.is_empty():
		_airframe_section()
		_channels_section()
		_button_section()
		_rates_section()
		_trims_section()
		_throttle_section()
		_timers_section()
		_receiver_section()
		_json_section()
	set_deferred("scroll_vertical", keep)


# After an edit that changes what the page shows, not just a value on it
func _model_reshaped() -> void:
	changed.emit()
	build.call_deferred()


func _model_card() -> void:
	var c := Tools.card(model_box, "Model")
	var slot := OptionButton.new()
	slot.focus_mode = FOCUS_NONE
	slot.custom_minimum_size.y = 46
	slot.size_flags_horizontal = SIZE_EXPAND_FILL
	for i in max(3, Globals.model_names.size()):
		slot.add_item("%d  ·  %s" % [i + 1, str(Globals.model_names[i]) if i < Globals.model_names.size() else "Model %d" % (i + 1)])
	slot.select(Globals.model_idx)
	slot.item_selected.connect(func(i):
		var picked_name := slot.get_item_text(i)
		slot.select(Globals.model_idx) # snaps back until the transmitter confirms the switch
		if i != Globals.model_idx:
			Tools.confirm("Switch model?", "The transmitter restarts its radio with the binding of %s. Only do this on the ground." % picked_name,
				"Switch", func(): Tools.send({"cmd": "select_model", "idx": i})))
	var more := MenuButton.new()
	more.text = "⋮"
	more.flat = false
	more.focus_mode = FOCUS_NONE
	more.custom_minimum_size = Vector2(46, 46)
	more.get_popup().add_item("Reload from transmitter")
	more.get_popup().add_item("Reset to defaults")
	more.get_popup().id_pressed.connect(func(id):
		if id == 0:
			reload_model()
			return
		Tools.confirm("Reset model?", "Everything in this model goes back to defaults, including its binding.", "Reset",
			func(): Tools.send({"cmd": "reset_model"}), true))
	var head := Tools.hbox(8)
	head.add_child(slot)
	head.add_child(more)
	c.add_child(head)
	if Globals.model.is_empty():
		c.add_child(Tools.wrap_lbl("Model settings appear here once the transmitter is connected."))
		return
	Tools.edit(c, "Name", str(Globals.model.get("name", "")), func(t): Globals.model["name"] = t; changed.emit())


func _airframe_section() -> void:
	var wing : String = Globals.model.get("wing", "normal")
	var s := Tools.section(model_box, "Airframe")
	Tools.option(s, "Wing", [["One aileron channel", "normal"], ["Two ailerons (flaperons)", "flaperon"], ["Flying wing (elevons)", "elevon"]], wing, _set_wing)
	if wing != "elevon":
		Tools.option(s, "Tail", [["Normal", "normal"], ["V-tail", "v_tail"]], Globals.model.get("tail", "normal"),
			func(x): Globals.model["tail"] = x; _model_reshaped())
	if wing != "normal":
		Tools.step(s, "Aileron differential", Globals.model.get("ail_diff", 0), 0, 100, 5, "%", func(x): Globals.model["ail_diff"] = int(x); changed.emit(),
			"less down than up travel, 30 % is a common start")
	Tools.step(s, "Aileron → rudder", Globals.model.get("ail_to_rud", 0), -100, 100, 5, "%", func(x): Globals.model["ail_to_rud"] = int(x); changed.emit(),
		"rudder follows the ailerons for smoother turns")
	if wing == "flaperon":
		Tools.step(s, "Flap → elevator", Globals.model.get("flap_to_ele", 0), -100, 100, 5, "%", func(x): Globals.model["flap_to_ele"] = int(x); changed.emit(),
			"elevator correction while the flaps are down")


# The second aileron needs a channel of its own: it gets CH5, and CH5 goes back to its switch without it
func _set_wing(wing : String) -> void:
	Globals.model["wing"] = wing
	var chans = Globals.model.get("channels")
	if chans is Array && chans.size() > 4:
		var keys : Array = chans.map(_src_key)
		if wing == "flaperon" && !("out4" in keys):
			chans[4] = src_of("out4")
			Tools.toast("CH5 now carries the second aileron")
		elif wing != "flaperon" && keys[4] == "out4":
			chans[4] = src_of("aux0")
	_model_reshaped()


# What a channel carries as a short key: "out2" (mixer result), "aux0" (switch), "none", or "" for anything only the JSON editor sets
func _src_key(src) -> String:
	if !(src is Dictionary):
		return ""
	var kind := str(src.get("src", "none"))
	if kind in ["none", "button"]:
		return kind
	return kind + str(int(src.get("n", 0))) if kind in ["out", "aux"] else ""


func src_of(key : String) -> Dictionary:
	if key in ["none", "button"]:
		return {"src": key}
	return {"src": key.left(3), "n": int(key.substr(3))}


# Everything a channel can carry as [[label, key], ...], named for this model's wing and tail
func _inputs() -> Array:
	var wing : String = Globals.model.get("wing", "normal")
	var vtail : bool = Globals.model.get("tail", "normal") == "v_tail" && wing != "elevon"
	var a := [
		[{"elevon": "Elevon 1", "flaperon": "Aileron 1"}.get(wing, "Aileron"), "out0"],
		["Elevon 2" if wing == "elevon" else "V-tail 1" if vtail else "Elevator", "out1"],
		["Throttle", "out2"],
		["V-tail 2" if vtail else "Rudder", "out3"],
	]
	var mixed : Array = Globals.model.get("mixes", []).map(func(mx): return int(mx.get("dst", 0)))
	for n in range(4, 8):
		if n == 4 && wing == "flaperon":
			a.append(["Aileron 2", "out4"])
		elif n in mixed:
			a.append(["Mix %d" % (n + 1), "out%d" % n])
	for n in [0, 1, 4, 5, 6, 7, 2, 3]:
		a.append([Globals.AUX[n][0] + ("" if str(Globals.AUX[n][0]).begins_with("Switch") else " switch"), "aux%d" % n])
	if Globals.model.has("button"):
		a.append(["Bind button", "button"])
	a.append(["Off (centre)", "none"])
	return a


# One name per receiver channel for what it carries
func channel_names() -> Array:
	var names := {}
	for it in _inputs():
		names[it[1]] = it[0]
	var chans = Globals.model.get("channels")
	var out := []
	for i in 8:
		var key := _src_key(chans[i]) if chans is Array && i < chans.size() else "out%d" % i
		out.append(names.get(key, "Mix %d" % (int(key.substr(3)) + 1) if key.begins_with("out") else "Custom"))
	return out


# The throttle channel fails safe to low throttle, a channel that loses the throttle holds again
func _set_channel(i : int, key : String) -> void:
	var o : Dictionary = Globals.model["outputs"][i]
	if key == "out2":
		o["failsafe"] = 1000
	elif _src_key(Globals.model["channels"][i]) == "out2":
		o["failsafe"] = null
	Globals.model["channels"][i] = src_of(key)


func _channels_section() -> void:
	var outs : Array = Globals.model.get("outputs", [])
	var chans = Globals.model.get("channels")
	var has_map : bool = chans is Array && chans.size() == outs.size()
	var names := channel_names()
	# "0123" = AETR: which mixer result CH1-4 carry
	var order := "".join(chans.slice(0, 4).map(func(c): return _src_key(c).trim_prefix("out"))) if has_map else "0123"
	var s := Tools.section(model_box, "Channels", {"0123": "AETR", "2013": "TAER"}.get(order, "custom order"))
	if has_map:
		Tools.option(s, "CH1-4 order", [["Custom", ""], ["AETR  ·  FlySky, Futaba", "0123"], ["TAER  ·  Spektrum, JR", "2013"]],
			order if order in ["0123", "2013"] else "", func(x):
				for i in x.length():
					_set_channel(i, "out" + x[i])
				_model_reshaped())
	else:
		s.add_child(Tools.wrap_lbl("Update the transmitter's firmware to choose what each channel carries."))
	var hdr := Tools.lbl("reversed", "Muted")
	hdr.horizontal_alignment = HORIZONTAL_ALIGNMENT_RIGHT
	s.add_child(hdr)
	for i in outs.size():
		var o : Dictionary = outs[i]
		var h := Tools.hbox(14)
		if has_map:
			var key := _src_key(chans[i])
			var items := _inputs()
			if !items.any(func(it): return it[1] == key):
				items.append([names[i], key])
			h.add_child(Tools.dropdown(items, key, func(k): _set_channel(i, k); _model_reshaped()))
		var rev := W.Switch.new(o.get("reverse", false))
		rev.toggled.connect(func(on): o["reverse"] = on; changed.emit())
		h.add_child(rev)
		Tools.row(s, "CH%d" % (i + 1) if has_map else "CH%d  ·  %s" % [i + 1, names[i]], h)
	if outs.is_empty():
		return

	s.add_child(Tools.lbl("SERVO FINE-TUNING", "Heading"))
	var o : Dictionary = outs[_pick(s, "out", range(outs.size()).map(func(i): return "CH%d  ·  %s" % [i + 1, names[i]]))]
	Tools.step(s, "Sub-trim", o.get("subtrim", 0), -200, 200, 5, " us", func(x): o["subtrim"] = int(x); changed.emit())
	Tools.step(s, "Endpoint low", o.get("min", 100), 0, 150, 5, "%", func(x): o["min"] = int(x); changed.emit())
	Tools.step(s, "Endpoint high", o.get("max", 100), 0, 150, 5, "%", func(x): o["max"] = int(x); changed.emit())
	Tools.step(s, "Servo speed", o.get("speed_ms", 0), 0, 5000, 100, " ms", func(x): o["speed_ms"] = int(x); changed.emit(),
		"time for full travel, 0 = instant")
	var fs = o.get("failsafe")
	# Lambdas capture locals by value and the stepper is created after the switch, so the switch reaches it through this holder
	var fs_ref := {"step": null}
	Tools.switch(s, "Failsafe", fs != null, func(on):
		o["failsafe"] = int(fs_ref.step.v) if on else null
		changed.emit(), "position the receiver holds if the signal is lost")
	fs_ref.step = Tools.step(s, "Failsafe position", fs if fs != null else 1500, 900, 2100, 10, " us",
		func(x): if o.get("failsafe") != null: o["failsafe"] = int(x); changed.emit())


# Dropdown choosing which item of a list is edited below it, remembered by key across rebuilds
func _pick(parent : Node, key : String, labels : Array) -> int:
	var sel := clampi(int(picked.get(key, 0)), 0, max(0, labels.size() - 1))
	var o := OptionButton.new()
	o.focus_mode = FOCUS_NONE
	o.custom_minimum_size.y = 46
	for l in labels:
		o.add_item(str(l))
	o.select(sel)
	o.item_selected.connect(func(i): picked[key] = i; build.call_deferred())
	parent.add_child(o)
	return sel


# Flight mode tabs for the sections that edit one flight mode at a time. Returns the mode being edited
func _fm_seg(parent : Node, fms : Array) -> int:
	var sel := clampi(int(picked.get("fm", 0)), 0, fms.size() - 1)
	if fms.size() > 1:
		var seg := Tools.seg(range(fms.size()).map(func(i): return [str(fms[i].get("name", "")), i]), sel,
			func(i): picked["fm"] = i; build.call_deferred())
		parent.add_child(seg)
		fm_tabs.append(seg)
	return sel


func _preset_label(p : Array) -> String:
	var modes : Array = p[1]
	var expos := []
	for m in modes:
		if !(m[2] in expos):
			expos.append(m[2])
	return "%s  ·  %s %%, expo %s" % [p[0], " / ".join(modes.map(func(m): return str(m[1]))), " / ".join(expos.map(str))]


# One flight mode per preset entry. Trims and flap position stay with their place on the flight mode switch
func _apply_rate_preset(i : int) -> void:
	if i < 0:
		return
	var old : Array = Globals.model.get("flight_modes", [])
	var fms := []
	for p in RATE_PRESETS[i][1]:
		var fm : Dictionary = old[min(fms.size(), old.size() - 1)].duplicate(true)
		fm["name"] = p[0]
		fm["rates"] = range(3).map(func(_a): return {"rate": p[1], "expo": p[2]})
		fms.append(fm)
	Globals.model["flight_modes"] = fms
	split_axes = false
	picked["fm"] = 0
	Tools.toast("%s rates set - Save to TX to keep them" % RATE_PRESETS[i][0])
	_model_reshaped()


# Same curve as the firmware's expo_rate, x and the result in -1..1
func _expo(x : float, rate : float, expo : float) -> float:
	var k := absf(expo) / 100.0
	var soft := func(u : float) -> float: return u * (1 - k) + k * u * u * u
	var y : float = soft.call(absf(x)) if expo >= 0 else 1 - soft.call(1 - absf(x))
	return signf(x) * y * rate / 100.0


func _set_rates(who : Array, key : String, v : int) -> void:
	for r in who:
		r[key] = v
	changed.emit()


func _rates_section() -> void:
	var fms : Array = Globals.model.get("flight_modes", [])
	if fms.is_empty():
		return
	var s := Tools.section(model_box, "Rates & expo", "%d flight mode%s" % [fms.size(), "" if fms.size() == 1 else "s"])
	var presets := Tools.dropdown([["Start from a preset...", -1]] + range(RATE_PRESETS.size()).map(func(i): return [_preset_label(RATE_PRESETS[i]), i]),
		-1, _apply_rate_preset)
	presets.custom_minimum_size.y = 46
	s.add_child(presets)

	var f := _fm_seg(s, fms)
	var fm : Dictionary = fms[f]
	var rates : Array = fm["rates"]
	var same : bool = rates.all(func(r): return r.get("rate", 100) == rates[0].get("rate", 100) && r.get("expo", 0) == rates[0].get("expo", 0))
	var split := split_axes || !same
	var graph := W.CurveView.new()
	s.add_child(graph)
	var draw := func():
		graph.set_curves(range(3 if split else 1).map(func(a):
			return [AXIS_COLS[a], range(-20, 21).map(func(i): return Vector2(i / 20.0, _expo(i / 20.0, rates[a].get("rate", 100), rates[a].get("expo", 0))))]))
	draw.call()
	if split:
		var legend := Tools.hbox(16)
		legend.alignment = BoxContainer.ALIGNMENT_CENTER
		for a in 3:
			var l := Tools.lbl(RATE_AXES[a], "Muted")
			l.add_theme_color_override("font_color", AXIS_COLS[a])
			legend.add_child(l)
		s.add_child(legend)

	for a in (3 if split else 1):
		var who : Array = [rates[a]] if split else rates
		Tools.step(s, RATE_AXES[a] + " rate" if split else "Rate", rates[a].get("rate", 100), 0, 150, 5, "%",
			func(x): _set_rates(who, "rate", int(x)); draw.call())
		Tools.step(s, RATE_AXES[a] + " expo" if split else "Expo", rates[a].get("expo", 0), -100, 100, 5, "%",
			func(x): _set_rates(who, "expo", int(x)); draw.call())
	Tools.switch(s, "Separate values per axis", split, func(on):
		split_axes = on
		if !on:
			_set_rates(rates, "rate", rates[0].get("rate", 100))
			_set_rates(rates, "expo", rates[0].get("expo", 0))
		_model_reshaped())
	Tools.edit(s, "Mode name", str(fm.get("name", "")), func(t):
		fm["name"] = t
		for seg in fm_tabs:
			seg.get_child(f).text = t
		changed.emit())
	var btns := []
	if fms.size() < 3:
		btns.append(Tools.btn("Add flight mode", func():
			var n : Dictionary = fm.duplicate(true)
			n["name"] = "FM%d" % (fms.size() + 1)
			fms.append(n)
			picked["fm"] = fms.size() - 1
			_model_reshaped()))
	if fms.size() > 1:
		btns.append(Tools.btn("Remove this mode", func(): fms.remove_at(f); _model_reshaped()))
	Tools.btn_row(s, btns)
	s.add_child(Tools.wrap_lbl("Rate is how far the surfaces move at full stick. Expo softens the response around the centre without changing the full throw (Futaba counts expo the other way round). The Flight mode switch on the Live page picks the mode."))


func _trims_section() -> void:
	var fms : Array = Globals.model.get("flight_modes", [])
	if fms.is_empty():
		return
	var s := Tools.section(model_box, "Trims & flap", "per flight mode")
	var fm : Dictionary = fms[_fm_seg(s, fms)]
	var trims : Array = fm.get("trims", [0, 0, 0, 0])
	for a in 4:
		Tools.step(s, Globals.AXES[a] + " trim", trims[a], -250, 250, 5, "%", func(x): trims[a] = int(x); changed.emit(), "", 0.1)
	Tools.step(s, "Flap position", fm.get("flap", 0), -1000, 1000, 50, "%", func(x): fm["flap"] = int(x); changed.emit(),
		"used by flaperons and Flap → elevator", 0.1)


func _throttle_section() -> void:
	var s := Tools.section(model_box, "Throttle")
	var thr : Dictionary = Globals.model.get("throttle", {})
	var curve : Array = thr.get("curve", [-1000, -500, 0, 500, 1000])
	var opt := Tools.option(s, "Curve", [["Custom", []]] + THR_CURVES, curve, func(c):
		if !c.is_empty():
			thr["curve"] = c.duplicate()
			_model_reshaped())
	var graph := W.CurveView.new()
	s.add_child(graph)
	var draw := func():
		graph.set_curves([[S.ACCENT, range(5).map(func(i): return Vector2(i / 2.0 - 1, curve[i] / 1000.0))]])
		opt.select(1 + THR_CURVES.map(func(p): return p[1]).find(curve))
	draw.call()
	for i in 5:
		Tools.step(s, "At %d %% stick" % (i * 25), (curve[i] + 1000) / 20.0, 0, 100, 5, "%",
			func(x): curve[i] = roundi(x * 20 - 1000); changed.emit(); draw.call())
	Tools.step(s, "Cut pulse", thr.get("cut_us", 1000), 900, 2100, 10, " us", func(x): thr["cut_us"] = int(x); changed.emit(),
		"sent on the throttle channel while Throttle cut is on")


func _timers_section() -> void:
	var tms : Array = Globals.model.get("timers", [])
	var s := Tools.section(model_box, "Timers")
	if tms.is_empty():
		return
	var tm : Dictionary = tms[_pick(s, "timer", range(tms.size()).map(func(i): return "Timer %d  ·  %s" % [i + 1, tms[i].get("name", "")]))]
	Tools.edit(s, "Name", str(tm.get("name", "")), func(t): tm["name"] = t; changed.emit())
	var md : Dictionary = tm.get("mode", {"run": "off"})
	Tools.option(s, "Runs", [["Never", "off"], ["Always", "always"], ["Above a throttle level", "throttle_above"]], md.get("run", "off"),
		func(x):
			md["run"] = x
			if x == "throttle_above" && !md.has("pct"): md["pct"] = 10
			elif x != "throttle_above": md.erase("pct")
			tm["mode"] = md
			_model_reshaped())
	if md.get("run") == "throttle_above":
		Tools.step(s, "Throttle level", md.get("pct", 10), 0, 100, 5, "%", func(x): md["pct"] = int(x); changed.emit())
	Tools.step(s, "Countdown", tm.get("countdown_s", 0), 0, 3600, 30, " s", func(x): tm["countdown_s"] = int(x); changed.emit(), "0 = count up")


# The stock bind button: what a single press does (Source::Button); ten quick presses always bind
func _button_section() -> void:
	var s := Tools.section(model_box, "Bind button", "single press")
	if !Globals.model.has("button"):
		s.add_child(Tools.wrap_lbl("Update the transmitter's firmware to use the bind button."))
		return
	var b : Dictionary = Globals.model["button"]
	var mode := str(b.get("mode", "toggle"))
	Tools.option(s, "Single press", [["Toggle on / off", "toggle"], ["Step through positions", "cycle"], ["Pulse", "pulse"]], mode,
		func(x):
			match x:
				"cycle": Globals.model["button"] = {"mode": "cycle", "steps": _even_steps(3)}
				"pulse": Globals.model["button"] = {"mode": "pulse", "ms": 500}
				_: Globals.model["button"] = {"mode": "toggle"}
			_model_reshaped())
	if mode == "cycle":
		var steps : Array = b.get("steps", [])
		Tools.step(s, "Positions", steps.size(), 2, 6, 1, "", func(x):
			b["steps"] = _even_steps(int(x))
			_model_reshaped(), "each press moves to the next, then back to the first")
		s.add_child(Tools.wrap_lbl("Values: %s" % ", ".join(steps.map(func(v): return str(int(v))))))
	elif mode == "pulse":
		Tools.step(s, "Pulse length", b.get("ms", 500), 50, 10000, 50, " ms", func(x): b["ms"] = int(x); changed.emit(),
			"on for this long after each press, e.g. a drop release")
	# Anything else (set in Edit as JSON) shows as Custom and is left alone unless another entry is picked
	var fm_src = Globals.model.get("fm_source", {})
	var fm_key := "custom"
	if fm_src is Dictionary && fm_src.get("src") == "button":
		fm_key = "button"
	elif fm_src is Dictionary && fm_src.get("src") == "aux" && int(fm_src.get("n", -1)) == 2:
		fm_key = "aux"
	var fm_items := [["Flight mode switch", "aux"], ["Bind button", "button"]]
	if fm_key == "custom":
		fm_items.append(["Custom (JSON)", "custom"])
	Tools.option(s, "Flight mode from", fm_items, fm_key,
		func(x):
			if x == "custom":
				return
			Globals.model["fm_source"] = {"src": "button"} if x == "button" else {"src": "aux", "n": 2}
			_model_reshaped())
	s.add_child(Tools.wrap_lbl("Give the button a channel under Channels, or let it pick the flight mode (3 positions = FM1-3). " +
		"Each press takes ~0.6 s to register. Ten quick presses, then one more to confirm, bind a receiver (FLY, within 2 min of power-on, throttle not used yet). " +
		"Don't hold it while switching on: that starts the stock radio's own bind mode."))


# n values spread evenly over -1000..1000
func _even_steps(n : int) -> Array:
	n = clampi(n, 2, 6)
	return range(n).map(func(i): return roundi(-1000 + 2000.0 * i / (n - 1)))


func _receiver_section() -> void:
	var s := Tools.section(model_box, "Receiver")
	s.add_child(Tools.btn("Bind receiver", func():
		Tools.confirm("Bind now?", "Power the receiver in bind mode first (FLY mode only). This model gets a new binding; other receivers bound to it must be re-bound.",
			"Bind", func():
				if Tools.send({"cmd": "bind"}):
					set_bind_text("Binding..."))))
	if Globals.model.has("button"):
		s.add_child(Tools.wrap_lbl("Or press the transmitter's bind button ten times quickly, then once more to confirm."))
	bind_lbl = Tools.note(s, "")
	Tools.say(bind_lbl, bind_text)
	Tools.switch(s, "Send failsafe", Globals.model.get("send_failsafe", false), func(on): Globals.model["send_failsafe"] = on; changed.emit(),
		"push the failsafe positions from Channels to the receiver")
	Tools.switch(s, "Telemetry", Globals.model.get("telemetry", false), func(on): Globals.model["telemetry"] = on; changed.emit(),
		"receiver voltage and signal (experimental)")


func _json_section() -> void:
	var s := Tools.section(model_box, "Edit as JSON", "mixes, logic, sources")
	var je := TextEdit.new()
	je.custom_minimum_size.y = 320
	je.wrap_mode = TextEdit.LINE_WRAPPING_BOUNDARY
	je.text = JSON.stringify(Globals.model, "  ")
	s.add_child(je)
	s.add_child(Tools.btn("Apply JSON", func():
		var m = JSON.parse_string(je.text)
		if !(m is Dictionary) || !_model_shape_ok(m):
			Tools.toast("That JSON is not a valid model", S.BAD)
			return
		Globals.model = Link._intify(m)
		_model_reshaped()
		Tools.toast("JSON applied - tap Save to TX to store it")))


func set_bind_text(text : String) -> void:
	bind_text = text
	if is_instance_valid(bind_lbl):
		Tools.say(bind_lbl, text)


# Checks only what build indexes without a fallback
func _model_shape_ok(m : Dictionary) -> bool:
	var dicts := func(a) -> bool: return a is Array && a.all(func(x): return x is Dictionary)
	for k in ["flight_modes", "outputs", "timers", "mixes", "channels"]:
		if !dicts.call(m.get(k, [])):
			return false
	for fm in m.get("flight_modes", []):
		var trims = fm.get("trims", [0, 0, 0, 0])
		if !dicts.call(fm.get("rates")) || fm["rates"].size() < 3 || !(trims is Array) || trims.size() < 4:
			return false
	for tm in m.get("timers", []):
		if !(tm.get("mode", {}) is Dictionary):
			return false
	if m.has("button"):
		var b = m["button"]
		var num := func(x) -> bool: return x is float || x is int
		if !(b is Dictionary) || !(b.get("mode", "toggle") is String) || !num.call(b.get("ms", 0)):
			return false
		var steps = b.get("steps", [])
		if !(steps is Array) || !steps.all(num):
			return false
	var thr = m.get("throttle", {})
	var curve = thr.get("curve", [0, 0, 0, 0, 0]) if thr is Dictionary else null
	return curve is Array && curve.size() >= 5


# Asks for the active model and lets the reply replace whatever is being edited
func reload_model() -> void:
	Globals.model_reload = Tools.send({"cmd": "get_model"})


func save_model() -> void:
	if Tools.send_model(Globals.model):
		Tools.toast("Saving...")
