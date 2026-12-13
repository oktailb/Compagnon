#!/usr/bin/env python3
"""GNOME Companion — Interface de chat native GTK4 / Libadwaita.

Communique exclusivement avec le daemon Rust local via D-Bus
(org.gnome.Companion.Daemon sur le Session Bus).
"""

from __future__ import annotations

import html
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
gi.require_version("Gdk", "4.0")

import cairo  # noqa: E402
import math  # noqa: E402
from gi.repository import Adw, Gdk, Gio, GLib, Gtk, Pango  # noqa: E402

DBUS_NAME = "org.gnome.Companion.Daemon"
DBUS_PATH = "/org/gnome/Companion/Daemon"
DBUS_IFACE = "org.gnome.Companion.Daemon"

PROVIDERS = [
    ("gemini", "Google Gemini", "gemini-2.5-flash", "https://generativelanguage.googleapis.com/v1beta"),
    ("open_ai", "OpenAI", "gpt-4o-mini", "https://api.openai.com/v1"),
    ("anthropic", "Anthropic (Claude)", "claude-3-5-sonnet-latest", "https://api.anthropic.com/v1"),
    ("ollama", "Ollama (local)", "llama3.1", "http://127.0.0.1:11434/v1"),
    ("custom_open_ai", "OpenAI-compatible (llama.cpp, OpenRouter…)", "local-model", "http://127.0.0.1:8080/v1"),
]

ACTION_RE = re.compile(r"\[action:([^|\]]+)\|([^\]]+)\]")

APP_CSS = """
.chat-canvas {
    padding: 16px;
}
.bubble-user {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
    border-radius: 16px 16px 4px 16px;
    padding: 10px 14px;
}
.bubble-assistant {
    background-color: @card_bg_color;
    color: @card_fg_color;
    border-radius: 16px 16px 16px 4px;
    padding: 12px 16px;
    border: 1px solid alpha(@borders, 0.7);
}
.bubble-error {
    background-color: alpha(@error_bg_color, 0.18);
    color: @error_fg_color;
    border-radius: 12px;
    padding: 10px 14px;
    border: 1px solid alpha(@error_bg_color, 0.5);
}
.tool-card {
    background-color: alpha(@window_fg_color, 0.05);
    border-radius: 10px;
    padding: 4px 10px;
    margin-bottom: 6px;
}
.tool-json {
    font-family: monospace;
    font-size: 11px;
    opacity: 0.85;
}
.composer-frame {
    background-color: @card_bg_color;
    border-radius: 18px;
    border: 1px solid alpha(@borders, 0.9);
    padding: 6px 10px;
}
.composer-textview {
    background: transparent;
}
.status-bar {
    padding: 4px 16px;
    font-size: 12px;
    opacity: 0.85;
}
.starter-card {
    padding: 10px 14px;
    border-radius: 12px;
}
.quotas-toggle:checked {
    background-color: alpha(@accent_bg_color, 0.18);
    color: @accent_color;
}
.quotas-subheader {
    padding: 10px 16px;
    border-bottom: 1px solid alpha(@borders, 0.7);
}
.quotas-section-title {
    font-weight: 700;
    font-size: 14px;
}
.quotas-pill-neutral {
    background-color: alpha(@window_fg_color, 0.06);
    border: 1px solid alpha(@borders, 0.8);
    border-radius: 999px;
    padding: 3px 10px;
    font-size: 11px;
    font-weight: 600;
}
.quotas-pill-blue {
    background-color: alpha(#3b82f6, 0.14);
    color: #3b82f6;
    border: 1px solid alpha(#3b82f6, 0.35);
    border-radius: 999px;
    padding: 3px 10px;
    font-size: 11px;
    font-weight: 700;
}
.quotas-card {
    background-color: @card_bg_color;
    border: 1px solid alpha(@borders, 0.8);
    border-radius: 14px;
}
.quotas-row {
    padding: 14px 16px;
}
.quotas-row-title {
    font-weight: 700;
    font-size: 14px;
}
.quotas-row-subtitle {
    font-size: 12px;
    opacity: 0.72;
}
.quotas-metric-value {
    font-weight: 700;
    font-size: 15px;
}
.quotas-tip-box {
    background-color: alpha(#6366f1, 0.06);
    border: 1px dashed alpha(#6366f1, 0.35);
    border-radius: 14px;
    padding: 12px 14px;
}
.quotas-config-btn {
    background-color: alpha(#6366f1, 0.14);
    color: #4f46e5;
    border: 1px solid alpha(#6366f1, 0.35);
    border-radius: 10px;
    padding: 6px 14px;
    font-weight: 600;
}
"""


def format_tokens(count: int) -> str:
    if count >= 1_000_000:
        val = count / 1_000_000.0
        return f"{val:.1f}M" if val < 10 else f"{int(round(val))}M"
    if count >= 1_000:
        val = count / 1_000.0
        if count % 1000 == 0 or val >= 100:
            return f"{int(round(val))}k"
        return f"{val:.1f}k"
    return str(count)


def format_usd_fr(amount: float) -> str:
    if amount <= 0.0:
        return "0,00 $"
    if amount < 0.001:
        return "<0,001 $"
    if amount < 0.01:
        return f"{amount:.3f}".replace(".", ",") + " $"
    return f"{amount:.2f}".replace(".", ",") + " $"


class CircularGauge(Gtk.DrawingArea):
    """Jauge circulaire anti-aliasée via Cairo (style anneau de progression)."""

    def __init__(self, pct: float = 100.0, color_rgb: tuple[float, float, float] = (0.13, 0.77, 0.37)):
        super().__init__()
        self._pct = max(0.0, min(100.0, float(pct)))
        self._color = color_rgb
        self.set_content_width(38)
        self.set_content_height(38)
        self.set_valign(Gtk.Align.CENTER)
        self.set_draw_func(self._on_draw)

    def set_value(self, pct: float, color_rgb: tuple[float, float, float] | None = None):
        self._pct = max(0.0, min(100.0, float(pct)))
        if color_rgb is not None:
            self._color = color_rgb
        self.queue_draw()

    def _on_draw(self, _area, cr: cairo.Context, width: int, height: int):
        cx = width / 2.0
        cy = height / 2.0
        line_w = 3.6
        radius = min(cx, cy) - line_w

        # Track circle
        cr.set_line_width(line_w)
        cr.set_source_rgba(0.55, 0.58, 0.65, 0.22)
        cr.arc(cx, cy, radius, 0, 2.0 * math.pi)
        cr.stroke()

        # Progress arc (starts at 12 o'clock)
        if self._pct > 0.0:
            r, g, b = self._color
            cr.set_source_rgba(r, g, b, 0.95)
            cr.set_line_cap(cairo.LINE_CAP_ROUND)
            start = -math.pi / 2.0
            end = start + (2.0 * math.pi * (self._pct / 100.0))
            cr.arc(cx, cy, radius, start, end)
            cr.stroke()


class QuotasPanel(Gtk.Box):
    """Panneau 'Quotas & Modèles' inspiré d'Atelier WebOS Compagnon."""

    GREEN = (0.13, 0.77, 0.37)   # #22c55e
    INDIGO = (0.39, 0.40, 0.95)  # #6366f1
    AMBER = (0.96, 0.62, 0.04)   # #f59e0b
    RED = (0.94, 0.27, 0.27)     # #ef4444

    def __init__(self, on_back, on_refresh, on_configure):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.set_vexpand(True)

        # Sub-header bar (← 📊 Quotas & Modèles   [↻] [⚙])
        sub = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        sub.add_css_class("quotas-subheader")

        back_btn = Gtk.Button(icon_name="go-previous-symbolic")
        back_btn.add_css_class("flat")
        back_btn.set_tooltip_text("Retour à la conversation")
        back_btn.connect("clicked", lambda _b: on_back())
        sub.append(back_btn)

        title_lbl = Gtk.Label(label="📊 Quotas & Modèles")
        title_lbl.add_css_class("quotas-section-title")
        title_lbl.set_hexpand(True)
        title_lbl.set_xalign(0.0)
        sub.append(title_lbl)

        refresh_btn = Gtk.Button(icon_name="view-refresh-symbolic")
        refresh_btn.add_css_class("flat")
        refresh_btn.set_tooltip_text("Actualiser les métriques")
        refresh_btn.connect("clicked", lambda _b: on_refresh())
        sub.append(refresh_btn)

        cfg_icon_btn = Gtk.Button(icon_name="emblem-system-symbolic")
        cfg_icon_btn.add_css_class("flat")
        cfg_icon_btn.set_tooltip_text("Configurer les budgets et quotas")
        cfg_icon_btn.connect("clicked", lambda _b: on_configure())
        sub.append(cfg_icon_btn)

        self.append(sub)

        # Scrollable body
        scroll = Gtk.ScrolledWindow()
        scroll.set_vexpand(True)
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)

        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=16)
        body.set_margin_top(16)
        body.set_margin_bottom(16)
        body.set_margin_start(16)
        body.set_margin_end(16)

        # --- Section 1: Session active & Contexte ---
        s1_head = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        s1_title = Gtk.Label(label="Session active & Contexte")
        s1_title.add_css_class("quotas-section-title")
        s1_title.set_hexpand(True)
        s1_title.set_xalign(0.0)
        s1_head.append(s1_title)

        self._mode_badge = Gtk.Label(label="Mode flex")
        self._mode_badge.add_css_class("quotas-pill-neutral")
        s1_head.append(self._mode_badge)
        body.append(s1_head)

        card1 = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        card1.add_css_class("quotas-card")

        self._ctx_sub, self._ctx_val, self._ctx_gauge = self._make_metric_row(
            card1,
            "Fenêtre de contexte restante",
            "0 / 200k tokens (seuil palier 200k)",
            "100%",
            100.0,
            self.GREEN,
        )
        card1.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        self._sess_sub, self._sess_val, self._sess_gauge = self._make_metric_row(
            card1,
            "Budget de la session",
            "0 appel(s) · 0 tokens (sans plafond)",
            "0,00 $",
            100.0,
            self.INDIGO,
        )
        body.append(card1)

        # --- Section 2: Provider ---
        s2_head = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self._provider_title = Gtk.Label(label="Google Gemini")
        self._provider_title.add_css_class("quotas-section-title")
        self._provider_title.set_xalign(0.0)
        s2_head.append(self._provider_title)

        self._provider_info = Gtk.Image.new_from_icon_name("dialog-information-symbolic")
        self._provider_info.set_opacity(0.6)
        self._provider_info.set_tooltip_text("Modèle actif et facturation estimée")
        s2_head.append(self._provider_info)

        spacer = Gtk.Box()
        spacer.set_hexpand(True)
        s2_head.append(spacer)

        self._billing_badge = Gtk.Label(label="BYOK API")
        self._billing_badge.add_css_class("quotas-pill-blue")
        s2_head.append(self._billing_badge)
        body.append(s2_head)

        card2 = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        card2.add_css_class("quotas-card")

        self._week_sub, self._week_val, self._week_gauge = self._make_metric_row(
            card2,
            "Consommation hebdomadaire (7 j)",
            "0 req · 0 tokens (facturation à l'usage)",
            "0,00 $",
            100.0,
            self.INDIGO,
        )
        card2.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        self._win5h_sub, self._win5h_val, self._win5h_gauge = self._make_metric_row(
            card2,
            "Fenêtre glissante 5 heures",
            "Aucun appel sur les 5 dernières heures.",
            "100%",
            100.0,
            self.GREEN,
        )
        body.append(card2)

        # --- Tip callout card ---
        tip_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        tip_box.add_css_class("quotas-tip-box")

        self._tip_label = Gtk.Label(
            label="💡 Définissez un budget hebdo ou un quota RPD pour afficher vos jauges %."
        )
        self._tip_label.set_wrap(True)
        self._tip_label.set_xalign(0.0)
        self._tip_label.set_hexpand(True)
        tip_box.append(self._tip_label)

        self._tip_btn = Gtk.Button(label="Configurer")
        self._tip_btn.add_css_class("quotas-config-btn")
        self._tip_btn.set_valign(Gtk.Align.CENTER)
        self._tip_btn.connect("clicked", lambda _b: on_configure())
        tip_box.append(self._tip_btn)
        body.append(tip_box)

        scroll.set_child(body)
        self.append(scroll)

    def _make_metric_row(
        self,
        parent: Gtk.Box,
        title: str,
        subtitle: str,
        value_text: str,
        pct: float,
        color: tuple[float, float, float],
    ):
        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12)
        row.add_css_class("quotas-row")

        left = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        left.set_hexpand(True)

        t_lbl = Gtk.Label(label=title)
        t_lbl.add_css_class("quotas-row-title")
        t_lbl.set_xalign(0.0)
        left.append(t_lbl)

        s_lbl = Gtk.Label(label=subtitle)
        s_lbl.add_css_class("quotas-row-subtitle")
        s_lbl.set_xalign(0.0)
        s_lbl.set_wrap(True)
        left.append(s_lbl)
        row.append(left)

        v_lbl = Gtk.Label(label=value_text)
        v_lbl.add_css_class("quotas-metric-value")
        v_lbl.set_valign(Gtk.Align.CENTER)
        row.append(v_lbl)

        gauge = CircularGauge(pct=pct, color_rgb=color)
        row.append(gauge)

        parent.append(row)
        return s_lbl, v_lbl, gauge

    def _remaining_color(self, pct: float) -> tuple[float, float, float]:
        if pct < 15.0:
            return self.RED
        if pct < 40.0:
            return self.AMBER
        return self.GREEN

    def update_from_snapshot(self, snap: dict[str, Any]):
        prov = snap.get("provider", {})
        sess = snap.get("session", {})
        w7 = snap.get("weekly_7d", {})
        w5 = snap.get("window_5h", {})
        limits = snap.get("limits", {})

        self._mode_badge.set_text(snap.get("mode_badge", "Mode flex"))
        self._provider_title.set_text(prov.get("display_name", "Fournisseur LLM"))
        self._billing_badge.set_text(prov.get("billing_badge", "BYOK API"))
        self._provider_info.set_tooltip_text(
            f"Modèle actif : {prov.get('model', '?')} ({prov.get('billing_badge', 'BYOK API')})"
        )

        # 1. Context window
        ctx_used = int(sess.get("context_used_tokens", 0))
        ctx_lim = int(sess.get("context_threshold_tokens", 200_000))
        ctx_pct = float(sess.get("context_remaining_pct", 100.0))
        self._ctx_sub.set_text(
            f"{format_tokens(ctx_used)} / {format_tokens(ctx_lim)} tokens (seuil palier {format_tokens(ctx_lim)})"
        )
        self._ctx_val.set_text(f"{int(round(ctx_pct))}%")
        self._ctx_gauge.set_value(ctx_pct, self._remaining_color(ctx_pct))

        # 2. Session budget
        s_calls = int(sess.get("calls", 0))
        s_tokens = int(sess.get("total_tokens", 0))
        s_cost = float(sess.get("cost_usd", 0.0))
        s_cap = limits.get("session_budget_usd")
        s_pct = sess.get("budget_remaining_pct")
        if s_cap:
            self._sess_sub.set_text(
                f"{s_calls} appel(s) · {format_tokens(s_tokens)} tokens (plafond {format_usd_fr(float(s_cap))})"
            )
            self._sess_val.set_text(f"{int(round(float(s_pct)))}%")
            self._sess_gauge.set_value(float(s_pct), self._remaining_color(float(s_pct)))
        else:
            self._sess_sub.set_text(
                f"{s_calls} appel(s) · {format_tokens(s_tokens)} tokens (sans plafond)"
            )
            self._sess_val.set_text(format_usd_fr(s_cost))
            self._sess_gauge.set_value(100.0, self.INDIGO)

        # 3. Weekly 7d consumption
        w_reqs = int(w7.get("requests", 0))
        w_tokens = int(w7.get("total_tokens", 0))
        w_cost = float(w7.get("cost_usd", 0.0))
        w_cache = int(w7.get("cache_pct", 0))
        w_cap = limits.get("weekly_budget_usd")
        w_pct = w7.get("budget_remaining_pct")
        billing_txt = "modèle local gratuit" if prov.get("is_local") else "facturation à l'usage"
        cache_suffix = f" · ⚡ {w_cache}% cache" if w_cache > 0 else ""
        self._week_sub.set_text(
            f"{w_reqs} req · {format_tokens(w_tokens)} tokens ({billing_txt}){cache_suffix}"
        )
        if w_cap and w_pct is not None:
            self._week_val.set_text(f"{int(round(float(w_pct)))}%")
            self._week_gauge.set_value(float(w_pct), self._remaining_color(float(w_pct)))
        else:
            self._week_val.set_text(format_usd_fr(w_cost))
            self._week_gauge.set_value(100.0, self.INDIGO)

        # 4. 5-hour rolling window
        r5 = int(w5.get("requests", 0))
        r24 = int(w5.get("requests_24h", 0))
        t5 = int(w5.get("total_tokens", 0))
        p5 = float(w5.get("remaining_pct", 100.0))
        rpd = limits.get("quota_rpd")
        if rpd:
            self._win5h_sub.set_text(
                f"{r5} req (5 h) · {r24} / {int(rpd)} RPD (24 h) · {format_tokens(t5)} tokens"
            )
        elif r5 == 0:
            self._win5h_sub.set_text("Aucun appel sur les 5 dernières heures.")
        else:
            self._win5h_sub.set_text(
                f"{r5} appel(s) · {format_tokens(t5)} tokens sur les 5 dernières heures."
            )
        self._win5h_val.set_text(f"{int(round(p5))}%")
        self._win5h_gauge.set_value(p5, self._remaining_color(p5))

        # 5. Tip / limits callout
        if snap.get("has_limits"):
            parts = []
            if w_cap:
                parts.append(f"Hebdo : {format_usd_fr(float(w_cap))}")
            if s_cap:
                parts.append(f"Session : {format_usd_fr(float(s_cap))}")
            if rpd:
                parts.append(f"RPD : {int(rpd)} req/j")
            self._tip_label.set_text("✓ Plafonds actifs — " + " · ".join(parts))
            self._tip_btn.set_label("Modifier")
        else:
            self._tip_label.set_text(
                "💡 Définissez un budget hebdo ou un quota RPD pour afficher vos jauges %."
            )
            self._tip_btn.set_label("Configurer")


def markdown_to_pango(text: str) -> str:
    """Convertit un sous-ensemble sûr de Markdown en Pango Markup."""
    lines = text.splitlines()
    out: list[str] = []
    in_code = False

    for line in lines:
        stripped = line.strip()
        if stripped.startswith("```"):
            in_code = not in_code
            continue
        if in_code:
            out.append(f'<span font_family="monospace">{html.escape(line)}</span>')
            continue

        # Remove quick-action tags from rendered body (they become real buttons)
        cleaned = ACTION_RE.sub("", line).rstrip()
        if ACTION_RE.search(line) and not cleaned.strip():
            continue

        escaped = html.escape(cleaned)

        # Headings
        if escaped.startswith("#### "):
            out.append(f"<b>{escaped[5:]}</b>")
            continue
        if escaped.startswith("### "):
            out.append(f'<span size="large"><b>{escaped[4:]}</b></span>')
            continue
        if escaped.startswith("## "):
            out.append(f'<span size="x-large"><b>{escaped[3:]}</b></span>')
            continue

        # Bullet points
        if re.match(r"^\s*[-*]\s+", escaped):
            escaped = re.sub(r"^(\s*)[-*]\s+", r"\1• ", escaped)

        # Inline code
        escaped = re.sub(
            r"`([^`]+)`",
            r'<span font_family="monospace" background="#80808022"> \1 </span>',
            escaped,
        )
        # Bold
        escaped = re.sub(r"\*\*([^*]+)\*\*", r"<b>\1</b>", escaped)
        # Italic
        escaped = re.sub(r"(?<!\*)\*([^*]+)\*(?!\*)", r"<i>\1</i>", escaped)
        out.append(escaped)

    return "\n".join(out)


def extract_actions(text: str) -> list[tuple[str, str]]:
    return [(m.group(1).strip(), m.group(2).strip()) for m in ACTION_RE.finditer(text)]


def find_daemon_binary() -> str | None:
    repo_root = Path(__file__).resolve().parent.parent
    candidates = [
        repo_root / "target" / "release" / "gnome-companion-daemon",
        repo_root / "target" / "debug" / "gnome-companion-daemon",
    ]
    for c in candidates:
        if c.is_file() and os.access(c, os.X_OK):
            return str(c)
    return shutil.which("gnome-companion-daemon")


class AssistantMessageWidget(Gtk.Box):
    """Carte de réponse de Compagnon (outils exécutés + texte en streaming + puces d'action)."""

    def __init__(self, on_action_click):
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        self.set_halign(Gtk.Align.START)
        self.set_hexpand(True)
        self.add_css_class("bubble-assistant")

        self._on_action_click = on_action_click
        self._raw_text = ""

        self._tools_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
        self._tools_box.set_visible(False)
        self.append(self._tools_box)

        self._label = Gtk.Label()
        self._label.set_xalign(0.0)
        self._label.set_wrap(True)
        self._label.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
        self._label.set_selectable(True)
        self._label.set_markup("<i>Réflexion en cours…</i>")
        self.append(self._label)

        self._actions_box = Gtk.FlowBox()
        self._actions_box.set_selection_mode(Gtk.SelectionMode.NONE)
        self._actions_box.set_column_spacing(8)
        self._actions_box.set_row_spacing(6)
        self._actions_box.set_visible(False)
        self.append(self._actions_box)

        self._pending_tools: dict[str, Gtk.Expander] = {}

    def add_tool_start(self, tool: str, level: str, args: dict[str, Any]):
        self._tools_box.set_visible(True)
        exp = Gtk.Expander(label=f"⏳ [{level}] {tool}…")
        exp.add_css_class("tool-card")
        detail = Gtk.Label(label=json.dumps(args, indent=2, ensure_ascii=False))
        detail.set_xalign(0.0)
        detail.set_wrap(True)
        detail.set_selectable(True)
        detail.add_css_class("tool-json")
        exp.set_child(detail)
        self._tools_box.append(exp)
        self._pending_tools[tool] = exp

    def update_tool_result(self, payload: dict[str, Any]):
        self._tools_box.set_visible(True)
        tool = payload.get("tool", "outil")
        level = payload.get("level", "L0")
        ok = payload.get("success", False)
        summary = payload.get("summary", "")
        icon = "✓" if ok else "✗"
        title = f"{icon} [{level}] {tool} — {summary}"

        exp = self._pending_tools.pop(tool, None)
        if exp is None:
            exp = Gtk.Expander(label=title)
            exp.add_css_class("tool-card")
            self._tools_box.append(exp)
        else:
            exp.set_label(title)

        pretty = json.dumps(payload.get("data", {}), indent=2, ensure_ascii=False)
        if len(pretty) > 4000:
            pretty = pretty[:4000] + "\n… (tronqué)"
        detail = Gtk.Label(label=pretty)
        detail.set_xalign(0.0)
        detail.set_wrap(True)
        detail.set_selectable(True)
        detail.add_css_class("tool-json")
        exp.set_child(detail)

    def append_delta(self, delta: str):
        self._raw_text += delta
        self._render_text()

    def finalize(self, full_text: str):
        if full_text:
            self._raw_text = full_text
        self._render_text()
        self._render_actions()

    def set_error(self, message: str):
        self.remove_css_class("bubble-assistant")
        self.add_css_class("bubble-error")
        self._label.set_markup(f"<b>Erreur :</b> {html.escape(message)}")

    def _render_text(self):
        markup = markdown_to_pango(self._raw_text)
        try:
            self._label.set_markup(markup)
        except GLib.Error:
            self._label.set_text(self._raw_text)

    def _render_actions(self):
        actions = extract_actions(self._raw_text)
        if not actions:
            return
        while child := self._actions_box.get_first_child():
            self._actions_box.remove(child)
        for label, prompt in actions[:3]:
            btn = Gtk.Button(label=label)
            btn.add_css_class("pill")
            btn.connect("clicked", lambda _b, p=prompt: self._on_action_click(p))
            self._actions_box.append(btn)
        self._actions_box.set_visible(True)


class CompanionWindow(Adw.ApplicationWindow):
    def __init__(self, app: Adw.Application):
        super().__init__(application=app, title="GNOME Companion")
        self.set_default_size(620, 780)

        self._proxy: Gio.DBusProxy | None = None
        self._active_requests: dict[str, AssistantMessageWidget] = {}
        self._daemon_proc: subprocess.Popen | None = None
        self._last_chat_page = "welcome"

        self._build_ui()
        GLib.idle_add(self._connect_daemon)

    def _build_ui(self):
        toolbar = Adw.ToolbarView()
        self.set_content(toolbar)

        header = Adw.HeaderBar()
        self._title_widget = Adw.WindowTitle(
            title="GNOME Companion",
            subtitle="Connexion au daemon…",
        )
        header.set_title_widget(self._title_widget)

        audit_btn = Gtk.Button(icon_name="system-search-symbolic")
        audit_btn.set_tooltip_text("Audit local rapide de l'environnement (/env)")
        audit_btn.connect("clicked", lambda _b: self._send_prompt("/env"))
        header.pack_start(audit_btn)

        clear_btn = Gtk.Button(icon_name="list-add-symbolic")
        clear_btn.set_tooltip_text("Nouvelle conversation")
        clear_btn.connect("clicked", lambda _b: self._clear_chat())
        header.pack_start(clear_btn)

        prefs_btn = Gtk.Button(icon_name="emblem-system-symbolic")
        prefs_btn.set_tooltip_text("Paramètres BYOK, Quotas & Sécurité")
        prefs_btn.connect("clicked", lambda _b: self._open_preferences())
        header.pack_end(prefs_btn)

        log_btn = Gtk.Button(icon_name="document-open-recent-symbolic")
        log_btn.set_tooltip_text("Journal d'audit local (audit.jsonl)")
        log_btn.connect("clicked", lambda _b: self._open_audit_dialog())
        header.pack_end(log_btn)

        self._quotas_toggle = Gtk.ToggleButton()
        self._quotas_toggle.set_label("📊")
        self._quotas_toggle.add_css_class("quotas-toggle")
        self._quotas_toggle.set_tooltip_text("Quotas & Modèles (télémétrie, contexte, budgets)")
        self._quotas_toggle.connect("toggled", self._on_quotas_toggled)
        header.pack_end(self._quotas_toggle)

        toolbar.add_top_bar(header)

        # Main stack: welcome vs chat vs quotas
        self._stack = Gtk.Stack()
        self._stack.set_transition_type(Gtk.StackTransitionType.SLIDE_LEFT_RIGHT)
        self._stack.set_vexpand(True)

        self._stack.add_named(self._build_welcome_page(), "welcome")

        self._scroll = Gtk.ScrolledWindow()
        self._scroll.set_vexpand(True)
        self._scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)

        self._messages_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        self._messages_box.add_css_class("chat-canvas")
        self._scroll.set_child(self._messages_box)
        self._stack.add_named(self._scroll, "chat")

        self._quotas_panel = QuotasPanel(
            on_back=self._close_quotas_panel,
            on_refresh=self._refresh_quotas_panel,
            on_configure=self._open_preferences,
        )
        self._stack.add_named(self._quotas_panel, "quotas")
        self._stack.set_visible_child_name("welcome")

        toolbar.set_content(self._stack)

        # Bottom area: status strip + composer
        self._bottom_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        self._bottom_box.set_margin_start(12)
        self._bottom_box.set_margin_end(12)
        self._bottom_box.set_margin_bottom(12)
        self._bottom_box.set_margin_top(4)

        self._status_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self._status_row.add_css_class("status-bar")
        self._spinner = Gtk.Spinner()
        self._status_label = Gtk.Label(label="")
        self._status_label.set_xalign(0.0)
        self._status_row.append(self._spinner)
        self._status_row.append(self._status_label)
        self._status_row.set_visible(False)
        self._bottom_box.append(self._status_row)

        composer = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        composer.add_css_class("composer-frame")

        self._input_view = Gtk.TextView()
        self._input_view.set_wrap_mode(Gtk.WrapMode.WORD_CHAR)
        self._input_view.set_hexpand(True)
        self._input_view.set_accepts_tab(False)
        self._input_view.add_css_class("composer-textview")
        self._input_view.set_top_margin(6)
        self._input_view.set_bottom_margin(6)

        key_ctrl = Gtk.EventControllerKey()
        key_ctrl.connect("key-pressed", self._on_input_key_pressed)
        self._input_view.add_controller(key_ctrl)

        input_scroll = Gtk.ScrolledWindow()
        input_scroll.set_hexpand(True)
        input_scroll.set_max_content_height(120)
        input_scroll.set_propagate_natural_height(True)
        input_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        input_scroll.set_child(self._input_view)
        composer.append(input_scroll)

        self._send_btn = Gtk.Button(icon_name="go-up-symbolic")
        self._send_btn.set_valign(Gtk.Align.END)
        self._send_btn.add_css_class("suggested-action")
        self._send_btn.add_css_class("circular")
        self._send_btn.set_tooltip_text("Envoyer (Entrée)")
        self._send_btn.connect("clicked", lambda _b: self._on_send_clicked())
        composer.append(self._send_btn)

        self._bottom_box.append(composer)
        toolbar.add_bottom_bar(self._bottom_box)

    def _build_welcome_page(self) -> Gtk.Widget:
        page = Adw.StatusPage()
        page.set_icon_name("starred-symbolic")
        page.set_title("GNOME Companion")
        page.set_description(
            "Compagnon IA local-first et collaboratif (L0/L1 lecture seule dans ce POC).\n"
            "Demandez-lui un retour sur votre bureau, vos apps ou vos fichiers."
        )

        starters_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        starters_box.set_halign(Gtk.Align.CENTER)
        starters_box.set_size_request(440, -1)

        starters = [
            (
                "🧭 Tour complet de mon environnement",
                "Fais-moi un tour complet de mon environnement de travail (système, fenêtres ouvertes, applications installées, fichiers récents) et donne-moi tes observations.",
            ),
            (
                "🪟 Fenêtres et applications actives",
                "Quelles fenêtres sont actuellement ouvertes sur mon bureau GNOME et quelles applications principales sont installées ?",
            ),
            (
                "📄 Derniers fichiers récents",
                "Quels sont mes fichiers récemment utilisés et comment est organisé mon dossier personnel ?",
            ),
            (
                "⚡ Audit local instantané (sans clé API)",
                "/env",
            ),
        ]

        for title, prompt in starters:
            btn = Gtk.Button(label=title)
            btn.add_css_class("starter-card")
            btn.connect("clicked", lambda _b, p=prompt: self._send_prompt(p))
            starters_box.append(btn)

        page.set_child(starters_box)
        return page

    def _connect_daemon(self):
        try:
            proxy = self._make_proxy()
            proxy.call_sync("Ping", None, Gio.DBusCallFlags.NONE, 1500, None)
            self._proxy = proxy
        except GLib.Error:
            # Try launching local daemon binary automatically for seamless POC UX
            binary = find_daemon_binary()
            if binary:
                self._title_widget.set_subtitle("Démarrage du daemon local…")
                self._daemon_proc = subprocess.Popen(
                    [binary, "serve"],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                for _ in range(25):
                    time.sleep(0.1)
                    try:
                        proxy = self._make_proxy()
                        proxy.call_sync("Ping", None, Gio.DBusCallFlags.NONE, 1000, None)
                        self._proxy = proxy
                        break
                    except GLib.Error:
                        continue

        if self._proxy is None:
            self._title_widget.set_subtitle("Daemon déconnecté (lancez gnome-companion-daemon)")
            return False

        self._proxy.connect("g-signal", self._on_dbus_signal)
        self._refresh_header_status()
        self._refresh_quotas_panel()
        return False

    def _on_quotas_toggled(self, btn: Gtk.ToggleButton):
        if btn.get_active():
            cur = self._stack.get_visible_child_name()
            if cur in ("welcome", "chat"):
                self._last_chat_page = cur
            self._refresh_quotas_panel()
            self._stack.set_visible_child_name("quotas")
            self._bottom_box.set_visible(False)
        else:
            self._stack.set_visible_child_name(self._last_chat_page)
            self._bottom_box.set_visible(True)

    def _close_quotas_panel(self):
        self._quotas_toggle.set_active(False)

    def _refresh_quotas_panel(self):
        if not self._proxy:
            return
        try:
            raw = self._proxy.call_sync("GetTelemetry", None, Gio.DBusCallFlags.NONE, 2000, None).unpack()[0]
            snap = json.loads(raw)
            self._quotas_panel.update_from_snapshot(snap)
        except Exception:
            pass

    def _make_proxy(self) -> Gio.DBusProxy:
        return Gio.DBusProxy.new_for_bus_sync(
            Gio.BusType.SESSION,
            Gio.DBusProxyFlags.NONE,
            None,
            DBUS_NAME,
            DBUS_PATH,
            DBUS_IFACE,
            None,
        )

    def _refresh_header_status(self):
        if not self._proxy:
            return
        try:
            res = self._proxy.call_sync("Ping", None, Gio.DBusCallFlags.NONE, 1500, None)
            info = json.loads(res.unpack()[0])
            provider = info.get("provider", "?")
            model = info.get("model", "?")
            has_key = info.get("has_api_key", False)
            ext_ok = info.get("extension_connected", False)
            ext_txt = "Ext ✓" if ext_ok else "Ext ○"
            if provider == "ollama" or has_key:
                self._title_widget.set_subtitle(f"{provider} • {model} • {ext_txt}")
            else:
                self._title_widget.set_subtitle(f"Clé API à configurer (⚙) • {ext_txt}")
        except Exception as e:
            self._title_widget.set_subtitle(f"Erreur daemon : {e}")

    def _on_input_key_pressed(self, _ctrl, keyval, _keycode, state):
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
            if not (state & Gdk.ModifierType.SHIFT_MASK):
                self._on_send_clicked()
                return True
        return False

    def _on_send_clicked(self):
        buf = self._input_view.get_buffer()
        start, end = buf.get_bounds()
        text = buf.get_text(start, end, False).strip()
        if not text:
            return
        buf.set_text("")
        self._send_prompt(text)

    def _send_prompt(self, text: str):
        if not self._proxy:
            self._connect_daemon()
            if not self._proxy:
                self._show_toast("Daemon D-Bus inaccessible.")
                return

        self._last_chat_page = "chat"
        if self._quotas_toggle.get_active():
            self._quotas_toggle.set_active(False)
        self._stack.set_visible_child_name("chat")
        self._bottom_box.set_visible(True)
        self._append_user_bubble(text)

        assistant_widget = AssistantMessageWidget(on_action_click=self._send_prompt)
        self._messages_box.append(assistant_widget)
        self._scroll_to_bottom()

        self._set_busy(True, "Envoi de la requête…")
        try:
            res = self._proxy.call_sync(
                "SendMessage",
                GLib.Variant("(s)", (text,)),
                Gio.DBusCallFlags.NONE,
                5000,
                None,
            )
            request_id = res.unpack()[0]
            self._active_requests[request_id] = assistant_widget
        except GLib.Error as e:
            assistant_widget.set_error(str(e))
            self._set_busy(False)

    def _append_user_bubble(self, text: str):
        lbl = Gtk.Label(label=text)
        lbl.set_wrap(True)
        lbl.set_wrap_mode(Pango.WrapMode.WORD_CHAR)
        lbl.set_selectable(True)
        lbl.set_xalign(0.0)
        lbl.set_halign(Gtk.Align.END)
        lbl.add_css_class("bubble-user")
        self._messages_box.append(lbl)

    def _on_dbus_signal(self, _proxy, _sender, signal_name, params):
        if signal_name != "ChatEvent":
            return
        request_id, event_type, payload_json = params.unpack()
        widget = self._active_requests.get(request_id)
        if widget is None:
            return
        try:
            payload = json.loads(payload_json)
        except json.JSONDecodeError:
            payload = {}

        if event_type == "status":
            self._set_busy(True, payload.get("detail", "Traitement…"))
        elif event_type == "tool_start":
            widget.add_tool_start(
                payload.get("tool", "?"),
                payload.get("level", "L0"),
                payload.get("args", {}),
            )
            self._scroll_to_bottom()
        elif event_type == "tool_result":
            widget.update_tool_result(payload)
            self._scroll_to_bottom()
        elif event_type == "text_delta":
            widget.append_delta(payload.get("delta", ""))
            self._scroll_to_bottom()
        elif event_type == "message_done":
            widget.finalize(payload.get("text", ""))
            self._active_requests.pop(request_id, None)
            self._set_busy(False)
            self._refresh_header_status()
            self._refresh_quotas_panel()
            self._scroll_to_bottom()
        elif event_type == "error":
            widget.set_error(payload.get("message", "Erreur inconnue"))
            self._active_requests.pop(request_id, None)
            self._set_busy(False)
            self._scroll_to_bottom()

    def _set_busy(self, busy: bool, detail: str = ""):
        self._status_row.set_visible(busy)
        self._status_label.set_text(detail)
        if busy:
            self._spinner.start()
        else:
            self._spinner.stop()
        self._send_btn.set_sensitive(not busy)

    def _scroll_to_bottom(self):
        def _do_scroll():
            adj = self._scroll.get_vadjustment()
            adj.set_value(adj.get_upper() - adj.get_page_size())
            return False

        GLib.idle_add(_do_scroll)

    def _clear_chat(self):
        if self._proxy:
            try:
                self._proxy.call_sync("ClearHistory", None, Gio.DBusCallFlags.NONE, 2000, None)
            except GLib.Error:
                pass
        while child := self._messages_box.get_first_child():
            self._messages_box.remove(child)
        self._active_requests.clear()
        self._last_chat_page = "welcome"
        if self._quotas_toggle.get_active():
            self._quotas_toggle.set_active(False)
        self._stack.set_visible_child_name("welcome")
        self._bottom_box.set_visible(True)
        self._refresh_quotas_panel()

    def _open_preferences(self):
        if not self._proxy:
            return
        try:
            raw = self._proxy.call_sync("GetConfig", None, Gio.DBusCallFlags.NONE, 2000, None).unpack()[0]
            cfg = json.loads(raw)
        except Exception:
            cfg = {}

        dialog = Adw.PreferencesDialog()
        dialog.set_title("Paramètres — GNOME Companion")

        page = Adw.PreferencesPage(title="BYOK & Sécurité", icon_name="preferences-system-symbolic")
        dialog.add(page)

        llm_group = Adw.PreferencesGroup(
            title="Fournisseur LLM (BYOK)",
            description="Les clés API sont stockées exclusivement dans GNOME Keyring (oo7).",
        )
        page.add(llm_group)

        provider_row = Adw.ComboRow(title="Fournisseur")
        model_list = Gtk.StringList.new([p[1] for p in PROVIDERS])
        provider_row.set_model(model_list)
        current_provider = cfg.get("provider", "gemini")
        current_idx = next((i for i, p in enumerate(PROVIDERS) if p[0] == current_provider), 0)
        provider_row.set_selected(current_idx)
        llm_group.add(provider_row)

        model_row = Adw.EntryRow(title="Modèle")
        model_row.set_text(cfg.get("model", PROVIDERS[current_idx][2]))
        llm_group.add(model_row)

        url_row = Adw.EntryRow(title="URL de base de l'API")
        url_row.set_text(cfg.get("base_url", PROVIDERS[current_idx][3]))
        llm_group.add(url_row)

        key_title = (
            "Clé API (enregistrée dans Keyring ✓ — laisser vide pour conserver)"
            if cfg.get("has_api_key")
            else "Clé API (stockée dans GNOME Keyring)"
        )
        key_row = Adw.PasswordEntryRow(title=key_title)
        llm_group.add(key_row)

        def on_provider_changed(_row, _pspec):
            idx = provider_row.get_selected()
            _, _, def_model, def_url = PROVIDERS[idx]
            model_row.set_text(def_model)
            url_row.set_text(def_url)

        provider_row.connect("notify::selected", on_provider_changed)

        quotas_group = Adw.PreferencesGroup(
            title="Quotas & Budgets",
            description="Laissez vide (ou 0) pour rester en Mode flex sans plafond.",
        )
        page.add(quotas_group)

        weekly_budget_row = Adw.EntryRow(title="Budget hebdomadaire (USD)")
        if cfg.get("weekly_budget_usd"):
            weekly_budget_row.set_text(str(cfg["weekly_budget_usd"]))
        quotas_group.add(weekly_budget_row)

        session_budget_row = Adw.EntryRow(title="Budget par session (USD)")
        if cfg.get("session_budget_usd"):
            session_budget_row.set_text(str(cfg["session_budget_usd"]))
        quotas_group.add(session_budget_row)

        rpd_row = Adw.EntryRow(title="Quota requêtes / jour (RPD)")
        if cfg.get("quota_rpd"):
            rpd_row.set_text(str(cfg["quota_rpd"]))
        quotas_group.add(rpd_row)

        ctx_row = Adw.EntryRow(title="Seuil palier contexte (tokens)")
        ctx_row.set_text(str(cfg.get("context_threshold_tokens", 200000)))
        quotas_group.add(ctx_row)

        sec_group = Adw.PreferencesGroup(
            title="Confidentialité & Exclusions",
            description="Applications masquées lors de l'introspection des fenêtres.",
        )
        page.add(sec_group)

        blacklist_row = Adw.EntryRow(title="Blacklist (séparée par des virgules)")
        blacklist_row.set_text(", ".join(cfg.get("blacklist", [])))
        sec_group.add(blacklist_row)

        actions_group = Adw.PreferencesGroup()
        page.add(actions_group)
        save_btn = Gtk.Button(label="Enregistrer la configuration")
        save_btn.add_css_class("suggested-action")
        save_btn.add_css_class("pill")

        def parse_opt_float(txt: str) -> float | None:
            t = txt.strip().replace(",", ".")
            if not t:
                return None
            try:
                v = float(t)
                return v if v > 0 else None
            except ValueError:
                return None

        def parse_opt_int(txt: str) -> int | None:
            t = txt.strip()
            if not t:
                return None
            try:
                v = int(t)
                return v if v > 0 else None
            except ValueError:
                return None

        def on_save(_btn):
            idx = provider_row.get_selected()
            prov_id = PROVIDERS[idx][0]
            new_cfg = {
                "provider": prov_id,
                "model": model_row.get_text().strip() or PROVIDERS[idx][2],
                "base_url": url_row.get_text().strip() or PROVIDERS[idx][3],
                "autonomy_mode": cfg.get("autonomy_mode", "strict_collaborative_read_only_poc"),
                "blacklist": [x.strip() for x in blacklist_row.get_text().split(",") if x.strip()],
                "system_prompt_extra": cfg.get("system_prompt_extra", ""),
                "weekly_budget_usd": parse_opt_float(weekly_budget_row.get_text()),
                "session_budget_usd": parse_opt_float(session_budget_row.get_text()),
                "quota_rpd": parse_opt_int(rpd_row.get_text()),
                "context_threshold_tokens": parse_opt_int(ctx_row.get_text()) or 200000,
            }
            self._proxy.call_sync(
                "UpdateConfig",
                GLib.Variant("(s)", (json.dumps(new_cfg),)),
                Gio.DBusCallFlags.NONE,
                3000,
                None,
            )
            new_key = key_row.get_text().strip()
            if new_key:
                self._proxy.call_sync(
                    "SetApiKey",
                    GLib.Variant("(ss)", (prov_id, new_key)),
                    Gio.DBusCallFlags.NONE,
                    3000,
                    None,
                )
            self._refresh_header_status()
            self._refresh_quotas_panel()
            dialog.close()

        save_btn.connect("clicked", on_save)
        actions_group.add(save_btn)

        dialog.present(self)

    def _open_audit_dialog(self):
        if not self._proxy:
            return
        try:
            raw = self._proxy.call_sync(
                "GetAuditLog", GLib.Variant("(u)", (40,)), Gio.DBusCallFlags.NONE, 2000, None
            ).unpack()[0]
            entries = json.loads(raw)
        except Exception:
            entries = []

        dialog = Adw.Dialog()
        dialog.set_title("Journal d'audit local (audit.jsonl)")
        dialog.set_content_width(540)
        dialog.set_content_height(460)

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        header = Adw.HeaderBar()
        box.append(header)

        scroll = Gtk.ScrolledWindow()
        scroll.set_vexpand(True)
        lst = Gtk.ListBox()
        lst.add_css_class("boxed-list")
        lst.set_margin_top(12)
        lst.set_margin_bottom(12)
        lst.set_margin_start(12)
        lst.set_margin_end(12)

        if not entries:
            row = Adw.ActionRow(title="Aucune entrée enregistrée pour l'instant.")
            lst.append(row)
        else:
            for item in reversed(entries):
                ts = str(item.get("timestamp", ""))[:19].replace("T", " ")
                title = f"[{item.get('level', '?')}] {item.get('tool', '?')} ({ts})"
                row = Adw.ActionRow(
                    title=title,
                    subtitle=item.get("summary", ""),
                )
                lst.append(row)

        scroll.set_child(lst)
        box.append(scroll)
        dialog.set_child(box)
        dialog.present(self)

    def _show_toast(self, text: str):
        self._title_widget.set_subtitle(text)

    def cleanup(self):
        if self._daemon_proc and self._daemon_proc.poll() is None:
            self._daemon_proc.terminate()


class CompanionApp(Adw.Application):
    def __init__(self):
        super().__init__(
            application_id="org.gnome.Companion.UI",
            flags=Gio.ApplicationFlags.FLAGS_NONE,
        )
        self._win: CompanionWindow | None = None

    def do_startup(self):
        Adw.Application.do_startup(self)
        provider = Gtk.CssProvider()
        provider.load_from_data(APP_CSS.encode("utf-8"))
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(),
            provider,
            Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
        )

    def do_activate(self):
        if self._win is None:
            self._win = CompanionWindow(self)
        self._win.present()

    def do_shutdown(self):
        if self._win is not None:
            self._win.cleanup()
        Adw.Application.do_shutdown(self)


def main() -> int:
    app = CompanionApp()
    return app.run(sys.argv)


if __name__ == "__main__":
    raise SystemExit(main())
