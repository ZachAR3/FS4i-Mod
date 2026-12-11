# FSi4-TX companion app. The whole UI is built in code (theme in UI/Style.gd), pages Live / Model / Radio / System.
# Talks to the transmitter through the Link autoload (JSON lines over BLE, see PROTOCOL.md).
extends Control

const S := preload("res://Scripts/UI/Style.gd")
const W := preload("res://Scripts/UI/Widgets.gd")

# Virtual switches: name and the positions offered (label, value)
const AUX := [
	["Switch A", [["Low", -1000], ["Mid", 0], ["High", 1000]]],
	["Switch B", [["Low", -1000], ["Mid", 0], ["High", 1000]]],
	["Flight mode", [["FM1", -1000], ["FM2", 0], ["FM3", 1000]]],
	["Throttle cut", [["Off", -1000], ["CUT", 1000]]],
	["Switch C", [["Off", -1000], ["On", 1000]]],
	["Switch D", [["Off", -1000], ["On", 1000]]],
	["Switch E", [["Off", -1000], ["On", 1000]]],
	["Switch F", [["Off", -1000], ["On", 1000]]],
]
const AXES := ["Aileron", "Elevator", "Throttle", "Rudder"]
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
const MODES := [["fly", "FLY", "Radio control + app link"], ["sim", "SIM", "Bluetooth gamepad for simulators"],
	["config", "CONFIG", "Wi-Fi for firmware updates (OTA)"]]


# State
var online := false
var link_text := "starting..."
var phone_rssi := 0
var hello : Dictionary = {}
var model : Dictionary = {}
var model_saved := "" # JSON of the model as the transmitter has it, to detect edits
var model_sent := "" # JSON of the last set_model, becomes model_saved once it is confirmed
var picked := {} # list key -> index its dropdown shows
var split_axes := false # rates and expo edited per axis instead of one value for all three
var fm_tabs : Array = [] # the flight mode tab rows on the Model page
var bind_text := "" # survives the Model page being rebuilt
var model_reload := false # the next model reply may replace unsaved edits (Reload, model switch)
var model_idx := 0
var model_names : Array = []
var radio : Dictionary = {}
var last_st : Dictionary = {}
var pkt_rate := 0.0
var _pkt_prev := -1
var _pkt_t := 0.0
var folds := {} # fold title -> open
var demo := false
var _timing_print_ms := 0

# Layout nodes
var frame : MarginContainer
var pill : PanelContainer
var pill_dot : Label
var pill_lbl : Label
var sub_lbl : Label
var pages := {}
var nav_group := ButtonGroup.new()
var save_bar : PanelContainer
var toast : PanelContainer
var toast_lbl : Label
var toast_tw : Tween
var overlay : Control

# Live page widgets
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

# Other pages
var model_box : VBoxContainer
var raw_lbls : Array = []
var cal_lbl : Label
var cal_btn : Button
var cal_range_lbls : Array = []
var ble_step : Dictionary
var mode_btns := {}
var bind_lbl : Label
var range_sw : Control
var about_lbl : Label
var hop_step : Dictionary
var hop_sw : Control
var hop_lbl : Label
var rf_pa_opt : OptionButton
var rf_pwr_step : Dictionary
var rf_lo_step : Dictionary
var rf_vco_sw : Control
var rf_cfg_sw : Control
var rf_hz_step : Dictionary
var rf_lbl : Label
var rf_vco_lbl : Label


func _ready() -> void:
	theme = S.build()
	get_tree().root.theme = theme
	RenderingServer.set_default_clear_color(S.BG)
	demo = "--demo" in OS.get_cmdline_user_args() || FileAccess.file_exists("user://demo")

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
	_add_page(stack, "Live", _live_page())
	_add_page(stack, "Model", _model_page())
	_add_page(stack, "Radio", _radio_page())
	_add_page(stack, "System", _system_page())
	col.add_child(_save_bar())
	col.add_child(_nav())
	_toast_node()
	_show_page("Live")

	get_viewport().size_changed.connect(_apply_safe_area)
	_apply_safe_area.call_deferred()

	Link.link_status.connect(_on_link_status)
	Link.online.connect(_on_online)
	Link.rssi.connect(func(d): phone_rssi = d; _update_pill())
	Link.live.connect(_on_live)
	Link.message.connect(_on_message)
	_update_pill()
	if demo:
		_start_demo()


func _process(_dt : float) -> void:
	_update_sim_card()


# Building blocks


func _lbl(text : String, variation := "", expand := false) -> Label:
	var l := Label.new()
	l.text = text
	if variation != "":
		l.theme_type_variation = variation
	if expand:
		l.size_flags_horizontal = SIZE_EXPAND_FILL
		l.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	return l


func _wrap(text : String, variation := "Muted") -> Label:
	var l := _lbl(text, variation)
	l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	l.custom_minimum_size.x = 50
	l.size_flags_horizontal = SIZE_EXPAND_FILL
	return l


func _btn(text : String, cb : Callable, variation := "") -> Button:
	var b := Button.new()
	b.text = text
	b.focus_mode = FOCUS_NONE
	b.custom_minimum_size.y = 46
	if variation != "":
		b.theme_type_variation = variation
	b.pressed.connect(cb)
	return b


func _hbox(sep := 10) -> HBoxContainer:
	var h := HBoxContainer.new()
	h.add_theme_constant_override("separation", sep)
	return h


func _vbox(sep := 10) -> VBoxContainer:
	var v := VBoxContainer.new()
	v.add_theme_constant_override("separation", sep)
	return v


# Row of equally wide buttons
func _btn_row(parent : Node, btns : Array) -> HBoxContainer:
	var h := _hbox(10)
	parent.add_child(h)
	for b in btns:
		b.size_flags_horizontal = SIZE_EXPAND_FILL
		h.add_child(b)
	return h


func _card(parent : Node, title := "") -> VBoxContainer:
	var p := PanelContainer.new()
	p.mouse_filter = MOUSE_FILTER_PASS # let swipes reach the ScrollContainer
	parent.add_child(p)
	var v := _vbox(12)
	p.add_child(v)
	if title != "":
		v.add_child(_lbl(title.to_upper(), "Heading"))
	return v


# Label (plus optional hint below it) on the left, control on the right
func _row(parent : Node, label : String, ctl : Control, hint := "") -> void:
	var h := _hbox(12)
	h.custom_minimum_size.y = 40
	parent.add_child(h)
	if hint == "":
		var l := _lbl(label, "", true)
		l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		h.add_child(l)
	else:
		var v := _vbox(0)
		v.size_flags_horizontal = SIZE_EXPAND_FILL
		v.alignment = BoxContainer.ALIGNMENT_CENTER
		v.add_child(_lbl(label, "", true))
		v.add_child(_wrap(hint))
		h.add_child(v)
	ctl.size_flags_vertical = SIZE_SHRINK_CENTER
	h.add_child(ctl)


# Segmented control, items are [[label, value], ...], cb(value) on user taps
func _seg(items : Array, current, cb : Callable) -> HBoxContainer:
	var h := _hbox(4)
	var g := ButtonGroup.new()
	for it in items:
		var b := Button.new()
		b.text = str(it[0])
		b.toggle_mode = true
		b.button_group = g
		b.focus_mode = FOCUS_NONE
		b.theme_type_variation = "Seg"
		b.custom_minimum_size = Vector2(56, 42)
		b.size_flags_horizontal = SIZE_EXPAND_FILL
		b.set_pressed_no_signal(it[1] == current)
		var val = it[1]
		b.pressed.connect(func(): cb.call(val))
		h.add_child(b)
	h.set_meta("values", items.map(func(it): return it[1]))
	return h


func _seg_set(h : HBoxContainer, value) -> void:
	var vals : Array = h.get_meta("values")
	var best := 0
	for i in vals.size(): # nearest position
		if absf(float(vals[i]) - float(value)) < absf(float(vals[best]) - float(value)):
			best = i
	for i in h.get_child_count():
		(h.get_child(i) as Button).set_pressed_no_signal(i == best)


# Stepper: [-] value [+], tap the value to type it. cb(value) after every change, shows value * show_k with the unit.
func _step(parent : Node, label : String, value : float, lo : float, hi : float, step : float, unit : String,
		cb : Callable, hint := "", show_k := 1.0) -> Dictionary:
	var st := {"v": value}
	var h := _hbox(4)
	var minus := Button.new()
	minus.text = "−"
	var plus := Button.new()
	plus.text = "+"
	for b in [minus, plus]:
		b.focus_mode = FOCUS_NONE
		b.custom_minimum_size = Vector2(44, 40)
	var e := LineEdit.new()
	e.alignment = HORIZONTAL_ALIGNMENT_CENTER
	e.custom_minimum_size = Vector2(96, 40)
	e.virtual_keyboard_type = LineEdit.KEYBOARD_TYPE_NUMBER_DECIMAL if lo >= 0 else LineEdit.KEYBOARD_TYPE_DEFAULT
	e.select_all_on_focus = true
	h.add_child(minus)
	h.add_child(e)
	h.add_child(plus)
	var refresh := func():
		var shown : float = st.v * show_k
		e.text = ("%d" % roundi(shown) if is_equal_approx(shown, roundf(shown)) else "%.1f" % shown) + unit
	var apply := func(nv : float):
		nv = clampf(snappedf(nv, step), lo, hi)
		if nv != st.v:
			st.v = nv
			cb.call(nv)
		refresh.call()
	minus.pressed.connect(func(): apply.call(st.v - step))
	plus.pressed.connect(func(): apply.call(st.v + step))
	var commit := func(_t = ""):
		var txt := e.text.replace(unit, "").strip_edges()
		if txt.is_valid_float():
			apply.call(float(txt) / show_k)
		else:
			refresh.call()
		e.release_focus()
	e.text_submitted.connect(commit)
	e.focus_exited.connect(commit)
	refresh.call()
	_row(parent, label, h, hint)
	st["set"] = func(nv : float): st.v = nv; refresh.call()
	return st


func _switch(parent : Node, label : String, on : bool, cb : Callable, hint := "") -> Control:
	var s := W.Switch.new(on)
	s.toggled.connect(cb)
	_row(parent, label, s, hint)
	return s


# Dropdown, items are [[label, value], ...], cb(value) on user picks
func _dropdown(items : Array, current, cb : Callable) -> OptionButton:
	var o := OptionButton.new()
	o.focus_mode = FOCUS_NONE
	o.custom_minimum_size = Vector2(170, 42)
	for it in items:
		o.add_item(str(it[0]))
	o.select(max(0, items.map(func(it): return it[1]).find(current)))
	o.item_selected.connect(func(i): cb.call(items[i][1]))
	return o


# Dropdown in a labelled row
func _option(parent : Node, label : String, items : Array, current, cb : Callable) -> OptionButton:
	var o := _dropdown(items, current, cb)
	_row(parent, label, o)
	return o


# Dropdown choosing which item of a list is edited below it, remembered by key across rebuilds
func _pick(parent : Node, key : String, labels : Array) -> int:
	var sel := clampi(int(picked.get(key, 0)), 0, max(0, labels.size() - 1))
	var o := OptionButton.new()
	o.focus_mode = FOCUS_NONE
	o.custom_minimum_size.y = 46
	for l in labels:
		o.add_item(str(l))
	o.select(sel)
	o.item_selected.connect(func(i): picked[key] = i; _build_model_page.call_deferred())
	parent.add_child(o)
	return sel


# Status line that takes no room while it has nothing to say (set it with _say)
func _note(parent : Node, variation := "Muted") -> Label:
	var l := _wrap("", variation)
	l.visible = false
	parent.add_child(l)
	return l


func _say(l : Label, text : String) -> void:
	l.text = text
	l.visible = text != ""


func _edit(parent : Node, label : String, text : String, cb : Callable, max_len := 15) -> LineEdit:
	var e := LineEdit.new()
	e.text = text
	e.max_length = max_len
	e.custom_minimum_size = Vector2(170, 42)
	e.text_changed.connect(cb)
	_row(parent, label, e)
	return e


# A card that is one collapsible section, remembers open/closed by title across rebuilds
func _section(parent : Node, title : String, sub := "") -> VBoxContainer:
	var box := _vbox(8)
	_card(parent).add_child(box)
	var head := Button.new()
	head.focus_mode = FOCUS_NONE
	head.alignment = HORIZONTAL_ALIGNMENT_LEFT
	head.custom_minimum_size.y = 34
	head.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	head.theme_type_variation = "Flat"
	for col in ["font_color", "font_hover_color", "font_pressed_color", "font_hover_pressed_color"]:
		head.add_theme_color_override(col, S.TEXT)
	box.add_child(head)
	var body := _vbox(8)
	var m := MarginContainer.new()
	m.add_theme_constant_override("margin_left", 6)
	m.add_theme_constant_override("margin_bottom", 6)
	m.add_child(body)
	box.add_child(m)
	folds.get_or_add(title, false)
	var upd := func():
		head.text = ("▾  " if folds[title] else "▸  ") + title + ("   " + sub if sub != "" else "")
		m.visible = folds[title]
	head.pressed.connect(func(): folds[title] = !folds[title]; upd.call())
	upd.call()
	return body


func _chip(text : String, col : Color) -> Label:
	var l := _lbl(text)
	l.add_theme_font_size_override("font_size", 12)
	l.add_theme_color_override("font_color", col.lightened(0.15))
	l.add_theme_stylebox_override("normal", S.box(Color(col, 0.16), 8, 9, 4))
	return l


# Frame: header, pages, nav, save bar, toast, confirm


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
	var v := _vbox(4)
	m.add_child(v)
	var h := _hbox(10)
	v.add_child(h)
	h.add_child(_lbl("FSi4-TX", "Title", true))
	pill = PanelContainer.new()
	pill.size_flags_vertical = SIZE_SHRINK_CENTER
	var ph := _hbox(6)
	pill.add_child(ph)
	pill_dot = _lbl("●")
	pill_dot.add_theme_font_size_override("font_size", 12)
	pill_lbl = _lbl("")
	pill_lbl.add_theme_font_size_override("font_size", 14)
	ph.add_child(pill_dot)
	ph.add_child(pill_lbl)
	h.add_child(pill)
	sub_lbl = _lbl("", "Muted")
	sub_lbl.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	sub_lbl.custom_minimum_size.x = 50
	v.add_child(sub_lbl)
	return m


func _update_pill() -> void:
	var col := S.WARN
	var txt := "Searching"
	var lt := link_text.to_lower()
	var perm := "permission needed" in lt || "denied" in lt
	if online:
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
	if online:
		var fw := "fw %s" % hello.get("fw", "?") if hello else ""
		var nm : String = last_st.get("name", model.get("name", ""))
		var parts := PackedStringArray()
		for x in [nm, str(last_st.get("mode", hello.get("mode", ""))).to_upper(), fw]:
			if x != "":
				parts.append(x)
		sub_lbl.text = "  ·  ".join(parts)
	else:
		sub_lbl.text = link_text

	waiting_card.visible = !online && !demo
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


func _add_page(stack : Control, pname : String, content : Control) -> void:
	var sc := ScrollContainer.new()
	sc.set_anchors_preset(PRESET_FULL_RECT)
	sc.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	var m := MarginContainer.new()
	m.size_flags_horizontal = SIZE_EXPAND_FILL
	for side in ["left", "right"]:
		m.add_theme_constant_override("margin_" + side, 12)
	m.add_theme_constant_override("margin_bottom", 16)
	m.add_child(content)
	sc.add_child(m)
	stack.add_child(sc)
	pages[pname] = sc


func _nav() -> Control:
	var p := PanelContainer.new()
	p.add_theme_stylebox_override("panel", S.box(S.CARD, 0, 8, 6))
	var h := _hbox(6)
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
	var h := _hbox(8)
	save_bar.add_child(h)
	var l := _lbl("Unsaved model changes", "", true)
	l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	h.add_child(l)
	h.add_child(_btn("Undo", func(): _set_model(JSON.parse_string(model_saved), model_idx)))
	h.add_child(_btn("Save to TX", _save_model, "Accent"))
	save_bar.visible = false
	return save_bar


func _toast_node() -> void:
	toast = PanelContainer.new()
	toast.add_theme_stylebox_override("panel", S.box(Color("2b303c"), 14, 16, 12, S.LINE, 1))
	toast.mouse_filter = MOUSE_FILTER_IGNORE
	toast_lbl = _wrap("", "")
	toast_lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	toast.add_child(toast_lbl)
	toast.anchor_left = 0.0
	toast.anchor_right = 1.0
	toast.anchor_top = 1.0
	toast.anchor_bottom = 1.0
	toast.offset_left = 24
	toast.offset_right = -24
	toast.grow_vertical = GROW_DIRECTION_BEGIN
	toast.modulate.a = 0
	add_child(toast)


func _toast(text : String, col := S.TEXT) -> void:
	print("[FSI4] toast: ", text)
	toast_lbl.text = text
	toast_lbl.add_theme_color_override("font_color", col)
	toast.offset_bottom = -(frame.get_theme_constant("margin_bottom") + 80)
	toast.offset_top = toast.offset_bottom - 10
	if toast_tw:
		toast_tw.kill()
	toast_tw = create_tween()
	toast_tw.tween_property(toast, "modulate:a", 1.0, 0.15)
	toast_tw.tween_interval(2.8)
	toast_tw.tween_property(toast, "modulate:a", 0.0, 0.4)


# Modal confirmation card
func _confirm(title : String, text : String, ok_text : String, cb : Callable, danger := false) -> void:
	if overlay:
		overlay.queue_free()
	overlay = Control.new()
	overlay.set_anchors_preset(PRESET_FULL_RECT)
	add_child(overlay)
	var dim := ColorRect.new()
	dim.color = Color(0, 0, 0, 0.6)
	dim.set_anchors_preset(PRESET_FULL_RECT)
	overlay.add_child(dim)
	var c := CenterContainer.new()
	c.set_anchors_preset(PRESET_FULL_RECT)
	overlay.add_child(c)
	var p := PanelContainer.new()
	p.custom_minimum_size.x = 400
	c.add_child(p)
	var v := _vbox(14)
	p.add_child(v)
	v.add_child(_lbl(title, "Title"))
	var body := _wrap(text, "")
	body.custom_minimum_size.x = 360
	v.add_child(body)
	var close := func(): overlay.queue_free(); overlay = null
	_btn_row(v, [_btn("Cancel", close), _btn(ok_text, func(): close.call(); cb.call(), "Danger" if danger else "Accent")])


func _send(obj : Dictionary) -> bool:
	if demo:
		_toast("demo: " + str(obj.get("cmd")))
		return true
	if !Link.send(obj):
		_toast("Not connected to the transmitter", S.WARN)
		return false
	return true


# Live page


func _live_page() -> Control:
	var v := _vbox(12)

	var wv := _card(v)
	waiting_card = wv.get_parent()
	wait_title = _lbl("Waiting for the transmitter", "Title")
	wv.add_child(wait_title)
	wait_body = _wrap("")
	wv.add_child(wait_body)
	perm_row = _btn_row(wv, [_btn("Allow access", func(): Link.transport.ask_permissions(), "Accent"),
		_btn("Open settings", func(): Link.transport.open_settings())])

	# Model + state
	var c := _card(v)
	var h := _hbox(10)
	c.add_child(h)
	var mv := _vbox(2)
	mv.size_flags_horizontal = SIZE_EXPAND_FILL
	h.add_child(mv)
	mv.add_child(_lbl("MODEL", "Heading"))
	model_name_lbl = _lbl("--", "Title", true)
	mv.add_child(model_name_lbl)
	fm_lbl = _lbl("", "Muted", true)
	mv.add_child(fm_lbl)
	chips = _hbox(6)
	chips.size_flags_vertical = SIZE_SHRINK_CENTER
	h.add_child(chips)

	# Sticks
	c = _card(v, "Sticks  ·  mode 2")
	h = _hbox(12)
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
	var sc := _card(v, "Gamepad (SIM mode)")
	sim_card = sc.get_parent()
	sim_lbl = _wrap("Pair once so Android uses the transmitter as a gamepad in simulators.")
	sc.add_child(sim_lbl)
	pair_btn = _btn("Pair as gamepad", func(): sim_lbl.text = Link.transport.pair_gamepad(), "Accent")
	sc.add_child(pair_btn)
	pad_lbl = _wrap("", "")
	pad_lbl.add_theme_font_size_override("font_size", 13)
	sc.add_child(pad_lbl)
	sim_card.visible = false

	# Stat tiles
	var g := GridContainer.new()
	g.columns = 2
	g.add_theme_constant_override("h_separation", 12)
	g.add_theme_constant_override("v_separation", 12)
	v.add_child(g)
	_tile(g, "t0", "TIMER 1", func(): _send({"cmd": "timer_reset", "n": 0}))
	_tile(g, "t1", "TIMER 2", func(): _send({"cmd": "timer_reset", "n": 1}))
	_tile(g, "rx", "RECEIVER")
	_tile(g, "link", "RADIO LINK")

	# Outputs
	c = _card(v, "Outputs")
	for i in 8:
		var b := W.ChannelBar.new("CH%d" % (i + 1))
		c.add_child(b)
		ch_bars.append(b)

	# Switches: 3-position ones as segments, on/off ones as toggles, the spare ones two per row
	c = _card(v, "Switches")
	var spare := GridContainer.new()
	spare.columns = 2
	spare.add_theme_constant_override("h_separation", 28)
	for i in AUX.size():
		var positions : Array = AUX[i][1]
		if positions.size() > 2:
			var seg := _seg(positions, -1000, func(val): _send({"cmd": "aux", "n": i, "v": val}))
			seg.custom_minimum_size.x = 240
			seg.size_flags_horizontal = SIZE_SHRINK_END
			_row(c, AUX[i][0], seg)
			aux_set.append(func(val): _seg_set(seg, val))
			continue
		var cell : Node = c
		if i > 3:
			cell = _vbox(0)
			cell.size_flags_horizontal = SIZE_EXPAND_FILL
			spare.add_child(cell)
		var sw := _switch(cell, AUX[i][0], false, func(on): _send({"cmd": "aux", "n": i, "v": 1000 if on else -1000}))
		aux_set.append(func(val): sw.set_on(val > 0))
	c.add_child(spare)
	button_lbl = _lbl("-", "", false)
	_row(c, "Bind button", button_lbl)
	return v


# SIM mode only: pairing help until Android attaches the gamepad, then what it reports for it
func _update_sim_card() -> void:
	var sim := str(last_st.get("mode", "")).to_lower() == "sim" && online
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
	var v := _vbox(2)
	p.add_child(v)
	var h := _hbox(4)
	v.add_child(h)
	h.add_child(_lbl(title, "Heading", true))
	if reset.is_valid():
		var b := _btn("Reset", reset, "Flat")
		b.custom_minimum_size = Vector2(0, 26)
		b.add_theme_font_size_override("font_size", 13)
		b.add_theme_color_override("font_color", S.ACCENT)
		h.add_child(b)
	var val := _lbl("--", "Big", true)
	var sub := _lbl(" ", "Muted", true)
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


# Model page


func _model_page() -> Control:
	model_box = _vbox(12)
	_build_model_page()
	return model_box


func _set_model(m, idx : int) -> void:
	if !(m is Dictionary):
		return
	# JSON.parse_string makes every number a float, which would never match model_saved again
	model = Link._intify(m)
	model_idx = idx
	model_saved = JSON.stringify(model)
	_build_model_page()
	_model_changed()


# Reply to every rf command: keep the cached radio and model in step, so a later set_radio / "Save to TX" doesn't put old values back
func _apply_rf(m : Dictionary) -> void:
	if !radio.is_empty():
		for k in [["rf_power", "power"], ["rf_pa_mode", "pa_mode"], ["rf_freq_offset", "freq_offset"], ["rf_vco_per_hop", "vco_per_hop"]]:
			if m.has(k[1]):
				radio[k[0]] = m[k[1]]
	if !model.is_empty() && !model_saved.is_empty():
		var saved = Link._intify(JSON.parse_string(model_saved))
		for k in ["send_settings", "servo_hz"]:
			if m.has(k):
				model[k] = m[k]
				if saved is Dictionary:
					saved[k] = m[k]
		if saved is Dictionary:
			model_saved = JSON.stringify(saved)
		_model_changed()


func _model_changed() -> void:
	save_bar.visible = !model.is_empty() && JSON.stringify(model) != model_saved
	# the Live page bars say what each channel carries
	var names := _channel_names()
	for i in ch_bars.size():
		ch_bars[i].title = "CH%d %s" % [i + 1, str(names[i]).trim_suffix(" switch")]
		ch_bars[i].queue_redraw()


func _build_model_page() -> void:
	var sc : ScrollContainer = pages.get("Model")
	var keep := sc.scroll_vertical if sc else 0
	for ch in model_box.get_children():
		model_box.remove_child(ch)
		ch.queue_free()
	fm_tabs.clear()
	_model_card()
	if !model.is_empty():
		_airframe_section()
		_channels_section()
		_button_section()
		_rates_section()
		_trims_section()
		_throttle_section()
		_timers_section()
		_receiver_section()
		_json_section()
	if sc:
		sc.set_deferred("scroll_vertical", keep)


# After an edit that changes what the page shows, not just a value on it
func _model_reshaped() -> void:
	_model_changed()
	_build_model_page.call_deferred()


func _model_card() -> void:
	var c := _card(model_box, "Model")
	var slot := OptionButton.new()
	slot.focus_mode = FOCUS_NONE
	slot.custom_minimum_size.y = 46
	slot.size_flags_horizontal = SIZE_EXPAND_FILL
	for i in max(3, model_names.size()):
		slot.add_item("%d  ·  %s" % [i + 1, str(model_names[i]) if i < model_names.size() else "Model %d" % (i + 1)])
	slot.select(model_idx)
	slot.item_selected.connect(func(i):
		var picked_name := slot.get_item_text(i)
		slot.select(model_idx) # snaps back until the transmitter confirms the switch
		if i != model_idx:
			_confirm("Switch model?", "The transmitter restarts its radio with the binding of %s. Only do this on the ground." % picked_name,
				"Switch", func(): _send({"cmd": "select_model", "idx": i})))
	var more := MenuButton.new()
	more.text = "⋮"
	more.flat = false
	more.focus_mode = FOCUS_NONE
	more.custom_minimum_size = Vector2(46, 46)
	more.get_popup().add_item("Reload from transmitter")
	more.get_popup().add_item("Reset to defaults")
	more.get_popup().id_pressed.connect(func(id):
		if id == 0:
			_reload_model()
			return
		_confirm("Reset model?", "Everything in this model goes back to defaults, including its binding.", "Reset",
			func(): _send({"cmd": "reset_model"}), true))
	var head := _hbox(8)
	head.add_child(slot)
	head.add_child(more)
	c.add_child(head)
	if model.is_empty():
		c.add_child(_wrap("Model settings appear here once the transmitter is connected."))
		return
	_edit(c, "Name", str(model.get("name", "")), func(t): model["name"] = t; _model_changed())


func _airframe_section() -> void:
	var wing : String = model.get("wing", "normal")
	var s := _section(model_box, "Airframe")
	_option(s, "Wing", [["One aileron channel", "normal"], ["Two ailerons (flaperons)", "flaperon"], ["Flying wing (elevons)", "elevon"]], wing, _set_wing)
	if wing != "elevon":
		_option(s, "Tail", [["Normal", "normal"], ["V-tail", "v_tail"]], model.get("tail", "normal"),
			func(x): model["tail"] = x; _model_reshaped())
	if wing != "normal":
		_step(s, "Aileron differential", model.get("ail_diff", 0), 0, 100, 5, "%", func(x): model["ail_diff"] = int(x); _model_changed(),
			"less down than up travel, 30 % is a common start")
	_step(s, "Aileron → rudder", model.get("ail_to_rud", 0), -100, 100, 5, "%", func(x): model["ail_to_rud"] = int(x); _model_changed(),
		"rudder follows the ailerons for smoother turns")
	if wing == "flaperon":
		_step(s, "Flap → elevator", model.get("flap_to_ele", 0), -100, 100, 5, "%", func(x): model["flap_to_ele"] = int(x); _model_changed(),
			"elevator correction while the flaps are down")


# The second aileron needs a channel of its own: it gets CH5, and CH5 goes back to its switch without it
func _set_wing(wing : String) -> void:
	model["wing"] = wing
	var chans = model.get("channels")
	if chans is Array && chans.size() > 4:
		var keys : Array = chans.map(_src_key)
		if wing == "flaperon" && !("out4" in keys):
			chans[4] = _src_of("out4")
			_toast("CH5 now carries the second aileron")
		elif wing != "flaperon" && keys[4] == "out4":
			chans[4] = _src_of("aux0")
	_model_reshaped()


# What a channel carries as a short key: "out2" (mixer result), "aux0" (switch), "none", or "" for anything only the JSON editor sets
func _src_key(src) -> String:
	if !(src is Dictionary):
		return ""
	var kind := str(src.get("src", "none"))
	if kind in ["none", "button"]:
		return kind
	return kind + str(int(src.get("n", 0))) if kind in ["out", "aux"] else ""


func _src_of(key : String) -> Dictionary:
	if key in ["none", "button"]:
		return {"src": key}
	return {"src": key.left(3), "n": int(key.substr(3))}


# Everything a channel can carry as [[label, key], ...], named for this model's wing and tail
func _inputs() -> Array:
	var wing : String = model.get("wing", "normal")
	var vtail : bool = model.get("tail", "normal") == "v_tail" && wing != "elevon"
	var a := [
		[{"elevon": "Elevon 1", "flaperon": "Aileron 1"}.get(wing, "Aileron"), "out0"],
		["Elevon 2" if wing == "elevon" else "V-tail 1" if vtail else "Elevator", "out1"],
		["Throttle", "out2"],
		["V-tail 2" if vtail else "Rudder", "out3"],
	]
	var mixed : Array = model.get("mixes", []).map(func(mx): return int(mx.get("dst", 0)))
	for n in range(4, 8):
		if n == 4 && wing == "flaperon":
			a.append(["Aileron 2", "out4"])
		elif n in mixed:
			a.append(["Mix %d" % (n + 1), "out%d" % n])
	for n in [0, 1, 4, 5, 6, 7, 2, 3]:
		a.append([AUX[n][0] + ("" if str(AUX[n][0]).begins_with("Switch") else " switch"), "aux%d" % n])
	if model.has("button"):
		a.append(["Bind button", "button"])
	a.append(["Off (centre)", "none"])
	return a


# One name per receiver channel for what it carries
func _channel_names() -> Array:
	var names := {}
	for it in _inputs():
		names[it[1]] = it[0]
	var chans = model.get("channels")
	var out := []
	for i in 8:
		var key := _src_key(chans[i]) if chans is Array && i < chans.size() else "out%d" % i
		out.append(names.get(key, "Mix %d" % (int(key.substr(3)) + 1) if key.begins_with("out") else "Custom"))
	return out


# The throttle channel fails safe to low throttle, a channel that loses the throttle holds again
func _set_channel(i : int, key : String) -> void:
	var o : Dictionary = model["outputs"][i]
	if key == "out2":
		o["failsafe"] = 1000
	elif _src_key(model["channels"][i]) == "out2":
		o["failsafe"] = null
	model["channels"][i] = _src_of(key)


func _channels_section() -> void:
	var outs : Array = model.get("outputs", [])
	var chans = model.get("channels")
	var has_map : bool = chans is Array && chans.size() == outs.size()
	var names := _channel_names()
	# "0123" = AETR: which mixer result CH1-4 carry
	var order := "".join(chans.slice(0, 4).map(func(c): return _src_key(c).trim_prefix("out"))) if has_map else "0123"
	var s := _section(model_box, "Channels", {"0123": "AETR", "2013": "TAER"}.get(order, "custom order"))
	if has_map:
		_option(s, "CH1-4 order", [["Custom", ""], ["AETR  ·  FlySky, Futaba", "0123"], ["TAER  ·  Spektrum, JR", "2013"]],
			order if order in ["0123", "2013"] else "", func(x):
				for i in x.length():
					_set_channel(i, "out" + x[i])
				_model_reshaped())
	else:
		s.add_child(_wrap("Update the transmitter's firmware to choose what each channel carries."))
	var hdr := _lbl("reversed", "Muted")
	hdr.horizontal_alignment = HORIZONTAL_ALIGNMENT_RIGHT
	s.add_child(hdr)
	for i in outs.size():
		var o : Dictionary = outs[i]
		var h := _hbox(14)
		if has_map:
			var key := _src_key(chans[i])
			var items := _inputs()
			if !items.any(func(it): return it[1] == key):
				items.append([names[i], key])
			h.add_child(_dropdown(items, key, func(k): _set_channel(i, k); _model_reshaped()))
		var rev := W.Switch.new(o.get("reverse", false))
		rev.toggled.connect(func(on): o["reverse"] = on; _model_changed())
		h.add_child(rev)
		_row(s, "CH%d" % (i + 1) if has_map else "CH%d  ·  %s" % [i + 1, names[i]], h)
	if outs.is_empty():
		return

	s.add_child(_lbl("SERVO FINE-TUNING", "Heading"))
	var o : Dictionary = outs[_pick(s, "out", range(outs.size()).map(func(i): return "CH%d  ·  %s" % [i + 1, names[i]]))]
	_step(s, "Sub-trim", o.get("subtrim", 0), -200, 200, 5, " us", func(x): o["subtrim"] = int(x); _model_changed())
	_step(s, "Endpoint low", o.get("min", 100), 0, 150, 5, "%", func(x): o["min"] = int(x); _model_changed())
	_step(s, "Endpoint high", o.get("max", 100), 0, 150, 5, "%", func(x): o["max"] = int(x); _model_changed())
	_step(s, "Servo speed", o.get("speed_ms", 0), 0, 5000, 100, " ms", func(x): o["speed_ms"] = int(x); _model_changed(),
		"time for full travel, 0 = instant")
	var fs = o.get("failsafe")
	# Lambdas capture locals by value and the stepper is created after the switch, so the switch reaches it through this holder
	var fs_ref := {"step": null}
	_switch(s, "Failsafe", fs != null, func(on):
		o["failsafe"] = int(fs_ref.step.v) if on else null
		_model_changed(), "position the receiver holds if the signal is lost")
	fs_ref.step = _step(s, "Failsafe position", fs if fs != null else 1500, 900, 2100, 10, " us",
		func(x): if o.get("failsafe") != null: o["failsafe"] = int(x); _model_changed())


# Flight mode tabs for the sections that edit one flight mode at a time. Returns the mode being edited
func _fm_seg(parent : Node, fms : Array) -> int:
	var sel := clampi(int(picked.get("fm", 0)), 0, fms.size() - 1)
	if fms.size() > 1:
		var seg := _seg(range(fms.size()).map(func(i): return [str(fms[i].get("name", "")), i]), sel,
			func(i): picked["fm"] = i; _build_model_page.call_deferred())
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
	var old : Array = model.get("flight_modes", [])
	var fms := []
	for p in RATE_PRESETS[i][1]:
		var fm : Dictionary = old[min(fms.size(), old.size() - 1)].duplicate(true)
		fm["name"] = p[0]
		fm["rates"] = range(3).map(func(_a): return {"rate": p[1], "expo": p[2]})
		fms.append(fm)
	model["flight_modes"] = fms
	split_axes = false
	picked["fm"] = 0
	_toast("%s rates set - Save to TX to keep them" % RATE_PRESETS[i][0])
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
	_model_changed()


func _rates_section() -> void:
	var fms : Array = model.get("flight_modes", [])
	if fms.is_empty():
		return
	var s := _section(model_box, "Rates & expo", "%d flight mode%s" % [fms.size(), "" if fms.size() == 1 else "s"])
	var presets := _dropdown([["Start from a preset...", -1]] + range(RATE_PRESETS.size()).map(func(i): return [_preset_label(RATE_PRESETS[i]), i]),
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
		var legend := _hbox(16)
		legend.alignment = BoxContainer.ALIGNMENT_CENTER
		for a in 3:
			var l := _lbl(RATE_AXES[a], "Muted")
			l.add_theme_color_override("font_color", AXIS_COLS[a])
			legend.add_child(l)
		s.add_child(legend)

	for a in (3 if split else 1):
		var who : Array = [rates[a]] if split else rates
		_step(s, RATE_AXES[a] + " rate" if split else "Rate", rates[a].get("rate", 100), 0, 150, 5, "%",
			func(x): _set_rates(who, "rate", int(x)); draw.call())
		_step(s, RATE_AXES[a] + " expo" if split else "Expo", rates[a].get("expo", 0), -100, 100, 5, "%",
			func(x): _set_rates(who, "expo", int(x)); draw.call())
	_switch(s, "Separate values per axis", split, func(on):
		split_axes = on
		if !on:
			_set_rates(rates, "rate", rates[0].get("rate", 100))
			_set_rates(rates, "expo", rates[0].get("expo", 0))
		_model_reshaped())
	_edit(s, "Mode name", str(fm.get("name", "")), func(t):
		fm["name"] = t
		for seg in fm_tabs:
			seg.get_child(f).text = t
		_model_changed())
	var btns := []
	if fms.size() < 3:
		btns.append(_btn("Add flight mode", func():
			var n : Dictionary = fm.duplicate(true)
			n["name"] = "FM%d" % (fms.size() + 1)
			fms.append(n)
			picked["fm"] = fms.size() - 1
			_model_reshaped()))
	if fms.size() > 1:
		btns.append(_btn("Remove this mode", func(): fms.remove_at(f); _model_reshaped()))
	_btn_row(s, btns)
	s.add_child(_wrap("Rate is how far the surfaces move at full stick. Expo softens the response around the centre without changing the full throw (Futaba counts expo the other way round). The Flight mode switch on the Live page picks the mode."))


func _trims_section() -> void:
	var fms : Array = model.get("flight_modes", [])
	if fms.is_empty():
		return
	var s := _section(model_box, "Trims & flap", "per flight mode")
	var fm : Dictionary = fms[_fm_seg(s, fms)]
	var trims : Array = fm.get("trims", [0, 0, 0, 0])
	for a in 4:
		_step(s, AXES[a] + " trim", trims[a], -250, 250, 5, "%", func(x): trims[a] = int(x); _model_changed(), "", 0.1)
	_step(s, "Flap position", fm.get("flap", 0), -1000, 1000, 50, "%", func(x): fm["flap"] = int(x); _model_changed(),
		"used by flaperons and Flap → elevator", 0.1)


func _throttle_section() -> void:
	var s := _section(model_box, "Throttle")
	var thr : Dictionary = model.get("throttle", {})
	var curve : Array = thr.get("curve", [-1000, -500, 0, 500, 1000])
	var opt := _option(s, "Curve", [["Custom", []]] + THR_CURVES, curve, func(c):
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
		_step(s, "At %d %% stick" % (i * 25), (curve[i] + 1000) / 20.0, 0, 100, 5, "%",
			func(x): curve[i] = roundi(x * 20 - 1000); _model_changed(); draw.call())
	_step(s, "Cut pulse", thr.get("cut_us", 1000), 900, 2100, 10, " us", func(x): thr["cut_us"] = int(x); _model_changed(),
		"sent on the throttle channel while Throttle cut is on")


func _timers_section() -> void:
	var tms : Array = model.get("timers", [])
	var s := _section(model_box, "Timers")
	if tms.is_empty():
		return
	var tm : Dictionary = tms[_pick(s, "timer", range(tms.size()).map(func(i): return "Timer %d  ·  %s" % [i + 1, tms[i].get("name", "")]))]
	_edit(s, "Name", str(tm.get("name", "")), func(t): tm["name"] = t; _model_changed())
	var md : Dictionary = tm.get("mode", {"run": "off"})
	_option(s, "Runs", [["Never", "off"], ["Always", "always"], ["Above a throttle level", "throttle_above"]], md.get("run", "off"),
		func(x):
			md["run"] = x
			if x == "throttle_above" && !md.has("pct"): md["pct"] = 10
			elif x != "throttle_above": md.erase("pct")
			tm["mode"] = md
			_model_reshaped())
	if md.get("run") == "throttle_above":
		_step(s, "Throttle level", md.get("pct", 10), 0, 100, 5, "%", func(x): md["pct"] = int(x); _model_changed())
	_step(s, "Countdown", tm.get("countdown_s", 0), 0, 3600, 30, " s", func(x): tm["countdown_s"] = int(x); _model_changed(), "0 = count up")


# The stock bind button: what a single press does (Source::Button); ten quick presses always bind
func _button_section() -> void:
	var s := _section(model_box, "Bind button", "single press")
	if !model.has("button"):
		s.add_child(_wrap("Update the transmitter's firmware to use the bind button."))
		return
	var b : Dictionary = model["button"]
	var mode := str(b.get("mode", "toggle"))
	_option(s, "Single press", [["Toggle on / off", "toggle"], ["Step through positions", "cycle"], ["Pulse", "pulse"]], mode,
		func(x):
			match x:
				"cycle": model["button"] = {"mode": "cycle", "steps": _even_steps(3)}
				"pulse": model["button"] = {"mode": "pulse", "ms": 500}
				_: model["button"] = {"mode": "toggle"}
			_model_reshaped())
	if mode == "cycle":
		var steps : Array = b.get("steps", [])
		_step(s, "Positions", steps.size(), 2, 6, 1, "", func(x):
			b["steps"] = _even_steps(int(x))
			_model_reshaped(), "each press moves to the next, then back to the first")
		s.add_child(_wrap("Values: %s" % ", ".join(steps.map(func(v): return str(int(v))))))
	elif mode == "pulse":
		_step(s, "Pulse length", b.get("ms", 500), 50, 10000, 50, " ms", func(x): b["ms"] = int(x); _model_changed(),
			"on for this long after each press, e.g. a drop release")
	# Anything else (set in Edit as JSON) shows as Custom and is left alone unless another entry is picked
	var fm_src = model.get("fm_source", {})
	var fm_key := "custom"
	if fm_src is Dictionary && fm_src.get("src") == "button":
		fm_key = "button"
	elif fm_src is Dictionary && fm_src.get("src") == "aux" && int(fm_src.get("n", -1)) == 2:
		fm_key = "aux"
	var fm_items := [["Flight mode switch", "aux"], ["Bind button", "button"]]
	if fm_key == "custom":
		fm_items.append(["Custom (JSON)", "custom"])
	_option(s, "Flight mode from", fm_items, fm_key,
		func(x):
			if x == "custom":
				return
			model["fm_source"] = {"src": "button"} if x == "button" else {"src": "aux", "n": 2}
			_model_reshaped())
	s.add_child(_wrap("Give the button a channel under Channels, or let it pick the flight mode (3 positions = FM1-3). " +
		"Each press takes ~0.6 s to register. Ten quick presses, then one more to confirm, bind a receiver (FLY, within 2 min of power-on, throttle not used yet). " +
		"Don't hold it while switching on: that starts the stock radio's own bind mode."))


# n values spread evenly over -1000..1000
func _even_steps(n : int) -> Array:
	n = clampi(n, 2, 6)
	return range(n).map(func(i): return roundi(-1000 + 2000.0 * i / (n - 1)))


func _receiver_section() -> void:
	var s := _section(model_box, "Receiver")
	s.add_child(_btn("Bind receiver", func():
		_confirm("Bind now?", "Power the receiver in bind mode first (FLY mode only). This model gets a new binding; other receivers bound to it must be re-bound.",
			"Bind", func():
				if _send({"cmd": "bind"}):
					_set_bind_text("Binding..."))))
	if model.has("button"):
		s.add_child(_wrap("Or press the transmitter's bind button ten times quickly, then once more to confirm."))
	bind_lbl = _note(s, "")
	_say(bind_lbl, bind_text)
	_switch(s, "Send failsafe", model.get("send_failsafe", false), func(on): model["send_failsafe"] = on; _model_changed(),
		"push the failsafe positions from Channels to the receiver")
	_switch(s, "Telemetry", model.get("telemetry", false), func(on): model["telemetry"] = on; _model_changed(),
		"receiver voltage and signal (experimental)")


func _json_section() -> void:
	var s := _section(model_box, "Edit as JSON", "mixes, logic, sources")
	var je := TextEdit.new()
	je.custom_minimum_size.y = 320
	je.wrap_mode = TextEdit.LINE_WRAPPING_BOUNDARY
	je.text = JSON.stringify(model, "  ")
	s.add_child(je)
	s.add_child(_btn("Apply JSON", func():
		var m = JSON.parse_string(je.text)
		if !(m is Dictionary) || !_model_shape_ok(m):
			_toast("That JSON is not a valid model", S.BAD)
			return
		model = Link._intify(m)
		_model_reshaped()
		_toast("JSON applied - tap Save to TX to store it")))


func _set_bind_text(text : String) -> void:
	bind_text = text
	if is_instance_valid(bind_lbl):
		_say(bind_lbl, text)


# Checks only what _build_model_page indexes without a fallback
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
func _reload_model() -> void:
	model_reload = _send({"cmd": "get_model"})


func _save_model() -> void:
	if _send_model(model):
		_toast("Saving...")


# Remembers what was sent, so the ok reply marks exactly that as saved (not later edits)
func _send_model(m : Dictionary) -> bool:
	if !_send({"cmd": "set_model", "idx": model_idx, "model": m}):
		return false
	model_sent = JSON.stringify(m)
	return true


# Radio page


func _radio_page() -> Control:
	var v := _vbox(12)
	var c := _card(v, "Stick calibration")
	for i in 4:
		var h := _hbox(12)
		h.custom_minimum_size.y = 34
		h.add_child(_lbl(AXES[i], "", true))
		var limits := _lbl("", "Muted") # calibrated min · centre · max
		var now := _lbl("--")
		now.horizontal_alignment = HORIZONTAL_ALIGNMENT_RIGHT
		now.custom_minimum_size.x = 76
		h.add_child(limits)
		h.add_child(now)
		c.add_child(h)
		cal_range_lbls.append(limits)
		raw_lbls.append(now)
	cal_lbl = _wrap("Move every stick to all of its ends, let them centre, then tap Finish.", "")
	cal_lbl.add_theme_color_override("font_color", S.WARN)
	cal_lbl.visible = false
	c.add_child(cal_lbl)
	cal_btn = _btn("Calibrate sticks", func(): _send({"cmd": "cal_stop" if last_st.get("cal", false) else "cal_start"}))
	c.add_child(cal_btn)

	c = _card(v, "Power")
	range_sw = _switch(c, "Range check", false, func(on): _send({"cmd": "range", "on": on}),
		"low radio power: walk ~30 m away, controls must still respond")
	ble_step = _step(c, "Bluetooth power", -12, -12, 9, 3, " dBm", func(x):
		if radio.is_empty(): return
		radio["ble_dbm"] = int(x)
		# Only this field, the cached radio may be older than what the transmitter has
		_send({"cmd": "set_radio", "radio": {"ble_dbm": int(x)}}), "low keeps it away from the control link")

	c = _section(v, "RF tuning", "A7105")
	c.add_child(_wrap("Applies live on the transmitter without restarting. Use Save to keep across reboots."))
	rf_pa_opt = _option(c, "PA switch mode", [["0 · Cross 33/31", 0], ["1 · Normal 31/33", 1], ["2 · Stock 01/3C", 2]], 0,
		func(x): _send({"cmd": "rf", "pa_mode": x}))
	rf_pwr_step = _step(c, "TX power (0x28)", 31, 0, 31, 1, "", func(x):
		_send({"cmd": "rf", "power": int(x)}), "31 = max (+1 dBm), 4 = low, 0 = min (-23 dBm)")
	rf_lo_step = _step(c, "LO freq offset", 0, -300, 300, 10, "", func(x):
		_send({"cmd": "rf", "freq_offset": int(x)}), "crystal trim (~1 kHz/step, Multiprotocol)")
	rf_vco_sw = _switch(c, "Per-hop VCO cal", true, func(on):
		_send({"cmd": "rf", "vco_per_hop": on}), "off = fixed 0x0A (Multiprotocol/OpenI6X)")
	rf_cfg_sw = _switch(c, "Send 0xAA settings", true, func(on):
		_send({"cmd": "rf", "send_settings": on}), "sends PWM servo refresh rate every ~5 s")
	rf_hz_step = _step(c, "Servo refresh", 50, 50, 400, 10, " Hz", func(x):
		_send({"cmd": "rf", "servo_hz": int(x)}), "50 Hz for standard analog servos")
	rf_lbl = _note(c)
	rf_vco_lbl = _note(c)
	var rf_save := _btn("Save RF", func():
		if _send({"cmd": "rf", "save": true}):
			_toast("RF settings saved", S.OK), "Accent")
	_btn_row(c, [_btn("Read VCO", func(): _send({"cmd": "rf"})), rf_save])

	c = _section(v, "Hop sync test")
	c.add_child(_wrap("Changes apply instantly on the transmitter (not saved, reset on restart). Step through the offset and watch the servos; Save keeps the best one in this model."))
	hop_step = _step(c, "Hop offset", 0, 0, 15, 1, "", func(x): _send({"cmd": "hop", "offset": int(x)}),
		"receiver's index of our first hop channel")
	hop_sw = _switch(c, "Multiprotocol hop flag", false, func(on): _send({"cmd": "hop", "flag": on}),
		"payload[36] |= 0x80/0x90 (stock FS-i4: off)")
	hop_lbl = _note(c)
	c.add_child(_btn("Save offset to model", func():
		if model.is_empty():
			_toast("Model not loaded yet", S.WARN)
			return
		var off := int(hop_step.v)
		_confirm("Save hop offset %d?" % off, "Stores it in Model %d's binding. The radio restarts briefly." % (model_idx + 1), "Save", func():
			var m : Dictionary = Link._intify(JSON.parse_string(model_saved))
			m["binding"]["hop_offset"] = off
			if _send_model(m):
				model["binding"] = m["binding"].duplicate(true) # only the binding, unsaved edits stay
				_toast("Saving hop offset %d..." % off))))
	return v


func _update_radio() -> void:
	ble_step.set.call(float(radio.get("ble_dbm", -12)))
	rf_pa_opt.select(clampi(int(radio.get("rf_pa_mode", 0)), 0, 2))
	rf_pwr_step.set.call(float(radio.get("rf_power", 31)))
	rf_lo_step.set.call(float(radio.get("rf_freq_offset", 0)))
	rf_vco_sw.set_on(radio.get("rf_vco_per_hop", true))
	rf_cfg_sw.set_on(model.get("send_settings", true))
	rf_hz_step.set.call(float(model.get("servo_hz", 50)))
	var cal : Array = radio.get("cal", [])
	for i in min(4, cal.size()):
		cal_range_lbls[i].text = "%d · %d · %d" % [cal[i].get("min", 0), cal[i].get("center", 0), cal[i].get("max", 0)]
	about_lbl.text = "Firmware %s" % hello.get("fw", "?")


# System page


func _system_page() -> Control:
	var v := _vbox(12)
	var c := _card(v, "Transmitter mode")
	c.add_child(_wrap("Switching reboots the transmitter. The app reconnects by itself."))
	for m in MODES:
		var key : String = m[0]
		var b := Button.new()
		b.focus_mode = FOCUS_NONE
		b.toggle_mode = true
		b.alignment = HORIZONTAL_ALIGNMENT_LEFT
		b.text = "%s\n%s" % [m[1], m[2]]
		b.custom_minimum_size.y = 66
		b.pressed.connect(func():
			b.set_pressed_no_signal(str(last_st.get("mode", "")).to_lower() == key)
			_confirm("Restart in %s mode?" % m[1], m[2] + ".", "Restart", func(): _send({"cmd": "mode", "to": key})))
		c.add_child(b)
		mode_btns[key] = b

	c = _card(v, "About")
	var h := _hbox(12)
	about_lbl = _lbl("Not connected", "", true)
	about_lbl.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
	h.add_child(about_lbl)
	h.add_child(_btn("Reconnect", func():
		Link.transport.stop()
		Link.start.call_deferred()
		_toast("Reconnecting...")))
	c.add_child(h)

	c = _section(v, "Developer", "raw commands")
	c.add_child(_wrap("Send a raw JSON command (see PROTOCOL.md). Replies are logged and shown here."))
	var raw := LineEdit.new()
	raw.placeholder_text = '{"cmd":"status"}'
	raw.custom_minimum_size.y = 44
	c.add_child(raw)
	var dev_lbl := _note(c, "")
	dev_lbl.add_theme_font_size_override("font_size", 12)
	var send_raw := func(_t = ""):
		var o = JSON.parse_string(raw.text)
		if !(o is Dictionary):
			_say(dev_lbl, "not valid JSON")
		elif _send(o):
			_say(dev_lbl, "sent " + raw.text)
	raw.text_submitted.connect(send_raw)
	c.add_child(_btn("Send", send_raw))
	Link.message.connect(func(m): _say(dev_lbl, JSON.stringify(m).left(400)))
	return v


func _update_mode_btns(mode : String) -> void:
	mode = mode.to_lower()
	for k in mode_btns:
		mode_btns[k].set_pressed_no_signal(k == mode)


# Demo data (desktop / screenshots)


func _start_demo() -> void:
	online = true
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
		"mixes": [], "logic": [], "outputs": outputs, "channels": ["out0", "out1", "out2", "out3", "aux0", "aux1", "aux4", "aux5"].map(_src_of),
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
	online = on
	if !on:
		last_st = {}
		_pkt_prev = -1
		stick_l.clear()
		stick_r.clear()
		for b in ch_bars:
			b.clear()
	_update_pill()


func _on_live(st : Dictionary) -> void:
	var first := last_st.is_empty()
	last_st = st

	# Model card: name, flight mode and state chips
	model_name_lbl.text = str(st.get("name", "--"))
	fm_lbl.text = "Flight mode %d  ·  %s" % [int(st.get("fm", 0)) + 1, st.get("fm_name", "")]
	for ch in chips.get_children():
		ch.queue_free()
	var mode := str(st.get("mode", "")).to_lower()
	chips.add_child(_chip(mode.to_upper(), S.ACCENT))
	if !st.get("ppm", false):
		chips.add_child(_chip("NO STICKS", S.BAD))
	elif st.get("cut", false):
		chips.add_child(_chip("THR CUT", S.WARN))
	elif mode != "fly":
		pass # radio is off outside FLY, arm state means nothing
	elif st.get("armed", true):
		chips.add_child(_chip("ARMED", S.OK))
	else:
		chips.add_child(_chip("THR LOCK", S.WARN))
	if st.get("range", false):
		chips.add_child(_chip("RANGE", S.WARN))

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
	var tnames : Array = model.get("timers", [])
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

	# Radio and System pages
	var hp : Dictionary = st.get("hop", {})
	if !hp.is_empty():
		_say(hop_lbl, "Transmitter now: offset %d, flag %s" % [int(hp.get("offset", 0)), "on" if hp.get("flag", false) else "off"])
		if first:
			hop_step.set.call(float(hp.get("offset", 0)))
			hop_sw.set_on(hp.get("flag", false))
	var rf : Dictionary = st.get("rf", {})
	if !rf.is_empty():
		_say(rf_lbl, "Active: pwr %d · pa %d · lo %+d · vco %s · %d Hz (%d cfg pkts)" % [
			int(rf.get("pwr", 31)), int(rf.get("pa", 0)), int(rf.get("lo", 0)),
			"per-hop" if rf.get("vco", true) else "0x0A", int(rf.get("hz", 50)), int(rf.get("cfg_pkts", 0))])
		if first:
			rf_pa_opt.select(clampi(int(rf.get("pa", 0)), 0, 2))
			rf_pwr_step.set.call(float(rf.get("pwr", 31)))
			rf_lo_step.set.call(float(rf.get("lo", 0)))
			rf_vco_sw.set_on(rf.get("vco", true))
			rf_hz_step.set.call(float(rf.get("hz", 50)))
	var raw : Array = st.get("raw", [])
	for i in min(raw.size(), raw_lbls.size()):
		raw_lbls[i].text = "%d us" % int(raw[i])
	var calibrating : bool = st.get("cal", false)
	cal_lbl.visible = calibrating
	cal_btn.text = "Finish calibration" if calibrating else "Calibrate sticks"
	cal_btn.theme_type_variation = "Accent" if calibrating else ""
	range_sw.set_on(st.get("range", false))
	_update_mode_btns(mode)
	if first:
		_update_pill()


func _on_message(m : Dictionary) -> void:
	match m.get("t", ""):
		"hello":
			hello = m
			model_names = m.get("models", [])
			# Another slot became active behind our back: unsaved edits belong to the old one
			if int(m.get("model", 0)) != model_idx:
				model_reload = true
			model_idx = int(m.get("model", 0))
			_update_mode_btns(str(m.get("mode", "")))
			_build_model_page()
			_update_pill()
		"models":
			model_names = m.get("names", [])
			model_idx = int(m.get("active", model_idx))
			_build_model_page()
		"model":
			var idx := int(m.get("idx", 0))
			var tx_model = m.get("model", {})
			# Every reconnect asks for the model again: keep unsaved edits, only note what the TX has
			if save_bar.visible && idx == model_idx && !model_reload && tx_model is Dictionary:
				model_saved = JSON.stringify(tx_model)
				# The binding is never a pending edit, and a bind just done must survive the next save
				if tx_model.has("binding"):
					model["binding"] = tx_model["binding"].duplicate(true)
				_model_changed()
			else:
				_set_model(tx_model, idx)
			model_reload = false
		"radio":
			radio = m.get("radio", {})
			_update_radio()
			_send({"cmd": "rf"})
		"rf":
			_apply_rf(m)
			_say(rf_vco_lbl, "VCO ref [00,50,A0,fb]: %s\nhop banks: %s" % [m.get("vco_ref", []), m.get("vco_banks", [])])
			print("[FSI4] rf ", JSON.stringify(m))
		"bind":
			var ok : bool = m.get("ok", false)
			if !ok:
				_set_bind_text("Bind failed: %s" % m.get("msg", ""))
			elif m.get("two_way", true):
				_set_bind_text("Bound - the receiver answered. It should respond now.")
			else:
				_set_bind_text("Bound one-way (like the stock radio). If the receiver LED is solid, remove the bind jumper and power-cycle the receiver.")
			if m.has("diag"):
				_set_bind_text(bind_text + "\n" + str(m["diag"]))
			_toast("Bind OK" if ok else "Bind failed", S.OK if ok else S.BAD)
			if ok:
				_send({"cmd": "get_model"})
		"ok":
			var cmd : String = m.get("cmd", "")
			match cmd:
				"set_model":
					model_saved = model_sent if model_sent != "" else JSON.stringify(model)
					_model_changed()
					_build_model_page()
					_toast("Model saved", S.OK)
					# The transmitter may have clamped or shortened what it stored
					_send({"cmd": "get_model", "idx": model_idx})
				"select_model", "reset_model":
					_send({"cmd": "hello"})
					_reload_model()
					_toast("Done", S.OK)
				"mode":
					_toast("Transmitter is restarting...")
				"set_radio", "aux", "range", "timer_reset", "stream", "hop":
					pass
				_:
					_toast(str(m.get("msg", "OK: " + cmd)))
		"err":
			_toast("%s: %s" % [m.get("cmd", ""), m.get("msg", "error")], S.BAD)
			if m.get("cmd", "") == "bind":
				_set_bind_text("Bind failed: %s" % m.get("msg", ""))
