# Custom-drawn widgets: stick box, centre-zero channel bar, response curve, on/off switch. Colours come from Style.gd.
extends RefCounted

const S := preload("res://Scripts/UI/Style.gd")


# Square gimbal view, x/y in -1000..1000 (y up = +)
class StickView extends Control:
	var x := 0.0
	var y := 0.0
	var label_x := ""
	var label_y := ""
	var live := false


	func _init() -> void:
		custom_minimum_size = Vector2(120, 120)
		mouse_filter = Control.MOUSE_FILTER_PASS
		size_flags_horizontal = Control.SIZE_EXPAND_FILL
		# Stay square: height follows the width the row gives us
		resized.connect(func():
			if absf(custom_minimum_size.y - size.x) > 1:
				custom_minimum_size.y = size.x)


	func _draw() -> void:
		var side : float = min(size.x, size.y)
		var r := Rect2((size.x - side) / 2, 0, side, side)
		draw_style_box(S.box(S.CARD2, 16), r)
		var c := r.get_center()
		var half := side / 2 - 18
		var grid := S.LINE
		draw_line(Vector2(r.position.x + 12, c.y), Vector2(r.end.x - 12, c.y), grid, 1.5)
		draw_line(Vector2(c.x, r.position.y + 12), Vector2(c.x, r.end.y - 12), grid, 1.5)
		draw_arc(c, half * 0.5, 0, TAU, 48, grid, 1.0, true)
		draw_rect(Rect2(c - Vector2(half, half), Vector2(half, half) * 2), grid, false, 1.0)
		var font := get_theme_default_font()
		var fs := 11
		draw_string(font, Vector2(r.position.x + 10, r.end.y - 10), label_x, HORIZONTAL_ALIGNMENT_LEFT, -1, fs, S.MUTED)
		draw_string(font, Vector2(c.x + 6, r.position.y + 18), label_y, HORIZONTAL_ALIGNMENT_LEFT, -1, fs, S.MUTED)
		if !live:
			draw_circle(c, 9, S.LINE)
			return
		var p := c + Vector2(x, -y) / 1000.0 * half
		draw_line(c, p, Color(S.ACCENT, 0.45), 3.0, true)
		draw_circle(p, 15, Color(S.ACCENT, 0.22))
		draw_circle(p, 10, S.ACCENT)
		draw_string(font, Vector2(r.position.x + 10, r.position.y + 18), "%+d" % roundi(x / 10.0), HORIZONTAL_ALIGNMENT_LEFT, -1, fs, S.TEXT)
		draw_string(font, Vector2(r.end.x - 40, r.position.y + 18), "%+d" % roundi(y / 10.0), HORIZONTAL_ALIGNMENT_RIGHT, 30, fs, S.TEXT)


	func set_xy(nx : float, ny : float) -> void:
		if nx != x || ny != y || !live:
			x = clampf(nx, -1000, 1000)
			y = clampf(ny, -1000, 1000)
			live = true
			queue_redraw()


	func clear() -> void:
		live = false
		queue_redraw()


# Centre-zero bar for one output channel, value in % (-100..100, drawn up to ±150)
class ChannelBar extends Control:
	var title := ""
	var pct := 0.0
	var us := 0
	var live := false


	func _init(t : String) -> void:
		title = t
		custom_minimum_size = Vector2(0, 30)
		mouse_filter = Control.MOUSE_FILTER_PASS
		size_flags_horizontal = Control.SIZE_EXPAND_FILL


	func _draw() -> void:
		var font := get_theme_default_font()
		var lw := 124.0 # label column
		var vw := 58.0 # value column
		draw_string(font, Vector2(0, size.y / 2 + 6), title, HORIZONTAL_ALIGNMENT_LEFT, lw - 6, 14, S.TEXT)
		var track := Rect2(lw, size.y / 2 - 7, size.x - lw - vw, 14)
		draw_style_box(S.box(S.CARD2, 7), track)
		var cx := track.position.x + track.size.x / 2
		if live:
			var w := clampf(pct / 150.0, -1, 1) * track.size.x / 2
			var col := S.ACCENT if absf(pct) <= 100 else S.WARN
			var fill := Rect2(min(cx, cx + w), track.position.y, absf(w), track.size.y)
			if fill.size.x >= 1:
				draw_style_box(S.box(col, 7), fill)
		# ±100 % marks and centre
		for m in [-100.0, 100.0]:
			var mx : float = cx + m / 150.0 * track.size.x / 2
			draw_line(Vector2(mx, track.position.y - 2), Vector2(mx, track.end.y + 2), S.LINE, 1.0)
		draw_line(Vector2(cx, track.position.y - 4), Vector2(cx, track.end.y + 4), S.MUTED, 1.5)
		var txt := "%+d%%" % roundi(pct) if live else "--"
		draw_string(font, Vector2(size.x - vw, size.y / 2 + 6), txt, HORIZONTAL_ALIGNMENT_RIGHT, vw, 14, S.TEXT if live else S.MUTED)


	func set_us(v : int) -> void:
		if v != us || !live:
			us = v
			pct = (v - 1500) / 5.0
			live = true
			queue_redraw()


	func clear() -> void:
		live = false
		queue_redraw()


# Response curves over a dashed straight line: stick left to right, output bottom to top, both -1..1
class CurveView extends Control:
	var curves : Array = [] # [[colour, points], ...]


	func _init() -> void:
		custom_minimum_size = Vector2(0, 200)
		mouse_filter = Control.MOUSE_FILTER_PASS
		size_flags_horizontal = Control.SIZE_EXPAND_FILL


	func _draw() -> void:
		# square, centred in whatever width the row gives us
		var box := Rect2((size.x - size.y) / 2, 0, size.y, size.y)
		draw_style_box(S.box(S.CARD2, 12), box)
		var plot := box.grow(-12)
		var c := plot.get_center()
		draw_line(Vector2(plot.position.x, c.y), Vector2(plot.end.x, c.y), S.LINE, 1.0)
		draw_line(Vector2(c.x, plot.position.y), Vector2(c.x, plot.end.y), S.LINE, 1.0)
		draw_dashed_line(Vector2(plot.position.x, plot.end.y), Vector2(plot.end.x, plot.position.y), S.LINE, 1.0, 6.0)
		for cv in curves:
			var pts := PackedVector2Array()
			for p in cv[1]:
				pts.append(c + Vector2(p.x, -clampf(p.y, -1, 1)) * plot.size / 2)
			draw_polyline(pts, cv[0], 2.5, true)


	func set_curves(c : Array) -> void:
		curves = c
		queue_redraw()


# iOS-style on/off switch, emits toggled(on) only on user taps
class Switch extends Control:
	signal toggled(on : bool)

	var on := false


	func _init(v := false) -> void:
		on = v
		custom_minimum_size = Vector2(58, 34)
		mouse_filter = Control.MOUSE_FILTER_STOP
		focus_mode = Control.FOCUS_NONE


	func _draw() -> void:
		var h := 30.0
		var w := 54.0
		var r := Rect2(size.x - w, (size.y - h) / 2, w, h)
		draw_style_box(S.box(S.ACCENT if on else S.LINE, int(h / 2)), r)
		var kx := r.end.x - h / 2 if on else r.position.x + h / 2
		draw_circle(Vector2(kx, r.get_center().y), h / 2 - 4, Color.WHITE)


	func _gui_input(e : InputEvent) -> void:
		var released : bool = e is InputEventMouseButton && e.button_index == MOUSE_BUTTON_LEFT && !e.pressed
		if !released || !Rect2(Vector2.ZERO, size).has_point(e.position):
			return
		on = !on
		queue_redraw()
		toggled.emit(on)
		accept_event()


	func set_on(v : bool) -> void:
		if v != on:
			on = v
			queue_redraw()
