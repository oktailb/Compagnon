import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

const SHELL_DBUS_IFACE = `
<node>
  <interface name="org.gnome.Companion.Shell">
    <method name="GetOpenWindows">
      <arg type="s" direction="out" name="windows_json"/>
    </method>
    <method name="GetActiveWindow">
      <arg type="s" direction="out" name="window_json"/>
    </method>
    <method name="GetWorkspaces">
      <arg type="s" direction="out" name="workspaces_json"/>
    </method>
    <method name="SetStatus">
      <arg type="s" direction="in" name="status"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
    <method name="SetBlacklist">
      <arg type="as" direction="in" name="apps"/>
      <arg type="b" direction="out" name="ok"/>
    </method>
  </interface>
</node>
`;

const DBUS_NAME = 'org.gnome.Companion.Shell';
const DBUS_PATH = '/org/gnome/Companion/Shell';

const DEFAULT_BLACKLIST = [
    'keepassxc',
    'bitwarden',
    '1password',
    'seahorse',
    'org.gnome.seahorse',
    'gcr-prompter',
    'polkit-gnome-authentication-agent',
    'enpass',
];

export default class GnomeCompanionExtension extends Extension {
    enable() {
        this._blacklist = [...DEFAULT_BLACKLIST];
        this._status = 'idle';
        this._dbusExport = null;
        this._nameOwnerId = 0;

        this._buildTopBarIndicator();
        this._exportDbus();
    }

    disable() {
        if (this._dbusExport) {
            this._dbusExport.unexport();
            this._dbusExport = null;
        }
        if (this._nameOwnerId) {
            Gio.DBus.session.unown_name(this._nameOwnerId);
            this._nameOwnerId = 0;
        }
        if (this._indicator) {
            this._indicator.destroy();
            this._indicator = null;
        }
        this._icon = null;
        this._statusItem = null;
        this._windowsSummaryItem = null;
        this._blacklist = null;
    }

    _buildTopBarIndicator() {
        this._indicator = new PanelMenu.Button(0.0, 'GNOME Companion', false);

        this._icon = new St.Icon({
            icon_name: 'starred-symbolic',
            style_class: 'system-status-icon',
        });
        this._indicator.add_child(this._icon);

        const openItem = new PopupMenu.PopupMenuItem('Ouvrir GNOME Companion');
        openItem.connect('activate', () => this._launchChatUi());
        this._indicator.menu.addMenuItem(openItem);

        this._indicator.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._statusItem = new PopupMenu.PopupMenuItem('Statut : Prêt (L0/L1)', {
            reactive: false,
        });
        this._indicator.menu.addMenuItem(this._statusItem);

        this._windowsSummaryItem = new PopupMenu.PopupMenuItem('Fenêtres : —', {
            reactive: false,
        });
        this._indicator.menu.addMenuItem(this._windowsSummaryItem);

        this._indicator.menu.connect('open-state-changed', (_menu, isOpen) => {
            if (isOpen)
                this._refreshMenuSummary();
        });

        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    _launchChatUi() {
        const candidates = [
            'gnome-companion-ui',
            GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'gnome-companion-ui']),
        ];
        for (const cmd of candidates) {
            try {
                Gio.Subprocess.new([cmd], Gio.SubprocessFlags.NONE);
                return;
            } catch (_e) {
                // try next candidate
            }
        }
        Main.notify(
            'GNOME Companion',
            'Impossible de lancer gnome-companion-ui (vérifiez votre installation dans ~/.local/bin).'
        );
    }

    _refreshMenuSummary() {
        const {windows, redacted} = this._collectWindows();
        if (this._windowsSummaryItem) {
            this._windowsSummaryItem.label.text =
                `Fenêtres visibles : ${windows.length} (${redacted} masquée(s))`;
        }
    }

    _exportDbus() {
        const impl = {
            GetOpenWindows: () => {
                const {windows} = this._collectWindows();
                return JSON.stringify(windows);
            },
            GetActiveWindow: () => {
                const win = global.display.focus_window;
                if (!win)
                    return JSON.stringify(null);
                if (this._isBlacklisted(win))
                    return JSON.stringify({redacted: true, reason: 'blacklisted'});
                return JSON.stringify(this._serializeWindow(win, true));
            },
            GetWorkspaces: () => {
                const wm = global.workspace_manager;
                const activeIndex = wm.get_active_workspace_index();
                const count = wm.get_n_workspaces();
                return JSON.stringify({
                    active_index: activeIndex,
                    count,
                });
            },
            SetStatus: status => {
                this._applyStatus(status);
                return true;
            },
            SetBlacklist: apps => {
                if (Array.isArray(apps))
                    this._blacklist = apps.map(a => String(a).toLowerCase());
                return true;
            },
        };

        this._dbusExport = Gio.DBusExportedObject.wrapJSObject(SHELL_DBUS_IFACE, impl);
        this._dbusExport.export(Gio.DBus.session, DBUS_PATH);
        this._nameOwnerId = Gio.DBus.session.own_name(
            DBUS_NAME,
            Gio.BusNameOwnerFlags.REPLACE,
            null,
            null
        );
    }

    _applyStatus(status) {
        this._status = status || 'idle';
        if (!this._icon || !this._statusItem)
            return;

        switch (this._status) {
            case 'thinking':
                this._icon.icon_name = 'content-loading-symbolic';
                this._statusItem.label.text = 'Statut : Réflexion / Inspection...';
                break;
            case 'acting':
                this._icon.icon_name = 'media-playback-start-symbolic';
                this._statusItem.label.text = 'Statut : Action en cours';
                break;
            case 'disconnected':
                this._icon.icon_name = 'network-offline-symbolic';
                this._statusItem.label.text = 'Statut : Daemon déconnecté';
                break;
            default:
                this._icon.icon_name = 'starred-symbolic';
                this._statusItem.label.text = 'Statut : Prêt (L0/L1)';
                break;
        }
    }

    _isBlacklisted(win) {
        if (!win)
            return false;
        const wmClass = (win.get_wm_class() || '').toLowerCase();
        const appId = (win.get_gtk_application_id() || '').toLowerCase();
        const title = (win.get_title() || '').toLowerCase();
        return this._blacklist.some(
            term => term && (wmClass.includes(term) || appId.includes(term) || title.includes(term))
        );
    }

    _serializeWindow(win, isFocused) {
        const rect = win.get_frame_rect();
        const ws = win.get_workspace();
        let monitorScale = 1.0;
        try {
            const mon = win.get_monitor();
            if (typeof global.display.get_monitor_scale === 'function')
                monitorScale = global.display.get_monitor_scale(mon);
        } catch (_e) {
            monitorScale = 1.0;
        }

        return {
            id: win.get_id(),
            title: win.get_title() || '',
            wm_class: win.get_wm_class() || '',
            app_id: win.get_gtk_application_id() || '',
            workspace: ws ? ws.index() : -1,
            focused: Boolean(isFocused),
            minimized: Boolean(win.minimized),
            monitor_scale: monitorScale,
            rect: {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
        };
    }

    _collectWindows() {
        const focused = global.display.focus_window;
        const actors = global.get_window_actors();
        const windows = [];
        let redacted = 0;

        for (const actor of actors) {
            const win = actor.meta_window;
            if (!win)
                continue;
            const wtype = win.get_window_type();
            if (wtype !== Meta.WindowType.NORMAL && wtype !== Meta.WindowType.DIALOG)
                continue;
            if (this._isBlacklisted(win)) {
                redacted += 1;
                continue;
            }
            windows.push(this._serializeWindow(win, win === focused));
        }

        return {windows, redacted};
    }
}
