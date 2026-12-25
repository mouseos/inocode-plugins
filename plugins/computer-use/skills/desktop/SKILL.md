---
name: desktop
description: How to see and operate the apps on this PC (open an app, press its buttons, fill its fields, read what it shows) with the tools of plugin_computer-use_desktop. Read this before the first of those tools.
---

The tools are named `mcp__plugin_computer-use_desktop__<tool>`. If they are not in your list, load them by name with the tool search: `run_steps`, `get_window_state`, `list_windows`, `launch_app`.

1. Find the window: `list_windows` with `app`, or `launch_app`. Both give `pid` and `window_id`. Before launching by a short name, take the exact `launch_path` from `list_apps`: a short name can start another app.
2. Read the window as text: `get_window_state` with `include_screenshot: false`. For a large window add `query`, such as `"Save|Cancel"`.
3. Act with one `run_steps` call for everything you already know how to do, naming the parts as the text shows them:

   `{"pid": 1, "window_id": 2, "steps": [{"tool": "set_value", "args": {"name": "File name", "value": "a.txt"}}, {"tool": "click", "args": {"role": "Button", "name": "Save"}}], "observe": {}}`

   It stops at the first step that fails. `observe: {}` returns only what changed in the window, so do not read the whole window again.
4. Press buttons with `click`, not with keys. `press_key` is for shortcuts and for keys an app itself listens to.
5. Take a picture (`include_screenshot: true`) only when the text lacks what you need: an app that draws its own window lists hardly any parts, and pictures and drawings are not in the text. Then `click` with `x` and `y` of that picture.
6. An Electron app may list few parts the first time. Read it once more before you take a picture.

`delivery_mode: "foreground"` brings the window to the front and takes the keyboard and pointer from the person. Use it only after the background way was refused, and only if the person agreed.
