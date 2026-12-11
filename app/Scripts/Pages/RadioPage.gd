# Radio page: stick calibration, power, RF tuning and the hop sync test.
extends ScrollContainer

const S := preload("res://Scripts/UI/Style.gd")

var raw_lbls : Array = []
var cal_lbl : Label
var cal_btn : Button
var cal_range_lbls : Array = []
var ble_step : Dictionary
var range_sw : Control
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
	var v := Tools.page(self)
	var c := Tools.card(v, "Stick calibration")
	for i in 4:
		var h := Tools.hbox(12)
		h.custom_minimum_size.y = 34
		h.add_child(Tools.lbl(Globals.AXES[i], "", true))
		var limits := Tools.lbl("", "Muted") # calibrated min · centre · max
		var now := Tools.lbl("--")
		now.horizontal_alignment = HORIZONTAL_ALIGNMENT_RIGHT
		now.custom_minimum_size.x = 76
		h.add_child(limits)
		h.add_child(now)
		c.add_child(h)
		cal_range_lbls.append(limits)
		raw_lbls.append(now)
	cal_lbl = Tools.wrap_lbl("Move every stick to all of its ends, let them centre, then tap Finish.", "")
	cal_lbl.add_theme_color_override("font_color", S.WARN)
	cal_lbl.visible = false
	c.add_child(cal_lbl)
	cal_btn = Tools.btn("Calibrate sticks", func(): Tools.send({"cmd": "cal_stop" if Globals.last_st.get("cal", false) else "cal_start"}))
	c.add_child(cal_btn)

	c = Tools.card(v, "Power")
	range_sw = Tools.switch(c, "Range check", false, func(on): Tools.send({"cmd": "range", "on": on}),
		"low radio power: walk ~30 m away, controls must still respond")
	ble_step = Tools.step(c, "Bluetooth power", -12, -12, 9, 3, " dBm", func(x):
		if Globals.radio.is_empty(): return
		Globals.radio["ble_dbm"] = int(x)
		# Only this field, the cached radio may be older than what the transmitter has
		Tools.send({"cmd": "set_radio", "radio": {"ble_dbm": int(x)}}), "low keeps it away from the control link")

	c = Tools.section(v, "RF tuning", "A7105")
	c.add_child(Tools.wrap_lbl("Applies live on the transmitter without restarting. Use Save to keep across reboots."))
	rf_pa_opt = Tools.option(c, "PA switch mode", [["0 · Cross 33/31", 0], ["1 · Normal 31/33", 1], ["2 · Stock 01/3C", 2]], 0,
		func(x): Tools.send({"cmd": "rf", "pa_mode": x}))
	rf_pwr_step = Tools.step(c, "TX power (0x28)", 31, 0, 31, 1, "", func(x):
		Tools.send({"cmd": "rf", "power": int(x)}), "31 = max (+1 dBm), 4 = low, 0 = min (-23 dBm)")
	rf_lo_step = Tools.step(c, "LO freq offset", 0, -300, 300, 10, "", func(x):
		Tools.send({"cmd": "rf", "freq_offset": int(x)}), "crystal trim (~1 kHz/step, Multiprotocol)")
	rf_vco_sw = Tools.switch(c, "Per-hop VCO cal", true, func(on):
		Tools.send({"cmd": "rf", "vco_per_hop": on}), "off = fixed 0x0A (Multiprotocol/OpenI6X)")
	rf_cfg_sw = Tools.switch(c, "Send 0xAA settings", true, func(on):
		Tools.send({"cmd": "rf", "send_settings": on}), "sends PWM servo refresh rate every ~5 s")
	rf_hz_step = Tools.step(c, "Servo refresh", 50, 50, 400, 10, " Hz", func(x):
		Tools.send({"cmd": "rf", "servo_hz": int(x)}), "50 Hz for standard analog servos")
	rf_lbl = Tools.note(c)
	rf_vco_lbl = Tools.note(c)
	var rf_save := Tools.btn("Save RF", func():
		if Tools.send({"cmd": "rf", "save": true}):
			Tools.toast("RF settings saved", S.OK), "Accent")
	Tools.btn_row(c, [Tools.btn("Read VCO", func(): Tools.send({"cmd": "rf"})), rf_save])

	c = Tools.section(v, "Hop sync test")
	c.add_child(Tools.wrap_lbl("Changes apply instantly on the transmitter (not saved, reset on restart). Step through the offset and watch the servos; Save keeps the best one in this model."))
	hop_step = Tools.step(c, "Hop offset", 0, 0, 15, 1, "", func(x): Tools.send({"cmd": "hop", "offset": int(x)}),
		"receiver's index of our first hop channel")
	hop_sw = Tools.switch(c, "Multiprotocol hop flag", false, func(on): Tools.send({"cmd": "hop", "flag": on}),
		"payload[36] |= 0x80/0x90 (stock FS-i4: off)")
	hop_lbl = Tools.note(c)
	c.add_child(Tools.btn("Save offset to model", func():
		if Globals.model.is_empty():
			Tools.toast("Model not loaded yet", S.WARN)
			return
		var off := int(hop_step.v)
		Tools.confirm("Save hop offset %d?" % off, "Stores it in Model %d's binding. The radio restarts briefly." % (Globals.model_idx + 1), "Save", func():
			var m : Dictionary = Link._intify(JSON.parse_string(Globals.model_saved))
			m["binding"]["hop_offset"] = off
			if Tools.send_model(m):
				Globals.model["binding"] = m["binding"].duplicate(true) # only the binding, unsaved edits stay
				Tools.toast("Saving hop offset %d..." % off))))


# Updates from Main


func update_radio() -> void:
	ble_step.set.call(float(Globals.radio.get("ble_dbm", -12)))
	rf_pa_opt.select(clampi(int(Globals.radio.get("rf_pa_mode", 0)), 0, 2))
	rf_pwr_step.set.call(float(Globals.radio.get("rf_power", 31)))
	rf_lo_step.set.call(float(Globals.radio.get("rf_freq_offset", 0)))
	rf_vco_sw.set_on(Globals.radio.get("rf_vco_per_hop", true))
	rf_cfg_sw.set_on(Globals.model.get("send_settings", true))
	rf_hz_step.set.call(float(Globals.model.get("servo_hz", 50)))
	var cal : Array = Globals.radio.get("cal", [])
	for i in min(4, cal.size()):
		cal_range_lbls[i].text = "%d · %d · %d" % [cal[i].get("min", 0), cal[i].get("center", 0), cal[i].get("max", 0)]


func show_live(st : Dictionary, first : bool) -> void:
	var hp : Dictionary = st.get("hop", {})
	if !hp.is_empty():
		Tools.say(hop_lbl, "Transmitter now: offset %d, flag %s" % [int(hp.get("offset", 0)), "on" if hp.get("flag", false) else "off"])
		if first:
			hop_step.set.call(float(hp.get("offset", 0)))
			hop_sw.set_on(hp.get("flag", false))
	var rf : Dictionary = st.get("rf", {})
	if !rf.is_empty():
		Tools.say(rf_lbl, "Active: pwr %d · pa %d · lo %+d · vco %s · %d Hz (%d cfg pkts)" % [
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
