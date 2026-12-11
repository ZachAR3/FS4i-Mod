# Colours, style boxes and the app-wide dark Theme (built in code)
extends RefCounted

const BG := Color("0e1014")
const CARD := Color("171a21")
const CARD2 := Color("222631")
const LINE := Color("323847")
const TEXT := Color("eceef3")
const MUTED := Color("8b92a3")
const ACCENT := Color("4f8cff")
const OK := Color("35c97e")
const WARN := Color("f5a524")
const BAD := Color("ff5d5d")

const FONT := 16
const SMALL := 13
const BIG := 30


static func box(col : Color, radius := 12, pad_h := 0.0, pad_v := 0.0, border := Color(0, 0, 0, 0), bw := 0) -> StyleBoxFlat:
	var s := StyleBoxFlat.new()
	s.bg_color = col
	s.set_corner_radius_all(radius)
	s.content_margin_left = pad_h
	s.content_margin_right = pad_h
	s.content_margin_top = pad_v
	s.content_margin_bottom = pad_v
	s.anti_aliasing = true
	if bw > 0:
		s.border_color = border
		s.set_border_width_all(bw)
	return s


static func build() -> Theme:
	var t := Theme.new()
	t.default_font_size = FONT

	# Buttons (also used by OptionButton through the class chain)
	var bn := box(CARD2, 12, 14, 11)
	var bp := box(ACCENT, 12, 14, 11)
	var bh := box(CARD2.lightened(0.06), 12, 14, 11)
	var bd := box(CARD2.darkened(0.2), 12, 14, 11)
	for ty in ["Button", "OptionButton", "MenuButton"]:
		t.set_stylebox("normal", ty, bn)
		t.set_stylebox("hover", ty, bh)
		t.set_stylebox("pressed", ty, bp)
		t.set_stylebox("hover_pressed", ty, bp)
		t.set_stylebox("disabled", ty, bd)
		t.set_stylebox("focus", ty, StyleBoxEmpty.new())
		t.set_color("font_color", ty, TEXT)
		t.set_color("font_hover_color", ty, TEXT)
		t.set_color("font_focus_color", ty, TEXT)
		t.set_color("font_pressed_color", ty, Color.WHITE)
		t.set_color("font_hover_pressed_color", ty, Color.WHITE)
		t.set_color("font_disabled_color", ty, MUTED.darkened(0.3))
	# Variations
	t.set_type_variation("Accent", "Button")
	t.set_stylebox("normal", "Accent", bp)
	t.set_stylebox("hover", "Accent", box(ACCENT.lightened(0.1), 12, 14, 11))
	t.set_stylebox("pressed", "Accent", box(ACCENT.darkened(0.2), 12, 14, 11))
	t.set_type_variation("Danger", "Button")
	t.set_stylebox("normal", "Danger", box(Color(BAD, 0.16), 12, 14, 11, Color(BAD, 0.5), 1))
	t.set_stylebox("hover", "Danger", box(Color(BAD, 0.24), 12, 14, 11, Color(BAD, 0.5), 1))
	t.set_stylebox("pressed", "Danger", box(BAD, 12, 14, 11))
	t.set_color("font_color", "Danger", BAD.lightened(0.2))
	t.set_type_variation("Flat", "Button")
	for state in ["normal", "hover", "pressed", "hover_pressed"]:
		t.set_stylebox(state, "Flat", StyleBoxEmpty.new())
	t.set_color("font_color", "Flat", MUTED)
	t.set_color("font_pressed_color", "Flat", ACCENT)
	t.set_color("font_hover_pressed_color", "Flat", ACCENT)
	t.set_color("font_hover_color", "Flat", MUTED)
	t.set_type_variation("Seg", "Button") # segmented control item
	t.set_stylebox("normal", "Seg", box(CARD2, 10, 6, 11))
	t.set_stylebox("hover", "Seg", box(CARD2, 10, 6, 11))
	t.set_stylebox("pressed", "Seg", box(ACCENT, 10, 6, 11))
	t.set_stylebox("hover_pressed", "Seg", box(ACCENT, 10, 6, 11))
	t.set_font_size("font_size", "Seg", 14)

	# Cards
	t.set_stylebox("panel", "PanelContainer", box(CARD, 18, 16, 14))
	t.set_stylebox("panel", "Panel", box(BG, 0))

	# Labels
	t.set_color("font_color", "Label", TEXT)
	t.set_type_variation("Muted", "Label")
	t.set_color("font_color", "Muted", MUTED)
	t.set_font_size("font_size", "Muted", SMALL)
	t.set_type_variation("Heading", "Label")
	t.set_color("font_color", "Heading", MUTED)
	t.set_font_size("font_size", "Heading", SMALL)
	t.set_type_variation("Title", "Label")
	t.set_font_size("font_size", "Title", 21)
	t.set_type_variation("Big", "Label")
	t.set_font_size("font_size", "Big", BIG)

	# Text input
	for ty in ["LineEdit", "TextEdit"]:
		t.set_stylebox("normal", ty, box(CARD2, 10, 12, 10))
		t.set_stylebox("focus", ty, box(CARD2, 10, 12, 10, ACCENT, 2))
		t.set_stylebox("read_only", ty, box(CARD2, 10, 12, 10))
		t.set_color("font_color", ty, TEXT)
		t.set_color("caret_color", ty, ACCENT)
		t.set_color("selection_color", ty, Color(ACCENT, 0.35))
	t.set_font_size("font_size", "TextEdit", 12)

	# Popup lists (OptionButton menus)
	t.set_stylebox("panel", "PopupMenu", box(CARD2, 12, 8, 8, LINE, 1))
	t.set_stylebox("hover", "PopupMenu", box(Color(ACCENT, 0.3), 8))
	t.set_constant("v_separation", "PopupMenu", 18)
	t.set_font_size("font_size", "PopupMenu", 17)
	t.set_color("font_color", "PopupMenu", TEXT)
	t.set_color("font_hover_color", "PopupMenu", Color.WHITE)

	# Scrolling: thin, unobtrusive bars
	t.set_stylebox("panel", "ScrollContainer", StyleBoxEmpty.new())
	t.set_stylebox("scroll", "VScrollBar", box(Color(0, 0, 0, 0), 2, 3))
	t.set_stylebox("grabber", "VScrollBar", box(Color(LINE, 0.8), 2))
	t.set_stylebox("grabber_highlight", "VScrollBar", box(LINE, 2))
	t.set_stylebox("grabber_pressed", "VScrollBar", box(MUTED, 2))

	# Dialogs
	t.set_stylebox("panel", "AcceptDialog", box(CARD, 18, 18, 16))
	t.set_stylebox("embedded_border", "Window", box(CARD, 18, 0, 0))
	t.set_color("title_color", "Window", TEXT)
	return t
