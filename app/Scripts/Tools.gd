# The `Tools` autoload: the UI building blocks the pages are made of, plus toast, confirm and send.
extends Node

const S := preload("res://Scripts/UI/Style.gd")
const W := preload("res://Scripts/UI/Widgets.gd")

var folds := {} # fold title -> open
var host : Control # Main
var frame : MarginContainer # Main's safe area margins
var toast_box : PanelContainer
var toast_lbl : Label
var toast_tw : Tween
var overlay : Control


# Building blocks


func lbl(text : String, variation := "", expand := false) -> Label:
	var l := Label.new()
	l.text = text
	if variation != "":
		l.theme_type_variation = variation
	if expand:
		l.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		l.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	return l


func wrap_lbl(text : String, variation := "Muted") -> Label:
	var l := lbl(text, variation)
	l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	l.custom_minimum_size.x = 50
	l.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	return l


func btn(text : String, cb : Callable, variation := "") -> Button:
	var b := Button.new()
	b.text = text
	b.focus_mode = Control.FOCUS_NONE
	b.custom_minimum_size.y = 46
	if variation != "":
		b.theme_type_variation = variation
	b.pressed.connect(cb)
	return b


func hbox(sep := 10) -> HBoxContainer:
	var h := HBoxContainer.new()
	h.add_theme_constant_override("separation", sep)
	return h


func vbox(sep := 10) -> VBoxContainer:
	var v := VBoxContainer.new()
	v.add_theme_constant_override("separation", sep)
	return v


# Row of equally wide buttons
func btn_row(parent : Node, btns : Array) -> HBoxContainer:
	var h := hbox(10)
	parent.add_child(h)
	for b in btns:
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		h.add_child(b)
	return h


func card(parent : Node, title := "") -> VBoxContainer:
	var p := PanelContainer.new()
	p.mouse_filter = Control.MOUSE_FILTER_PASS # let swipes reach the ScrollContainer
	parent.add_child(p)
	var v := vbox(12)
	p.add_child(v)
	if title != "":
		v.add_child(lbl(title.to_upper(), "Heading"))
	return v


# Label (plus optional hint below it) on the left, control on the right
func row(parent : Node, label : String, ctl : Control, hint := "") -> void:
	var h := hbox(12)
	h.custom_minimum_size.y = 40
	parent.add_child(h)
	if hint == "":
		var l := lbl(label, "", true)
		l.vertical_alignment = VERTICAL_ALIGNMENT_CENTER
		h.add_child(l)
	else:
		var v := vbox(0)
		v.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		v.alignment = BoxContainer.ALIGNMENT_CENTER
		v.add_child(lbl(label, "", true))
		v.add_child(wrap_lbl(hint))
		h.add_child(v)
	ctl.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	h.add_child(ctl)


# Segmented control, items are [[label, value], ...], cb(value) on user taps
func seg(items : Array, current, cb : Callable) -> HBoxContainer:
	var h := hbox(4)
	var g := ButtonGroup.new()
	for it in items:
		var b := Button.new()
		b.text = str(it[0])
		b.toggle_mode = true
		b.button_group = g
		b.focus_mode = Control.FOCUS_NONE
		b.theme_type_variation = "Seg"
		b.custom_minimum_size = Vector2(56, 42)
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.set_pressed_no_signal(it[1] == current)
		var val = it[1]
		b.pressed.connect(func(): cb.call(val))
		h.add_child(b)
	h.set_meta("values", items.map(func(it): return it[1]))
	return h


func seg_set(h : HBoxContainer, value) -> void:
	var vals : Array = h.get_meta("values")
	var best := 0
	for i in vals.size(): # nearest position
		if absf(float(vals[i]) - float(value)) < absf(float(vals[best]) - float(value)):
			best = i
	for i in h.get_child_count():
		(h.get_child(i) as Button).set_pressed_no_signal(i == best)


# Stepper: [-] value [+], tap the value to type it. cb(value) after every change, shows value * show_k with the unit.
func step(parent : Node, label : String, value : float, lo : float, hi : float, step : float, unit : String,
		cb : Callable, hint := "", show_k := 1.0) -> Dictionary:
	var st := {"v": value}
	var h := hbox(4)
	var minus := Button.new()
	minus.text = "−"
	var plus := Button.new()
	plus.text = "+"
	for b in [minus, plus]:
		b.focus_mode = Control.FOCUS_NONE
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
	row(parent, label, h, hint)
	st["set"] = func(nv : float): st.v = nv; refresh.call()
	return st


func switch(parent : Node, label : String, on : bool, cb : Callable, hint := "") -> Control:
	var s := W.Switch.new(on)
	s.toggled.connect(cb)
	row(parent, label, s, hint)
	return s


# Dropdown, items are [[label, value], ...], cb(value) on user picks
func dropdown(items : Array, current, cb : Callable) -> OptionButton:
	var o := OptionButton.new()
	o.focus_mode = Control.FOCUS_NONE
	o.custom_minimum_size = Vector2(170, 42)
	for it in items:
		o.add_item(str(it[0]))
	o.select(max(0, items.map(func(it): return it[1]).find(current)))
	o.item_selected.connect(func(i): cb.call(items[i][1]))
	return o


# Dropdown in a labelled row
func option(parent : Node, label : String, items : Array, current, cb : Callable) -> OptionButton:
	var o := dropdown(items, current, cb)
	row(parent, label, o)
	return o


# Status line that takes no room while it has nothing to say (set it with say)
func note(parent : Node, variation := "Muted") -> Label:
	var l := wrap_lbl("", variation)
	l.visible = false
	parent.add_child(l)
	return l


func say(l : Label, text : String) -> void:
	l.text = text
	l.visible = text != ""


func edit(parent : Node, label : String, text : String, cb : Callable, max_len := 15) -> LineEdit:
	var e := LineEdit.new()
	e.text = text
	e.max_length = max_len
	e.custom_minimum_size = Vector2(170, 42)
	e.text_changed.connect(cb)
	row(parent, label, e)
	return e


# A card that is one collapsible section, remembers open/closed by title across rebuilds
func section(parent : Node, title : String, sub := "") -> VBoxContainer:
	var box := vbox(8)
	card(parent).add_child(box)
	var head := Button.new()
	head.focus_mode = Control.FOCUS_NONE
	head.alignment = HORIZONTAL_ALIGNMENT_LEFT
	head.custom_minimum_size.y = 34
	head.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	head.theme_type_variation = "Flat"
	for col in ["font_color", "font_hover_color", "font_pressed_color", "font_hover_pressed_color"]:
		head.add_theme_color_override(col, S.TEXT)
	box.add_child(head)
	var body := vbox(8)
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


func chip(text : String, col : Color) -> Label:
	var l := lbl(text)
	l.add_theme_font_size_override("font_size", 12)
	l.add_theme_color_override("font_color", col.lightened(0.15))
	l.add_theme_stylebox_override("normal", S.box(Color(col, 0.16), 8, 9, 4))
	return l


# Fills a page (a ScrollContainer) with its margins and returns the column its content goes in
func page(sc : ScrollContainer) -> VBoxContainer:
	sc.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	var m := MarginContainer.new()
	m.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	for side in ["left", "right"]:
		m.add_theme_constant_override("margin_" + side, 12)
	m.add_theme_constant_override("margin_bottom", 16)
	var v := vbox(12)
	m.add_child(v)
	sc.add_child(m)
	return v


# Toast, confirm, send


# Main hands over itself and its safe area frame: toast and confirm are drawn over it
func attach(main : Control, main_frame : MarginContainer) -> void:
	host = main
	frame = main_frame
	toast_box = PanelContainer.new()
	toast_box.add_theme_stylebox_override("panel", S.box(Color("2b303c"), 14, 16, 12, S.LINE, 1))
	toast_box.mouse_filter = Control.MOUSE_FILTER_IGNORE
	toast_lbl = wrap_lbl("", "")
	toast_lbl.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	toast_box.add_child(toast_lbl)
	toast_box.anchor_left = 0.0
	toast_box.anchor_right = 1.0
	toast_box.anchor_top = 1.0
	toast_box.anchor_bottom = 1.0
	toast_box.offset_left = 24
	toast_box.offset_right = -24
	toast_box.grow_vertical = Control.GROW_DIRECTION_BEGIN
	toast_box.modulate.a = 0
	host.add_child(toast_box)


func toast(text : String, col := S.TEXT) -> void:
	print("[FSI4] toast: ", text)
	toast_lbl.text = text
	toast_lbl.add_theme_color_override("font_color", col)
	toast_box.offset_bottom = -(frame.get_theme_constant("margin_bottom") + 80)
	toast_box.offset_top = toast_box.offset_bottom - 10
	if toast_tw:
		toast_tw.kill()
	toast_tw = create_tween()
	toast_tw.tween_property(toast_box, "modulate:a", 1.0, 0.15)
	toast_tw.tween_interval(2.8)
	toast_tw.tween_property(toast_box, "modulate:a", 0.0, 0.4)


# Modal confirmation card
func confirm(title : String, text : String, ok_text : String, cb : Callable, danger := false) -> void:
	if overlay:
		overlay.queue_free()
	overlay = Control.new()
	overlay.set_anchors_preset(Control.PRESET_FULL_RECT)
	host.add_child(overlay)
	var dim := ColorRect.new()
	dim.color = Color(0, 0, 0, 0.6)
	dim.set_anchors_preset(Control.PRESET_FULL_RECT)
	overlay.add_child(dim)
	var c := CenterContainer.new()
	c.set_anchors_preset(Control.PRESET_FULL_RECT)
	overlay.add_child(c)
	var p := PanelContainer.new()
	p.custom_minimum_size.x = 400
	c.add_child(p)
	var v := vbox(14)
	p.add_child(v)
	v.add_child(lbl(title, "Title"))
	var body := wrap_lbl(text, "")
	body.custom_minimum_size.x = 360
	v.add_child(body)
	var close := func(): overlay.queue_free(); overlay = null
	btn_row(v, [btn("Cancel", close), btn(ok_text, func(): close.call(); cb.call(), "Danger" if danger else "Accent")])


func send(obj : Dictionary) -> bool:
	if Globals.demo:
		toast("demo: " + str(obj.get("cmd")))
		return true
	if !Link.send(obj):
		toast("Not connected to the transmitter", S.WARN)
		return false
	return true


# Remembers what was sent, so the ok reply marks exactly that as saved (not later edits)
func send_model(m : Dictionary) -> bool:
	if !send({"cmd": "set_model", "idx": Globals.model_idx, "model": m}):
		return false
	Globals.model_sent = JSON.stringify(m)
	return true
