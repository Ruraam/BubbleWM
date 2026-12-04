#!/usr/bin/python3
"""BubbleSettings, the native BubbleWM preferences application."""

from concurrent.futures import ThreadPoolExecutor
from functools import lru_cache
import json
from pathlib import Path
import subprocess
import sys
import time

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gio, GLib, Gtk

from preview import motion_frame, render


STYLE = """
.toolbar-title { font-weight: 700; }
.settings-pane { border-right: 1px solid; }
.section-title { font-size: 0.95em; font-weight: 700; }
.preview-title { font-size: 1.55em; font-weight: 700; }
.preview-frame { padding: 3px; border-radius: 13px; border: 1px solid; }
.preview-image { border-radius: 10px; }
.swatch { border-radius: 6px; border: 1px solid; }
.metric { border-radius: 8px; padding: 7px 10px; }
"""


def cli(operation, payload=None, family="appearance", arguments=()):
    result = subprocess.run(
        ["bubblewm-config", family, operation, *arguments],
        input=None if payload is None else json.dumps(payload),
        capture_output=True, text=True, timeout=12,
    )
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or "La commande de configuration a échoué.")
    return json.loads(result.stdout)


@lru_cache(maxsize=8)
def colors(payload, modified):
    return cli("preview", json.loads(payload))


def make_preview(settings):
    choice = settings["wallpaper"]
    try:
        modified = Path(choice["path"]).stat().st_mtime_ns if choice["enabled"] else 0
    except OSError:
        modified = 0
    palette = colors(json.dumps({
        "theme": settings["theme"], "wallpaper": choice, "effects": settings["effects"],
    }, sort_keys=True), modified)
    return render(settings, palette), palette


@lru_cache(maxsize=8)
def icon_catalogue(surface, accent, foreground):
    response = subprocess.run(
        ["bubblewm-config", "appearance", "icons"],
        input=json.dumps({"surface": surface, "accent": accent, "text": foreground}).encode(),
        capture_output=True, timeout=12, check=False,
    )
    if response.returncode:
        raise RuntimeError(response.stderr.decode(errors="replace").strip())
    return response.stdout


def text(label, css=None):
    widget = Gtk.Label(label=label, xalign=0)
    if css:
        widget.add_css_class(css)
    return widget



GROUPS = {
    "core": "Bureau et fenêtres",
    "displays": "Écrans",
    "input": "Clavier et souris",
    "decoration": "Décorations des fenêtres",
    "theme": "Thème, polices et curseur",
    "launcher": "Lanceur",
    "notifications": "Notifications",
    "bar": "Barre des tâches",
    "idle": "Énergie et inactivité",
    "lock": "Écran de verrouillage",
    "effects": "Effets avancés",
}


LABELS = {
    "backend": "Moteur d’affichage", "layout": "Disposition des fenêtres", "terminal": "Terminal",
    "workspaces": "Nombre d’espaces de travail", "mod_key": "Touche principale",
    "window_gap": "Espacement des fenêtres", "focus_policy": "Activation des fenêtres",
    "keyboard_layout": "Disposition du clavier", "keyboard_variant": "Variante du clavier",
    "keyboard_model": "Modèle du clavier", "keyboard_options": "Options du clavier",
    "repeat_delay": "Délai de répétition", "repeat_rate": "Vitesse de répétition",
    "natural_scroll": "Défilement naturel", "tap_to_click": "Toucher pour cliquer",
    "left_handed": "Mode gaucher", "pointer_speed": "Vitesse du pointeur",
    "accel_profile": "Profil d’accélération", "mode": "Mode", "enabled": "Activé",
    "titlebar": "Afficher la barre de titre", "rounded_corners": "Coins arrondis",
    "window_opacity": "Opacité des fenêtres", "titlebar_opacity": "Opacité du titre",
    "outline_opacity": "Opacité du contour", "outline_color": "Couleur du contour",
    "titlebar_height": "Hauteur du titre", "border_width": "Épaisseur de bordure",
    "corner_radius": "Rayon des coins", "active_color": "Couleur active",
    "inactive_color": "Couleur inactive", "text_color": "Couleur du texte",
    "accent_color": "Couleur d’accent", "button_style": "Style des boutons",
    "smooth_transitions": "Transitions de palette", "font": "Police", "font_size": "Taille de la police",
    "icon_theme": "Thème d’icônes", "cursor_theme": "Thème du curseur", "cursor_size": "Taille du curseur",
    "width": "Largeur", "max_results": "Nombre maximal de résultats", "keybind": "Raccourci",
    "show_desktop_entries": "Afficher les applications installées", "timeout": "Durée d’affichage",
    "max_visible": "Nombre maximal de notifications", "position": "Position", "margin": "Marge",
    "height": "Hauteur", "show_logo": "Logo", "show_wifi": "Capsule Wi-Fi",
    "show_bluetooth": "Capsule Bluetooth", "show_workspaces": "Espaces de travail",
    "show_title": "Fenêtre active", "show_clock": "Horloge", "show_volume": "Volume",
    "show_power": "Verrouillage", "dpms_seconds": "Extinction de l’écran (s)",
    "lock_seconds": "Verrouillage automatique (s)", "suspend_seconds": "Veille (s)",
    "lock_on_suspend": "Verrouiller à la veille", "inhibit_when_fullscreen": "Suspendre en plein écran",
    "pam_service": "Service d’authentification", "background_dim": "Assombrissement",
    "profile": "Profil des effets", "glass_tint": "Teinte du verre", "menu_opacity": "Opacité du menu",
    "launcher_opacity": "Opacité du lanceur", "notification_opacity": "Opacité des notifications",
    "lock_opacity": "Opacité du verrouillage", "primary": "Écran principal",
}


CHOICES = {
    ("core", "backend"): ("auto", "drm", "winit"),
    ("core", "layout"): ("floating", "tiling"),
    ("core", "focus_policy"): ("click", "sloppy"),
    ("input", "accel_profile"): ("adaptive", "flat", "none"),
    ("decoration", "mode"): ("server", "client"),
    ("notifications", "position"): ("top-right", "top-left", "bottom-right", "bottom-left"),
    ("effects", "profile"): ("lite", "balanced", "advanced"),
}


LIMITS = {
    ("core", "workspaces"): (1, 32), ("core", "window_gap"): (0, 256),
    ("input", "pointer_speed"): (-1, 1), ("input", "repeat_rate"): (1, 200),
    ("decoration", "titlebar_height"): (0, 128), ("decoration", "border_width"): (0, 32),
    ("decoration", "corner_radius"): (0, 64), ("decoration", "window_opacity"): (.25, 1),
    ("theme", "font_size"): (6, 72), ("theme", "cursor_size"): (8, 128),
    ("launcher", "width"): (320, 2048), ("launcher", "max_results"): (1, 64),
    ("notifications", "width"): (200, 1024), ("bar", "height"): (20, 64),
    ("bar", "margin"): (0, 64), ("lock", "background_dim"): (0, 1),
}


EFFECT_LABELS = {
    "none": "Aucune", "fade": "Fondu", "zoom": "Zoom", "glide": "Glissement doux",
    "pop": "Rebond", "slide": "Glissement", "burn": "Dissipation", "cube": "Cube",
}


ADMIN_KEYS = {("core", "backend"), ("lock", "pam_service")}
RECONNECT_INPUT = {"natural_scroll", "tap_to_click", "left_handed", "pointer_speed", "accel_profile"}
PLANNED = {
    ("core", "layout"), ("core", "mod_key"), ("launcher", "keybind"),
    ("decoration", "titlebar"), ("decoration", "titlebar_height"), ("decoration", "button_style"),
    ("theme", "smooth_transitions"), ("theme", "icon_theme"), ("effects", "profile"),
}


def value_at(config, section, key):
    current = config[section]
    for part in key.split("."):
        current = current[part]
    return current


def reconnect_required(changes):
    return ("displays" in changes or "backend" in changes.get("core", {})
            or bool(RECONNECT_INPUT & changes.get("input", {}).keys()))

def margins(widget, value):
    widget.set_margin_top(value)
    widget.set_margin_bottom(value)
    widget.set_margin_start(value)
    widget.set_margin_end(value)


class AppearanceWindow(Gtk.ApplicationWindow):
    def __init__(self, application):
        super().__init__(application=application, title="BubbleSettings",
                         default_width=960, default_height=650)
        self.controls = {}
        self.revision = 0
        self.pending = 0
        self.preview_running = False
        self.saving = False
        self.motion_source = 0
        self.preview_palette = None
        self.syncing = False
        self.closed = False
        self.worker = ThreadPoolExecutor(max_workers=1, thread_name_prefix="appearance")
        self.initial = None

        Gtk.Settings.get_for_display(self.get_display()).set_property(
            "gtk-application-prefer-dark-theme", True)
        stylesheet = Gtk.CssProvider()
        stylesheet.load_from_string(STYLE)
        Gtk.StyleContext.add_provider_for_display(
            self.get_display(), stylesheet, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        self.swatch_css = Gtk.CssProvider()
        Gtk.StyleContext.add_provider_for_display(
            self.get_display(), self.swatch_css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        self.glass_css = Gtk.CssProvider()
        Gtk.StyleContext.add_provider_for_display(
            self.get_display(), self.glass_css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION + 1)

        header = Gtk.HeaderBar()
        header.set_title_widget(text("BubbleSettings", "toolbar-title"))
        self.cancel = Gtk.Button(label="Annuler", tooltip_text="Annuler les modifications", sensitive=False)
        self.cancel.connect("clicked", lambda _: self.restore())
        self.apply = Gtk.Button(label="Appliquer", sensitive=False)
        self.apply.add_css_class("suggested-action")
        self.apply.connect("clicked", self.apply_changes)
        header.pack_end(self.apply)
        header.pack_end(self.cancel)
        self.set_titlebar(header)
        self.connect("close-request", self.closing)

        layout = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        self.set_child(layout)
        self.tabs = Gtk.Stack(hhomogeneous=False, vhomogeneous=False)
        switcher = Gtk.StackSwitcher(stack=self.tabs, halign=Gtk.Align.START)
        switcher.set_margin_start(18)
        switcher.set_margin_top(7)
        switcher.set_margin_bottom(7)
        layout.append(switcher)
        layout.append(Gtk.Separator())
        content = Gtk.Box()
        layout.append(content)
        content.set_vexpand(True)

        left = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, width_request=322)
        left.add_css_class("settings-pane")
        content.append(left)
        self.settings = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        margins(self.settings, 18)
        left.set_child(self.tabs)
        self.tabs.connect("notify::visible-child-name", lambda *_: left.get_vadjustment().set_value(0))
        self.tabs.add_titled(self.settings, "appearance", "Apparence")
        self.build_controls()
        self.editing_pages = [self.settings]

        right = Gtk.ScrolledWindow(hscrollbar_policy=Gtk.PolicyType.NEVER, hexpand=True)
        content.append(right)
        self.previews = Gtk.Stack(hhomogeneous=False, vhomogeneous=False)
        right.set_child(self.previews)
        preview = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=13)
        margins(preview, 20)
        self.previews.add_named(preview, "desktop")
        preview.append(text("Aperçu du bureau", "preview-title"))
        self.picture = Gtk.Picture(content_fit=Gtk.ContentFit.CONTAIN,
                                   alternative_text="Aperçu du fond et des fenêtres BubbleWM")
        self.picture.set_can_shrink(True)
        self.picture.set_size_request(320, 225)
        self.picture.add_css_class("preview-image")
        frame = Gtk.Box()
        frame.add_css_class("preview-frame")
        frame.append(self.picture)
        self.picture.set_hexpand(True)
        preview.append(frame)

        self.summary = text("", "help-text")
        self.summary.set_wrap(True)
        preview.append(self.summary)
        swatches = Gtk.Box(spacing=12, homogeneous=True)
        self.swatches = {}
        for role, label in (("accent", "Accent"), ("surface", "Surface"), ("background", "Fond")):
            line = Gtk.Box(spacing=8)
            chip = Gtk.Box()
            chip.add_css_class("swatch")
            chip.add_css_class("swatch-" + role)
            chip.set_size_request(26, 26)
            line.append(chip)
            group = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
            group.append(text(label))
            self.swatches[role] = text("", "help-text")
            group.append(self.swatches[role])
            line.append(group)
            swatches.append(line)
        preview.append(swatches)

        metrics = Gtk.Box(spacing=7, homogeneous=True)
        self.metrics = {}
        for role, label in (("surface", "Texte / surface"), ("background", "Texte / fond"),
                            ("accent", "Texte / accent")):
            tile = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
            tile.add_css_class("metric")
            tile.append(text(label, "help-text"))
            self.metrics[role] = text("—")
            tile.append(self.metrics[role])
            metrics.append(tile)
        preview.append(metrics)

        self.status = text("", "help-text")
        self.status.set_wrap(True)
        self.status.set_selectable(True)
        margins(self.status, 10)
        layout.append(self.status)

        try:
            context = cli("get", family="settings")
            self.initial = context["config"]
            self.managed = context["managed"]
        except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
            self.settings.set_sensitive(False)
            self.status.set_text(f"Impossible de lire les préférences. {error}")
            return
        appearance = self.settings
        self.build_animation_tab()
        self.build_icon_tab()
        self.build_advanced_tab()
        self.settings = appearance
        self.tabs.connect("notify::visible-child-name", self.select_preview)
        self.restore()

    def page(self, name, title):
        self.settings = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        margins(self.settings, 18)
        self.editing_pages.append(self.settings)
        self.tabs.add_titled(self.settings, name, title)

    def build_animation_tab(self):
        self.page("animations", "Animations")
        self.section("Transitions du bureau")
        self.toggle("effects", "animations", "Activer les animations")
        self.scale("effects", "animation_duration", "Durée (ms)", 0, 2000, 25, 0)
        self.select("effects", "animation_easing", "Accélération", (
            ("linear", "Linéaire"), ("ease-out", "Ralentissement"),
            ("ease-in-out", "Accélération douce"), ("back", "Rebond"), ("elastic", "Élastique"),
        ))
        choices = {
            "open_effect": ("Ouverture", ("none", "fade", "zoom", "glide", "pop", "slide")),
            "close_effect": ("Fermeture", ("none", "fade", "zoom", "glide", "burn", "slide")),
            "minimize_effect": ("Réduction", ("none", "fade", "zoom", "glide")),
            "workspace_effect": ("Changement d’espace", ("none", "fade", "zoom", "slide", "cube")),
        }
        for key, (label, effects) in choices.items():
            self.select("effects", key, label, tuple((effect, EFFECT_LABELS[effect]) for effect in effects))
        self.toggle("effects", "wobbly", "Oscillation pendant les transitions")
        self.toggle("effects", "workspace_cube", "Transition cube")
        info = text("Les transitions s’appliquent aux fenêtres après enregistrement.", "help-text")
        info.set_wrap(True)
        self.settings.append(info)

        preview = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=13)
        margins(preview, 20)
        preview.append(text("Aperçu des transitions", "preview-title"))
        tools = Gtk.Box(spacing=8)
        self.motion_kinds = ("open", "close", "minimize", "workspace")
        self.motion_kind = Gtk.DropDown.new_from_strings(
            ("Ouverture", "Fermeture", "Réduction", "Changement d’espace"))
        tools.append(self.motion_kind)
        play = Gtk.Button(label="Lire l’animation")
        play.connect("clicked", self.play_motion)
        tools.append(play)
        preview.append(tools)
        self.motion_picture = Gtk.Picture(content_fit=Gtk.ContentFit.CONTAIN,
                                           alternative_text="Animation d’une fenêtre")
        self.motion_picture.set_size_request(320, 225)
        preview.append(self.motion_picture)
        self.motion_status = text("", "help-text")
        self.motion_status.set_wrap(True)
        preview.append(self.motion_status)
        self.previews.add_named(preview, "motion")

    def show_motion_frame(self, palette, transform):
        image = GLib.Bytes.new(motion_frame(palette, transform))
        texture = Gdk.MemoryTexture.new(576, 325, Gdk.MemoryFormat.R8G8B8, image, 576 * 3)
        self.motion_picture.set_paintable(texture)

    def play_motion(self, button):
        if self.preview_palette is None:
            return
        button.set_sensitive(False)
        kind = self.motion_kinds[self.motion_kind.get_selected()]
        draft = {"effects": self.values()["effects"]}
        task = self.worker.submit(cli, "motion", draft, "appearance", (kind,))
        task.add_done_callback(lambda result: GLib.idle_add(self.run_motion, button, result))

    def run_motion(self, button, task):
        button.set_sensitive(True)
        if self.closed or self.tabs.get_visible_child_name() != "animations":
            return GLib.SOURCE_REMOVE
        try:
            timeline = task.result()
        except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
            self.motion_status.set_text(f"Aperçu indisponible. {error}")
            return GLib.SOURCE_REMOVE
        if self.motion_source:
            GLib.source_remove(self.motion_source)
            self.motion_source = 0
        frames, duration = timeline["frames"], timeline["duration"]
        palette = self.preview_palette
        self.motion_status.set_text("" if duration else "Cette transition est désactivée.")
        if not duration:
            self.show_motion_frame(palette, (1, 1, 0, 0))
            return GLib.SOURCE_REMOVE
        start = time.monotonic()

        def advance():
            progress = min(1, (time.monotonic() - start) * 1000 / duration)
            self.show_motion_frame(palette, frames[round(progress * (len(frames) - 1))])
            if progress == 1:
                self.motion_source = 0
                return GLib.SOURCE_REMOVE
            return GLib.SOURCE_CONTINUE

        advance()
        self.motion_source = GLib.timeout_add(16, advance)
        return GLib.SOURCE_REMOVE

    def build_icon_tab(self):
        self.page("icons", "Icônes")
        self.section("Curseur")
        self.add_value("theme", "cursor_theme", self.initial["theme"]["cursor_theme"])
        self.add_value("theme", "cursor_size", self.initial["theme"]["cursor_size"])
        info = text("Le thème bubble adapte le curseur à la palette BubbleColor.", "help-text")
        info.set_wrap(True)
        self.settings.append(info)

        gallery = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        margins(gallery, 20)
        gallery.append(text("Icônes BubbleWM", "preview-title"))
        self.icons_picture = Gtk.Picture(content_fit=Gtk.ContentFit.CONTAIN,
                                         alternative_text="Catalogue des icônes BubbleWM")
        self.icons_picture.set_hexpand(True)
        self.icons_picture.set_size_request(320, 550)
        gallery.append(self.icons_picture)
        self.previews.add_named(gallery, "icons")

    def select_preview(self, *_):
        page = self.tabs.get_visible_child_name()
        self.previews.set_visible_child_name({"icons": "icons", "animations": "motion"}.get(page, "desktop"))
        if page != "animations" and self.motion_source:
            GLib.source_remove(self.motion_source)
            self.motion_source = 0
        self.changed()

    def build_advanced_tab(self):
        self.page("advanced", "Autres réglages")
        search = Gtk.SearchEntry(placeholder_text="Rechercher un réglage")
        self.settings.append(search)
        groups = []
        for section, title in GROUPS.items():
            parent = self.settings
            group = Gtk.Expander(label=title)
            rows = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=9)
            margins(rows, 8)
            self.settings = rows
            if section == "displays":
                self.build_display_options()
            else:
                for key, value in self.initial[section].items():
                    if (section, key) not in self.controls:
                        self.add_value(section, key, value)
            self.settings = parent
            if rows.get_first_child() is not None:
                group.set_child(rows)
                groups.append((section, group, rows))
                self.settings.append(group)

        def filter_options(entry):
            query = entry.get_text().casefold().strip()
            for section, group, rows in groups:
                any_visible = False
                row = rows.get_first_child()
                while row:
                    metadata = row.get_tooltip_text() or ""
                    visible = not query or query in f"{section} {group.get_label()} {metadata}".casefold()
                    row.set_visible(visible)
                    any_visible |= visible
                    row = row.get_next_sibling()
                group.set_visible(any_visible)
                if query:
                    group.set_expanded(any_visible)

        search.connect("search-changed", filter_options)

    def add_value(self, section, key, value):
        label = LABELS.get(key, key.replace("_", " ").capitalize())
        if (section, key) in ADMIN_KEYS and self.managed:
            widget = text(f"{value} · Système", "help-text")
            self.control(label, widget)
        elif (section, key) in PLANNED:
            widget = text("À venir", "help-text")
            self.control(label, widget)
        elif isinstance(value, bool):
            self.toggle(section, key, label)
        elif isinstance(value, (int, float)):
            decimal = isinstance(value, float)
            default_upper = 1 if decimal and "opacity" in key else 4_294_967_295
            lower, upper = LIMITS.get((section, key), (0, default_upper))
            widget = Gtk.SpinButton.new_with_range(lower, upper, .05 if decimal else 1)
            widget.set_digits(2 if decimal else 0)
            getter = widget.get_value if decimal else lambda: int(widget.get_value())
            self.register(section, key, label, widget, getter, widget.set_value, "value-changed")
        elif (section, key) in CHOICES and value in CHOICES[(section, key)]:
            self.select(section, key, label, tuple((choice, choice) for choice in CHOICES[(section, key)]))
        elif isinstance(value, str) and len(value) == 7 and value.startswith("#"):
            self.color(section, key, label)
        else:
            widget = Gtk.Entry(width_chars=12)
            self.register(section, key, label, widget, widget.get_text, widget.set_text, "changed")

    def build_display_options(self):
        settings = self.initial["displays"]
        monitors = self.get_display().get_monitors()
        for i in range(monitors.get_n_items()):
            connector = monitors.get_item(i).get_connector()
            if connector and "." not in connector:
                settings["outputs"].setdefault(connector, {"scale": 1.0, "position": None})
        names = sorted(settings["outputs"])
        primary_names = sorted(set(names) | ({settings["primary"]} if settings["primary"] else set()))
        self.select("displays", "primary", "Écran principal",
                    ((None, "Automatique"),) + tuple((name, name) for name in primary_names))
        for name in names:
            self.section(name)
            self.scale("displays", f"outputs.{name}.scale", "Échelle", 1, 4, .05, 2)
            auto = Gtk.CheckButton(label="Auto")
            x = Gtk.SpinButton.new_with_range(-32768, 32768, 1)
            y = Gtk.SpinButton.new_with_range(-32768, 32768, 1)
            x.set_tooltip_text("Position X")
            y.set_tooltip_text("Position Y")
            for field in (x, y):
                field.set_width_chars(5)
            position = Gtk.Box(spacing=4)
            for field in (auto, x, y):
                position.append(field)

            def get(auto=auto, x=x, y=y):
                return None if auto.get_active() else [x.get_value_as_int(), y.get_value_as_int()]

            def set_value(value, auto=auto, x=x, y=y):
                auto.set_active(value is None)
                x.set_value((value or (0, 0))[0])
                y.set_value((value or (0, 0))[1])

            def on_auto(widget, x=x, y=y):
                for field in (x, y):
                    field.set_sensitive(not widget.get_active())
                self.changed()

            auto.connect("toggled", on_auto)
            for field in (x, y):
                field.connect("value-changed", self.changed)
            self.register("displays", f"outputs.{name}.position", "Position X / Y", position,
                          get, set_value, None)

    def section(self, title):
        label = text(title, "section-title")
        label.set_margin_top(8)
        self.settings.append(label)

    def control(self, label, widget):
        row = Gtk.Box(spacing=8)
        caption = text(label, "row-title")
        caption.set_hexpand(True)
        caption.set_wrap(True)
        row.append(caption)
        row.set_tooltip_text(label)
        widget.set_valign(Gtk.Align.CENTER)
        widget.set_tooltip_text(label)
        row.append(widget)
        self.settings.append(row)

    def register(self, section, key, label, widget, getter, setter, signal):
        self.control(label, widget)
        self.controls[(section, key)] = (getter, setter, widget)
        if signal:
            widget.connect(signal, self.changed)

    def toggle(self, section, key, label):
        widget = Gtk.Switch()
        self.register(section, key, label, widget,
                      widget.get_active, widget.set_active, "notify::active")

    def select(self, section, key, label, options):
        keys, labels = zip(*options)
        widget = Gtk.DropDown.new_from_strings(labels)
        self.register(section, key, label, widget, lambda: keys[widget.get_selected()],
                      lambda value: widget.set_selected(keys.index(value)), "notify::selected")

    def scale(self, section, key, label, low, high, step, digits):
        widget = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, low, high, step)
        widget.set_size_request(113, -1)
        widget.set_draw_value(True)
        widget.set_digits(digits)
        getter = widget.get_value if digits else lambda: round(widget.get_value())
        self.register(section, key, label, widget, getter, widget.set_value, "value-changed")

    def color(self, section, key, label):
        widget = Gtk.ColorDialogButton(dialog=Gtk.ColorDialog(title=label, with_alpha=False))

        def get():
            color = widget.get_rgba()
            return "#{:02x}{:02x}{:02x}".format(*(round(value * 255)
                                                  for value in (color.red, color.green, color.blue)))

        def set_value(value):
            rgba = Gdk.RGBA()
            rgba.parse(value)
            widget.set_rgba(rgba)

        self.register(section, key, label, widget, get, set_value, "notify::rgba")

    def build_controls(self):
        self.section("Fond d’écran")
        self.toggle("wallpaper", "enabled", "Afficher une image")
        self.path = Gtk.Entry(hexpand=True, placeholder_text="Chemin de l’image")
        browse = Gtk.Button(icon_name="document-open-symbolic", tooltip_text="Choisir une image")
        browse.connect("clicked", self.pick_wallpaper)
        choice = Gtk.Box(spacing=6)
        choice.append(self.path)
        choice.append(browse)
        self.settings.append(choice)
        self.controls[("wallpaper", "path")] = (self.path.get_text, self.path.set_text, choice)
        self.path.connect("changed", self.changed)
        self.select("wallpaper", "mode", "Ajustement", (
            ("fill", "Remplir"), ("fit", "Ajuster"), ("stretch", "Étirer"),
            ("center", "Centrer"), ("tile", "Mosaïque"),
        ))
        self.color("wallpaper", "color", "Couleur de fond")

        self.section("BubbleColor")
        self.select("theme", "source", "Palette", (("wallpaper", "Adaptative"), ("manual", "Manuelle")))
        self.select("theme", "palette_mode", "Mode", (("dark", "Sombre"), ("light", "Clair")))
        self.select("theme", "palette_style", "Style", (
            ("balanced", "Équilibré"), ("vivid", "Vif"), ("muted", "Doux"),
        ))
        self.toggle("theme", "automatic_contrast", "Contraste personnalisé")
        self.scale("theme", "contrast_target", "Contraste cible", 4.5, 7, .1, 1)
        self.color("theme", "accent", "Accent manuel")
        self.color("theme", "background", "Fond de la palette")
        self.color("theme", "foreground", "Texte manuel")

        self.section("Effets")
        self.toggle("effects", "enabled", "Activer les effets")
        self.toggle("effects", "blur", "Flou")
        self.scale("effects", "blur_strength", "Intensité du flou", 0, 16, .5, 1)
        self.toggle("effects", "transparency", "Transparence")
        self.scale("effects", "glass_brightness", "Clarté du verre", 0, 1, .05, 2)
        self.scale("effects", "bar_opacity", "Opacité du verre", 0, 1, .05, 2)
        self.toggle("effects", "shadows", "Ombres")
        self.toggle("effects", "glow", "Halo de la fenêtre active")

    def pick_wallpaper(self, _):
        dialog = Gtk.FileDialog(title="Choisir un fond d’écran")
        images = Gtk.FileFilter()
        images.set_name("Images PNG et JPEG")
        for ext in ("png", "jpg", "jpeg"):
            images.add_suffix(ext)
        filters = Gio.ListStore.new(Gtk.FileFilter)
        filters.append(images)
        dialog.set_filters(filters)
        dialog.open(self, None, self.wallpaper_chosen)

    def wallpaper_chosen(self, dialog, result):
        try:
            path = dialog.open_finish(result).get_path()
            if path:
                self.path.set_text(path)
        except GLib.Error as error:
            if not error.matches(Gtk.dialog_error_quark(), Gtk.DialogError.DISMISSED):
                self.status.set_text(error.message)

    def values(self, changes_only=False):
        values = {}
        for (section, key), (getter, _, _) in self.controls.items():
            current = getter()
            previous = value_at(self.initial, section, key)
            same = (current.lower() == previous.lower() if isinstance(current, str) and
                    isinstance(previous, str) and current.startswith("#") else current == previous)
            if isinstance(current, float):
                same = abs(current - previous) < 0.0001
            if not changes_only or not same:
                values.setdefault(section, {})[key] = current
        return values

    def restore(self):
        if self.initial is None:
            return
        self.syncing = True
        for (section, key), (_, setter, _) in self.controls.items():
            setter(value_at(self.initial, section, key))
        self.syncing = False
        self.status.set_text("")
        self.changed()

    def changed(self, *_):
        if self.syncing or self.initial is None or self.closed:
            return
        controls = self.controls

        def value(section, key):
            return controls[(section, key)][0]()

        adapt = value("theme", "source") == "wallpaper" and value("wallpaper", "enabled")
        for key in ("palette_mode", "palette_style", "automatic_contrast", "contrast_target"):
            controls[("theme", key)][2].get_parent().set_visible(adapt)
        controls[("theme", "contrast_target")][2].set_sensitive(value("theme", "automatic_contrast"))
        for key in ("accent", "background", "foreground"):
            controls[("theme", key)][2].get_parent().set_visible(not adapt)
        effects = value("effects", "enabled")
        for key in ("blur", "transparency", "shadows", "glow"):
            controls[("effects", key)][2].set_sensitive(effects)
        controls[("effects", "blur_strength")][2].set_sensitive(effects and value("effects", "blur"))
        controls[("effects", "bar_opacity")][2].set_sensitive(effects and value("effects", "transparency"))
        dirty = bool(self.values(changes_only=True))
        self.apply.set_sensitive(dirty and not self.saving)
        self.cancel.set_sensitive(dirty and not self.saving)
        self.revision += 1
        if not self.pending:
            self.pending = GLib.timeout_add(120, self.start_preview)

    def start_preview(self):
        if self.preview_running:
            return GLib.SOURCE_CONTINUE
        self.pending = 0
        self.preview_running = True
        generation = self.revision
        gallery = self.tabs.get_visible_child_name() == "icons"

        def build(settings):
            image, palette = make_preview(settings)
            icons = icon_catalogue(palette["surface"], palette["accent"], palette["text"]) if gallery else None
            return image, palette, icons

        task = self.worker.submit(build, self.values())
        task.add_done_callback(lambda result: GLib.idle_add(self.show_preview, generation, result))
        return GLib.SOURCE_REMOVE

    def show_preview(self, generation, task):
        self.preview_running = False
        if self.closed or generation != self.revision:
            return GLib.SOURCE_REMOVE
        try:
            image, palette, icons = task.result()
            self.picture.set_paintable(Gdk.Texture.new_from_bytes(GLib.Bytes.new(image)))
            if icons:
                self.icons_picture.set_paintable(Gdk.Texture.new_from_bytes(GLib.Bytes.new(icons)))
            self.preview_palette = palette
            if not self.motion_source and self.tabs.get_visible_child_name() == "animations":
                self.show_motion_frame(palette, (1, 1, 0, 0))
        except (OSError, ValueError, RuntimeError, GLib.Error, subprocess.TimeoutExpired) as error:
            self.summary.set_text(f"Aperçu indisponible. {error}")
            return GLib.SOURCE_REMOVE
        if palette["adaptive"]:
            self.summary.set_text("Palette BubbleColor calculée à partir du fond.")
        elif palette.get("warning"):
            self.summary.set_text("Image indisponible. L’aperçu utilise la palette manuelle.")
        else:
            self.summary.set_text("Palette manuelle.")
        self.swatch_css.load_from_string("\n".join(
            f".swatch-{role} {{ background: {palette[role]}; }}" for role in self.swatches))
        self.style_window(palette)
        for role, label in self.swatches.items():
            label.set_text(palette[role])
        for role, label in self.metrics.items():
            ratio = palette["contrast"][role]
            label.set_text(f"{ratio:.2f} : 1")
            label.remove_css_class("warning-text")
            label.remove_css_class("success-text")
            label.add_css_class("success-text" if ratio >= palette["target"] else "warning-text")
            label.set_tooltip_text(f"Cible {palette['target']:.1f} : 1")
        return GLib.SOURCE_REMOVE

    def style_window(self, palette):
        effect = self.values()["effects"]
        red, green, blue = (int(palette["glass"][i:i+2], 16) for i in (1, 3, 5))
        translucent = effect["enabled"] and effect["transparency"]
        # BubbleWM supplies the blurred scene under the client's transparent
        # pixels. Keep the controls readable on top of that scene.
        opacity = effect["bar_opacity"] if translucent else 1
        glass = f"rgba({red}, {green}, {blue}, {opacity})"
        ink = palette["glass_text"]
        edge = palette["glass_border"]
        self.glass_css.load_from_string(f"""
            window {{ background: {glass}; color: {ink}; }}
            headerbar, .settings-pane {{ background: transparent; color: {ink}; }}
            headerbar {{ border-bottom: 1px solid {edge}; }}
            .settings-pane {{ border-right: 1px solid {edge}; }}
            .preview-title, .row-title, .help-text, .section-title {{ color: {ink}; }}
            .preview-frame {{ background: {palette["background"]}; border-color: {edge}; }}
            .swatch {{ border-color: {palette["outline"]}; }}
            .metric {{ background: {palette["surface"]}; color: {palette["text"]}; }}
            .metric .help-text {{ color: {palette["text"]}; }}
            .metric .warning-text {{ color: {palette["warning_color"]}; }}
            .metric .success-text {{ color: {palette["success"]}; }}
            button, entry, spinbutton {{
                background: {palette["surface_elevated"]};
                color: {palette["text"]};
                border-color: {palette["outline_variant"]};
            }}
            button:hover, button:checked {{ background: {palette["surface_variant"]}; }}
            button.suggested-action, switch:checked {{
                background: {palette["accent"]};
                color: {palette["accent_text"]};
            }}
            button:disabled {{ opacity: .58; }}
        """)

    def apply_changes(self, _):
        changed = self.values(changes_only=True)
        if not changed:
            return
        path = changed.get("wallpaper", {}).get("path")
        if path and not Path(path).is_absolute():
            self.status.set_text("Choisis un chemin absolu pour le fond d’écran.")
            return
        self.saving = True
        for page in self.editing_pages:
            page.set_sensitive(False)
        self.apply.set_sensitive(False)
        self.cancel.set_sensitive(False)
        self.status.set_text("Application des préférences…")
        task = self.worker.submit(cli, "save", changed, "settings")
        task.add_done_callback(lambda result: GLib.idle_add(self.finish_save, changed, result))

    def finish_save(self, changed, task):
        if self.closed:
            return GLib.SOURCE_REMOVE
        try:
            response = task.result()
            for section, values in changed.items():
                for path, value in values.items():
                    fields = path.split(".")
                    parent = self.initial[section]
                    for field in fields[:-1]:
                        parent = parent[field]
                    parent[fields[-1]] = value
            if response["applied"]:
                message = ("Préférences enregistrées. Les réglages d’affichage et d’entrée modifiés "
                           "seront pris en compte à la prochaine connexion."
                           if reconnect_required(changed) else "Préférences enregistrées et appliquées.")
                self.status.set_text(message)
            else:
                self.status.set_text("Préférences enregistrées. " + response["message"])
        except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
            self.status.set_text(f"Enregistrement impossible. {error}")
        self.saving = False
        for page in self.editing_pages:
            page.set_sensitive(True)
        self.changed()
        return GLib.SOURCE_REMOVE

    def closing(self, _):
        self.closed = True
        if self.pending:
            GLib.source_remove(self.pending)
        if self.motion_source:
            GLib.source_remove(self.motion_source)
        self.worker.shutdown(wait=False, cancel_futures=True)
        return False


class Settings(Gtk.Application):
    def __init__(self):
        super().__init__(application_id="io.github.ruraam.BubbleSettings",
                         flags=Gio.ApplicationFlags.HANDLES_COMMAND_LINE)

    def do_command_line(self, command):
        self.activate()
        if "--animations" in command.get_arguments():
            self.get_windows()[0].tabs.set_visible_child_name("animations")
        return 0

    def do_activate(self):
        windows = self.get_windows()
        window = windows[0] if windows else AppearanceWindow(self)
        window.present()


if __name__ == "__main__":
    sys.exit(Settings().run(sys.argv))
