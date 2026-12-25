// Keeps Stickle notes on top and puts them back where they were.
//
// On Wayland an app can do neither itself, so Stickle asks over D-Bus. It names
// a note by the object path that GTK gives to each application window, which the
// shell knows too.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const APP_ID = 'io.github.tnycl.Stickle';
const BUS_NAME = 'io.github.tnycl.Stickle.Shell';
const PATH = '/io/github/tnycl/Stickle/Shell';
const INTERFACE = `
<node>
  <interface name="${BUS_NAME}">
    <method name="SetAbove">
      <arg name="window" type="o" direction="in"/>
      <arg name="above" type="b" direction="in"/>
    </method>
    <!-- Where to open a window. Has no effect on one that is open already. -->
    <method name="SetPlace">
      <arg name="window" type="o" direction="in"/>
      <arg name="x" type="i" direction="in"/>
      <arg name="y" type="i" direction="in"/>
      <arg name="width" type="i" direction="in"/>
      <arg name="height" type="i" direction="in"/>
    </method>
    <!-- These go to the app that owns the window, not to everyone. -->
    <signal name="AboveChanged">
      <arg name="window" type="o"/>
      <arg name="above" type="b"/>
    </signal>
    <signal name="Moved">
      <arg name="window" type="o"/>
      <arg name="x" type="i"/>
      <arg name="y" type="i"/>
    </signal>
  </interface>
</node>`;

// Tiling moves a window a little after the person lets go of it.
const SETTLE_MS = 400;
const GAP = 12;
const STEP = 46;

export default class StickleExtension extends Extension {
    enable() {
        // What the app asked for, by note. A request can come before its window.
        this._notes = new Map();
        this._settling = new Set();

        global.display.connectObject(
            'window-created', (_display, window) => this._watch(window),
            'grab-op-end', (_display, window) => this._reportPlace(window),
            this);
        for (const actor of global.get_window_actors())
            this._watch(actor.meta_window);

        this._service = Gio.DBusExportedObject.wrapJSObject(INTERFACE, this);
        this._service.export(Gio.DBus.session, PATH);
        // The app takes this name as the sign that pinning works.
        this._nameId = Gio.DBus.session.own_name(
            BUS_NAME, Gio.BusNameOwnerFlags.NONE, null, null);
    }

    // Also runs when the screen locks. The app sends its pins again when the
    // name comes back.
    disable() {
        Gio.DBus.session.unown_name(this._nameId);
        this._service.unexport();
        this._service = null;

        for (const id of this._settling)
            GLib.Source.remove(id);
        this._settling = null;

        global.display.disconnectObject(this);
        for (const actor of global.get_window_actors()) {
            const window = actor.meta_window;
            window.disconnectObject(this);
            if (this._noteOf(window)?.above)
                window.unmake_above();
        }
        this._notes = null;
    }

    SetAboveAsync([path, above], invocation) {
        const key = keyFor(invocation.get_sender(), path);
        this._notes.set(key, {...this._notes.get(key), above});
        const window = findWindow(key);
        if (window)
            setAbove(window, above);
        invocation.return_value(null);
    }

    SetPlaceAsync([path, x, y, width, height], invocation) {
        const key = keyFor(invocation.get_sender(), path);
        this._notes.set(key, {...this._notes.get(key), place: {x, y, width, height}});
        invocation.return_value(null);
    }

    _watch(window) {
        window.connectObject(
            'configure', (_window, config) => this._configure(window, config),
            'notify::above', () => this._reportAbove(window),
            'unmanaged', () => window.disconnectObject(this),
            'unmanaging', () => this._notes.delete(keyOf(window)),
            this);
    }

    // The first configure comes before the window is on the screen, so the note
    // does not jump.
    _configure(window, config) {
        if (!config.get_is_initial())
            return;
        const note = this._noteOf(window);
        // The shell gives no focus to a window that opens behind one on top, and
        // typing would go on in the old note.
        if (note && keyOf(global.display.focus_window)) {
            window.connectObject('shown', () => {
                if (!note.place)
                    this._moveOffPinned(window);
                window.activate(global.get_current_time());
            }, this);
        }
        if (note?.place)
            config.set_position(...fitOnScreen(note.place));
        if (note?.above)
            setAbove(window, true);
    }

    _moveOffPinned(window) {
        const frame = window.get_frame_rect();
        const others = global.get_window_actors()
            .map(actor => actor.meta_window)
            .filter(other => other !== window && this._noteOf(other) &&
                other.get_workspace() === window.get_workspace());
        const pinned = others.find(other =>
            this._noteOf(other).above && other.get_frame_rect().overlap(frame));
        if (!pinned)
            return;

        let [x, y] = beside(pinned, frame);
        // Leaves the top of the notes that are there already in sight.
        const taken = others.map(other => other.get_frame_rect());
        for (let i = 0; i < others.length; i++) {
            if (taken.some(rect => rect.x === x && rect.y === y))
                [x, y] = fitOnScreen({x: x + STEP, y: y + STEP, width: frame.width, height: frame.height});
        }
        window.move_frame(false, x, y);
        this._reportPlace(window);
    }

    _reportAbove(window) {
        const note = this._noteOf(window);
        const above = window.is_above();
        if (!note || note.above === above)
            return;
        note.above = above;
        this._tellApp(window, 'AboveChanged', '(ob)', above);
    }

    _reportPlace(window) {
        if (!this._noteOf(window))
            return;
        const id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, SETTLE_MS, () => {
            this._settling.delete(id);
            // It may have closed in the meantime.
            if (this._noteOf(window) && !window.is_maximized()) {
                const {x, y} = window.get_frame_rect();
                this._tellApp(window, 'Moved', '(oii)', x, y);
            }
            return GLib.SOURCE_REMOVE;
        });
        this._settling.add(id);
    }

    _tellApp(window, signal, type, ...values) {
        const path = window.get_gtk_window_object_path();
        Gio.DBus.session.emit_signal(
            window.get_gtk_unique_bus_name(), PATH, BUS_NAME, signal,
            new GLib.Variant(type, [path, ...values]));
    }

    _noteOf(window) {
        return window && this._notes.get(keyOf(window));
    }
}

function keyFor(busName, path) {
    return `${busName} ${path}`;
}

// Null for every window that is not Stickle's.
function keyOf(window) {
    if (window?.get_gtk_application_id() !== APP_ID)
        return null;
    return keyFor(window.get_gtk_unique_bus_name(), window.get_gtk_window_object_path());
}

function findWindow(key) {
    const windows = global.get_window_actors().map(actor => actor.meta_window);
    return windows.find(window => keyOf(window) === key);
}

function setAbove(window, above) {
    if (above)
        window.make_above();
    else
        window.unmake_above();
}

// Right of the window, or left of it when there is more room.
function beside(window, {width, height}) {
    const frame = window.get_frame_rect();
    const area = window.get_work_area_current_monitor();
    const right = frame.x + frame.width + GAP;
    const left = frame.x - GAP - width;
    const roomRight = area.x + area.width - right;
    const x = roomRight >= width || roomRight >= frame.x - area.x ? right : left;
    return fitOnScreen({x, y: frame.y, width, height});
}

// A monitor may be gone since the note was last open.
function fitOnScreen({x, y, width, height}) {
    const monitors = global.display.get_n_monitors();
    const areas = Array.from({length: monitors}, (_, index) =>
        global.workspace_manager.get_active_workspace().get_work_area_for_monitor(index));
    const overlap = area =>
        Math.max(0, Math.min(x + width, area.x + area.width) - Math.max(x, area.x)) *
        Math.max(0, Math.min(y + height, area.y + area.height) - Math.max(y, area.y));
    const primary = areas[global.display.get_primary_monitor()];
    const area = areas.reduce((best, next) => overlap(next) > overlap(best) ? next : best, primary);
    const within = (value, start, end) => Math.max(start, Math.min(value, end));
    return [
        within(x, area.x, area.x + area.width - width),
        within(y, area.y, area.y + area.height - height),
    ];
}
