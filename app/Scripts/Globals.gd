# The `Globals` autoload: state more than one script reads (link, model, radio, last status).
extends Node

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

var online := false
var hello : Dictionary = {}
var model : Dictionary = {}
var model_saved := "" # JSON of the model as the transmitter has it, to detect edits
var model_sent := "" # JSON of the last set_model, becomes model_saved once it is confirmed
var model_reload := false # the next model reply may replace unsaved edits (Reload, model switch)
var model_idx := 0
var model_names : Array = []
var radio : Dictionary = {}
var last_st : Dictionary = {}
var demo := false
