// The trial's own GNOME extension (linux-journey.mjs --gnome): GNOME's virtual pointer and keyboard, and what it shows, for
// org.gnome.Shell.Eval, which only answers in unsafe mode.
import Clutter from "gi://Clutter"
import GLib from "gi://GLib"
import * as Main from "resource:///org/gnome/shell/ui/main.js"

const NAMES = { ctrl: "Control_L", shift: "Shift_L", alt: "Alt_L" }
export default class {
  enable() {
    global.context.unsafe_mode = true
    Main.layoutManager.connect("startup-complete", () => Main.overview.hide())
    const seat = Clutter.get_default_backend().get_default_seat()
    const pointer = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE), keys = seat.create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE)
    const now = () => GLib.get_monotonic_time(), { PRESSED, RELEASED } = Clutter.KeyState
    const titled = (title) => global.get_window_actors().map((a) => a.meta_window).find((w) => w.title === title)
    const notes = () => Main.messageTray.getSources().flatMap((s) => s.notifications)
    globalThis.trial = {
      // One word for the answer of Eval, whatever it holds.
      json: (v) => GLib.base64_encode(new TextEncoder().encode(JSON.stringify(v ?? null))),
      focus(title) { titled(title).activate(global.get_current_time()) },
      front: () => global.display.focus_window?.title ?? "",
      move(title, x, y) {
        const w = titled(title), r = w.frame_rect_to_client_rect(w.get_frame_rect())
        pointer.notify_absolute_motion(now(), r.x + x, r.y + y)
      },
      click() { pointer.notify_button(now(), Clutter.BUTTON_PRIMARY, Clutter.ButtonState.PRESSED); pointer.notify_button(now() + 1, Clutter.BUTTON_PRIMARY, Clutter.ButtonState.RELEASED) },
      wheel(n) { for (let i = 0; i < n; i++) pointer.notify_discrete_scroll(now(), Clutter.ScrollDirection.DOWN, Clutter.ScrollSource.WHEEL) },
      type(text) { for (const c of text) { const k = Clutter.unicode_to_keysym(c.codePointAt(0)); keys.notify_keyval(now(), k, PRESSED); keys.notify_keyval(now(), k, RELEASED) } },
      key(combo) {
        const all = combo.split("+").map((k) => Clutter[`KEY_${NAMES[k] ?? k}`])
        for (const k of all) keys.notify_keyval(now(), k, PRESSED)
        for (const k of all.reverse()) keys.notify_keyval(now(), k, RELEASED)
      },
      ready: () => !Main.overview.visible,
      notices: () => notes().map((n) => ({ summary: n.title, body: n.body })),
      open_notice() { notes().find((n) => n.title === "trial-repository").activate() },
    }
  }
  disable() {}
}