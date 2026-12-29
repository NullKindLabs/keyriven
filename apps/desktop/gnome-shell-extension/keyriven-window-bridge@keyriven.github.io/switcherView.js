// Native GNOME Shell St/Clutter switcher popup rendering live Clutter.Clone
// window previews for every individual window across all monitors & workspaces.
// Keeps one stable modal root actor for the entire session and rebuilds only
// the inner cards container when candidates change or close.

import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export class SwitcherView {
    constructor(config, callbacks) {
        this._config = config || {};
        this._callbacks = callbacks || {};
        this._container = null;
        this._contentSlot = null;
        this._scrollView = null;
        this._cards = [];
        this._clones = [];
        this._actorDestroySignals = [];
        this._columns = 4;
        this._layout = this._config.layout || 'grid';
    }

    get columnCount() {
        return this._columns;
    }

    get actor() {
        return this._container;
    }

    ensureRoot() {
        if (this._container)
            return this._container;

        const layout = this._config.layout || 'grid';
        this._layout = layout;
        this._container = new St.BoxLayout({
            style_class: `keyriven-switcher-popup keyriven-layout-${layout}`,
            vertical: true,
            reactive: true,
            can_focus: true,
        });

        this._contentSlot = new St.Bin({
            style_class: 'keyriven-switcher-slot',
            x_expand: true,
            y_expand: true,
        });
        this._container.add_child(this._contentSlot);

        const hint = new St.Label({
            style_class: 'keyriven-switcher-hint',
            text: 'Release modifier to switch · Arrows navigate · W close · M minimize · Esc cancel',
        });
        this._container.add_child(hint);

        Main.uiGroup.add_child(this._container);
        return this._container;
    }

    build(items, selectedIndex) {
        this.ensureRoot();
        this._clearContent();

        const monitor = Main.layoutManager.currentMonitor || Main.layoutManager.primaryMonitor;
        const maxWidth = monitor ? Math.round(monitor.width * 0.86) : 1100;
        const maxHeight = monitor ? Math.round(monitor.height * 0.78) : 680;
        const layout = this._config.layout || 'grid';
        this._layout = layout;
        const showPreviews = this._config.showPreviews !== false;
        const showDisplayBadges = this._config.showDisplayBadges !== false;
        const monitorCount = (Main.layoutManager.monitors || []).length;
        const tracker = Shell.WindowTracker.get_default();

        const cardWidth = layout === 'list' ? 520 : 210;
        const idealCols = layout === 'list'
            ? 1
            : layout === 'strip'
                ? Math.max(1, items.length)
                : Math.min(items.length, Math.max(1, Math.min(6, Math.floor((maxWidth - 48) / (cardWidth + 12)))));
        this._columns = Math.max(1, idealCols);

        this._scrollView = new St.ScrollView({
            style_class: 'keyriven-switcher-scroll',
            hscrollbar_policy: layout === 'strip' ? St.PolicyType.AUTOMATIC : St.PolicyType.NEVER,
            vscrollbar_policy: layout === 'strip' ? St.PolicyType.NEVER : St.PolicyType.AUTOMATIC,
            overlay_scrollbars: true,
            style: `max-width: ${maxWidth}px; max-height: ${maxHeight}px;`,
        });

        const gridBox = new St.BoxLayout({
            style_class: 'keyriven-switcher-rows',
            vertical: layout !== 'strip',
        });

        const rowBuckets = [];
        if (layout === 'strip') {
            rowBuckets.push(items.map((item, idx) => ({item, idx})));
        } else {
            for (let i = 0; i < items.length; i += this._columns) {
                const slice = items.slice(i, i + this._columns).map((item, offset) => ({item, idx: i + offset}));
                rowBuckets.push(slice);
            }
        }

        for (const bucket of rowBuckets) {
            const row = new St.BoxLayout({
                style_class: 'keyriven-switcher-row',
                vertical: false,
            });
            for (const {item, idx} of bucket) {
                const card = this._createCard(
                    item,
                    idx,
                    idx === selectedIndex,
                    layout,
                    showPreviews,
                    showDisplayBadges && monitorCount > 1,
                    tracker,
                );
                row.add_child(card);
                this._cards.push(card);
            }
            gridBox.add_child(row);
        }

        if (typeof this._scrollView.set_child === 'function')
            this._scrollView.set_child(gridBox);
        else if (typeof this._scrollView.add_child === 'function')
            this._scrollView.add_child(gridBox);
        else if (typeof this._scrollView.add_actor === 'function')
            this._scrollView.add_actor(gridBox);
        this._contentSlot.set_child(this._scrollView);

        this._centerOnMonitor(monitor);
        this._ensureSelectedVisible(selectedIndex);
        return this._container;
    }

    _makeFallbackIcon(app, layout) {
        if (app)
            return app.create_icon_texture(layout === 'list' ? 28 : 48);
        return new St.Icon({
            icon_name: 'application-x-executable',
            icon_size: layout === 'list' ? 24 : 40,
        });
    }

    _createCard(entry, index, selected, layout, showPreviews, showDisplayBadge, tracker) {
        const metaWin = entry.metaWindow;
        const app = metaWin ? tracker.get_window_app(metaWin) : null;

        const card = new St.Button({
            style_class: selected
                ? 'keyriven-switcher-card keyriven-switcher-card-selected'
                : 'keyriven-switcher-card',
            reactive: true,
            can_focus: true,
            track_hover: true,
        });
        card.connect('clicked', () => {
            if (this._callbacks.onActivate)
                this._callbacks.onActivate(index);
        });

        const inner = new St.BoxLayout({
            vertical: layout !== 'list',
            style_class: 'keyriven-switcher-card-inner',
        });

        const previewBox = new St.Bin({
            style_class: 'keyriven-switcher-preview',
        });

        const rect = metaWin ? metaWin.get_frame_rect() : {width: 0, height: 0};
        const hasSize = rect && rect.width > 0 && rect.height > 0;
        const actorAlive = entry.actor && !entry.actor.is_finalized?.() && hasSize;
        if (showPreviews && actorAlive) {
            const clone = new Clutter.Clone({
                source: entry.actor,
                reactive: false,
            });
            const boxW = layout === 'list' ? 56 : 188;
            const boxH = layout === 'list' ? 36 : 112;
            const scale = Math.min(boxW / rect.width, boxH / rect.height);
            clone.set_size(
                Math.max(1, Math.round(rect.width * scale)),
                Math.max(1, Math.round(rect.height * scale)),
            );
            const sigId = entry.actor.connect('destroy', () => {
                try {
                    clone.set_source(null);
                    previewBox.set_child(this._makeFallbackIcon(app, layout));
                } catch (_e) {
                    // ignore already-destroyed preview container
                }
            });
            this._actorDestroySignals.push({obj: entry.actor, id: sigId});
            this._clones.push(clone);
            previewBox.set_child(clone);
        } else {
            previewBox.set_child(this._makeFallbackIcon(app, layout));
        }
        inner.add_child(previewBox);

        const metaCol = new St.BoxLayout({
            vertical: true,
            style_class: 'keyriven-switcher-meta',
        });

        const titleRow = new St.BoxLayout({vertical: false, style_class: 'keyriven-switcher-title-row'});
        if (app) {
            const badgeIcon = app.create_icon_texture(16);
            titleRow.add_child(badgeIcon);
        }
        const titleLabel = new St.Label({
            style_class: 'keyriven-switcher-title',
            text: entry.title || entry.appName || 'Untitled window',
        });
        titleRow.add_child(titleLabel);
        metaCol.add_child(titleRow);

        const parts = [];
        if (entry.appName)
            parts.push(entry.appName);
        if (showDisplayBadge && entry.displayName)
            parts.push(entry.displayName);
        if (entry.onAllWorkspaces)
            parts.push('All WS');
        else if (entry.workspaceLabel)
            parts.push(entry.workspaceLabel);
        if (entry.minimized)
            parts.push('Min');
        if (entry.fullscreen)
            parts.push('Full');

        const subLabel = new St.Label({
            style_class: 'keyriven-switcher-subtitle',
            text: parts.join(' · '),
        });
        metaCol.add_child(subLabel);

        inner.add_child(metaCol);
        card.set_child(inner);
        return card;
    }

    updateSelection(selectedIndex) {
        this._cards.forEach((card, idx) => {
            if (idx === selectedIndex)
                card.add_style_class_name('keyriven-switcher-card-selected');
            else
                card.remove_style_class_name('keyriven-switcher-card-selected');
        });
        this._ensureSelectedVisible(selectedIndex);
    }

    _ensureSelectedVisible(selectedIndex) {
        const card = this._cards[selectedIndex];
        const scrollView = this._scrollView;
        if (!card || !scrollView)
            return;

        const scrollNow = () => {
            try {
                if (!this._scrollView || !card.mapped)
                    return;
                const isStrip = this._layout === 'strip';
                const adj = isStrip
                    ? (scrollView.get_hadjustment?.() ?? scrollView.hadjustment ?? scrollView.get_hscroll_bar?.()?.get_adjustment?.())
                    : (scrollView.get_vadjustment?.() ?? scrollView.vadjustment ?? scrollView.get_vscroll_bar?.()?.get_adjustment?.());
                if (!adj)
                    return;

                const contentRoot = scrollView.get_child?.() ?? null;
                let start = 0;
                let end = 0;
                if (contentRoot && typeof card.get_allocation_box === 'function') {
                    const cardBox = card.get_allocation_box();
                    let offsetX = cardBox.x1;
                    let offsetY = cardBox.y1;
                    let cursor = card.get_parent?.();
                    while (cursor && cursor !== contentRoot) {
                        const parentBox = cursor.get_allocation_box?.();
                        if (parentBox) {
                            offsetX += parentBox.x1;
                            offsetY += parentBox.y1;
                        }
                        cursor = cursor.get_parent?.();
                    }
                    const cardW = cardBox.x2 - cardBox.x1;
                    const cardH = cardBox.y2 - cardBox.y1;
                    start = isStrip ? offsetX : offsetY;
                    end = isStrip ? (offsetX + cardW) : (offsetY + cardH);
                } else {
                    const box = card.get_allocation_box();
                    start = isStrip ? box.x1 : box.y1;
                    end = isStrip ? box.x2 : box.y2;
                }

                const page = adj.page_size;
                const current = adj.value;
                const pad = 12;

                if (start - pad < current)
                    adj.set_value(Math.max(adj.lower, start - pad));
                else if (end + pad > current + page)
                    adj.set_value(Math.min(Math.max(adj.lower, adj.upper - page), end + pad - page));
            } catch (_e) {
                // Ignore if actor was destroyed before adjustment updated.
            }
        };

        scrollNow();
        GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
            scrollNow();
            return GLib.SOURCE_REMOVE;
        });
    }

    _centerOnMonitor(monitor) {
        if (!this._container || !monitor)
            return;
        const [, natW] = this._container.get_preferred_width(-1);
        const [, natH] = this._container.get_preferred_height(-1);
        const x = Math.round(monitor.x + (monitor.width - natW) / 2);
        const y = Math.round(monitor.y + (monitor.height - natH) / 2);
        this._container.set_position(x, y);
    }

    _clearContent() {
        for (const sig of this._actorDestroySignals) {
            try {
                sig.obj.disconnect(sig.id);
            } catch (_e) {
                // ignore already-destroyed actors
            }
        }
        this._actorDestroySignals = [];
        for (const clone of this._clones) {
            try {
                clone.set_source(null);
                clone.destroy();
            } catch (_e) {
                // ignore teardown errors
            }
        }
        this._clones = [];
        this._cards = [];
        if (this._contentSlot) {
            const child = this._contentSlot.get_child();
            if (child) {
                this._contentSlot.set_child(null);
                try {
                    child.destroy();
                } catch (_e) {
                    // ignore
                }
            }
        }
        this._scrollView = null;
    }

    destroy() {
        this._clearContent();
        this._contentSlot = null;
        if (this._container) {
            try {
                this._container.destroy();
            } catch (_e) {
                // ignore teardown errors
            }
            this._container = null;
        }
    }
}
