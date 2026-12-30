-- Hyprland 0.55+ Lua bindings for Swar
-- Copy these lines into your Hyprland Lua config. Pick keys free on your setup.
hl.bind("SUPER + ALT + D", hl.dsp.exec_cmd("swar toggle"))
hl.bind("SUPER + SHIFT + D", hl.dsp.exec_cmd("swar cancel"))

-- Optional push-to-talk
hl.bind("SUPER + ALT + B", hl.dsp.exec_cmd("swar start"))
hl.bind("SUPER + ALT + B", hl.dsp.exec_cmd("swar stop"), { release = true })
