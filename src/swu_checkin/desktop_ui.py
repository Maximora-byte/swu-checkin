"""Shared, responsive Tk views for the Windows and macOS clients."""

from __future__ import annotations

import sys
import tkinter as tk
from functools import partial
from importlib.resources import files
from tkinter import ttk
from typing import TYPE_CHECKING, Any

from .time_utils import now_shanghai

if TYPE_CHECKING:
    from .desktop import DesktopApp


LIGHT = {
    "background": "#F5F7FA",
    "card": "#FFFFFF",
    "text": "#15283E",
    "muted": "#475D73",
    "primary": "#0056AF",
    "on_primary": "#FFFFFF",
    "primary_active": "#00478F",
    "secondary": "#E2ECF9",
    "secondary_active": "#CCDEF8",
    "border": "#CCD7E5",
    "caution_bg": "#FFF0CF",
    "caution_text": "#704500",
    "caution_active": "#F5DFAB",
    "disabled_text": "#526478",
    "log_bg": "#F2F5FA",
    "hero": "#DFEDFC",
    "hero_line": "#C5DCF5",
    "well": "#F0F4F8",
    "ink": "#142B47",
    "success": "#186545",
    "error": "#9C303E",
}
DARK = {
    "background": "#111923",
    "card": "#1C2937",
    "text": "#F1F5FB",
    "muted": "#BAC9D9",
    "primary": "#ABCEFF",
    "on_primary": "#102C4D",
    "primary_active": "#CADFFF",
    "secondary": "#263D56",
    "secondary_active": "#345172",
    "border": "#354658",
    "caution_bg": "#503E22",
    "caution_text": "#FFE4A8",
    "caution_active": "#654D28",
    "disabled_text": "#A9B9CC",
    "log_bg": "#16212E",
    "hero": "#20384C",
    "hero_line": "#34566F",
    "well": "#23303F",
    "ink": "#EFF5FF",
    "success": "#8CDEB3",
    "error": "#FFB5BC",
}


def system_is_dark(root: tk.Tk) -> bool:
    if sys.platform == "win32":
        import winreg

        try:
            with winreg.OpenKey(
                winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
            ) as key:
                return winreg.QueryValueEx(key, "AppsUseLightTheme")[0] == 0
        except OSError:
            return False
    if sys.platform == "darwin":
        try:
            return root.tk.getboolean(root.tk.call("tk::unsupported::MacWindowStyle", "isdark", root._w))
        except tk.TclError:
            return False
    return False


def _apply_styles(style: Any, family: str, palette: dict[str, str], root: tk.Tk) -> list[Any]:
    """Cross-platform ttk styling; ``clam`` honours colours on Windows and macOS alike."""

    style.theme_use("clam")
    base = (family, 10)
    style.configure(".", font=base, background=palette["background"], foreground=palette["text"])
    style.configure("Page.TFrame", background=palette["background"])
    style.configure("Card.TFrame", background=palette["card"])

    from PIL import Image, ImageDraw, ImageTk

    # Nine-slice images keep corners smooth while leaving the real ttk button,
    # including keyboard focus, hit testing and accessibility, in control.
    images = []
    inset = max(7, round(root.winfo_fpixels("1p") * 6))

    def patch(fill: str, surround: str, focus: bool = False) -> Any:
        size = inset * 2 + 3
        hi = size * 3
        img = Image.new("RGBA", (hi, hi), surround)
        draw = ImageDraw.Draw(img)
        draw.rounded_rectangle((0, 0, hi - 1, hi - 1), radius=inset * 3, fill=fill)
        if focus:
            draw.rounded_rectangle(
                (6, 6, hi - 7, hi - 7),
                radius=max(3, inset * 3 - 6),
                outline=palette["on_primary"] if fill == palette["primary"] else palette["primary"],
                width=4,
            )
        photo = ImageTk.PhotoImage(img.resize((size, size), Image.Resampling.LANCZOS), master=root)
        images.append(photo)
        return photo

    def button(name: str, background: str, foreground: str, active: str, surround: str) -> None:
        element = "Campus." + name.split(".")[0] + ".face"
        style.element_create(
            element,
            "image",
            patch(background, surround),
            ("disabled", patch(palette["well"], surround)),
            ("pressed", patch(active, surround)),
            ("focus", patch(background, surround, True)),
            ("active", patch(active, surround)),
            border=inset,
            sticky="nsew",
        )
        style.layout(
            name,
            [
                (
                    element,
                    {
                        "sticky": "nsew",
                        "children": [
                            ("Button.padding", {"sticky": "nsew", "children": [("Button.label", {"sticky": "nsew"})]})
                        ],
                    },
                )
            ],
        )
        style.configure(name, foreground=foreground, anchor="center", font=(family, 10, "bold"), padding=(14, 7))
        style.map(name, foreground=[("disabled", palette["disabled_text"])])

    button("Primary.TButton", palette["primary"], palette["on_primary"], palette["primary_active"], palette["hero"])
    button("Save.TButton", palette["primary"], palette["on_primary"], palette["primary_active"], palette["card"])
    button("Secondary.TButton", palette["well"], palette["primary"], palette["secondary_active"], palette["card"])
    button("Hero.TButton", palette["hero"], palette["primary"], palette["hero_line"], palette["hero"])
    button("Nav.TButton", palette["card"], palette["muted"], palette["well"], palette["card"])
    button("Selected.TButton", palette["secondary"], palette["primary"], palette["secondary_active"], palette["card"])
    for nav_style in ("Nav.TButton", "Selected.TButton"):
        style.configure(nav_style, anchor="w", padding=(14, 9))
    style.configure(
        "Field.TEntry",
        fieldbackground=palette["card"],
        foreground=palette["text"],
        bordercolor=palette["border"],
        lightcolor=palette["border"],
        darkcolor=palette["border"],
        insertcolor=palette["text"],
        padding=(12, 8),
    )
    style.map(
        "Field.TEntry",
        bordercolor=[("focus", palette["primary"])],
        lightcolor=[("focus", palette["primary"])],
        fieldbackground=[("disabled", palette["log_bg"])],
    )
    for name in ("Card.TRadiobutton", "Card.TCheckbutton"):
        style.configure(name, background=palette["card"], foreground=palette["text"], font=base)
        style.map(
            name,
            background=[("active", palette["card"])],
            foreground=[("disabled", palette["disabled_text"])],
            indicatorcolor=[("selected", palette["primary"]), ("disabled", palette["secondary"])],
        )
    style.configure(
        "Vertical.TScrollbar",
        background=palette["secondary"],
        troughcolor=palette["log_bg"],
        bordercolor=palette["log_bg"],
        arrowcolor=palette["muted"],
        lightcolor=palette["secondary"],
        darkcolor=palette["secondary"],
    )
    return images


def glyph(root: tk.Tk, name: str, color: str, points: int = 14) -> Any:
    """Render a small line icon at the active monitor's text scaling."""
    from PIL import Image, ImageDraw, ImageTk

    image = Image.new("RGBA", (48, 48))
    draw = ImageDraw.Draw(image)
    if name == "home":
        for x, y in ((6, 6), (27, 6), (6, 27), (27, 27)):
            draw.rounded_rectangle((x, y, x + 14, y + 14), radius=3, outline=color, width=3)
    elif name == "account":
        draw.ellipse((16, 5, 32, 21), outline=color, width=3)
        draw.arc((7, 24, 41, 49), 180, 360, fill=color, width=3)
    elif name == "campus":
        draw.polygon(((5, 18), (24, 6), (43, 18)), outline=color, width=3)
        for x in (11, 20, 29, 37):
            draw.line((x, 22, x, 35), fill=color, width=3)
        draw.line((7, 39, 41, 39), fill=color, width=4)
    elif name == "lock":
        draw.arc((13, 5, 35, 32), 180, 360, fill=color, width=4)
        draw.rounded_rectangle((8, 20, 40, 41), radius=5, outline=color, width=3)
        draw.line((24, 27, 24, 34), fill=color, width=3)
    elif name == "calendar":
        draw.rounded_rectangle((6, 10, 42, 42), radius=5, outline=color, width=3)
        draw.line((6, 21, 42, 21), fill=color, width=3)
        for x in (15, 32):
            draw.line((x, 5, x, 16), fill=color, width=3)
    elif name == "settings":
        for x, y in ((16, 12), (31, 24), (18, 36)):
            draw.line((5, y, 43, y), fill=color, width=3)
            draw.ellipse((x - 4, y - 4, x + 4, y + 4), fill=color)
    else:
        draw.ellipse((4, 4, 44, 44), outline=color, width=3)
        if name == "success":
            draw.line(((12, 24), (21, 33), (36, 16)), fill=color, width=4)
        elif name == "error":
            draw.line((24, 12, 24, 27), fill=color, width=4)
            draw.ellipse((22, 32, 26, 36), fill=color)
        else:
            draw.line(((24, 11), (24, 24), (33, 28)), fill=color, width=3)
    side = max(14, round(root.winfo_fpixels("1p") * points))
    return ImageTk.PhotoImage(image.resize((side, side), Image.Resampling.LANCZOS), master=root)


def surface(parent: Any, fill: str, *, border: str | None = None, corners: int = 20) -> tuple[tk.Canvas, tk.Frame]:
    """A rounded surface with normal, keyboard-accessible Tk children."""
    frame = tk.Canvas(parent, background=parent.cget("background"), highlightthickness=0, width=1, height=1)
    inner = tk.Frame(frame, background=fill)
    inner.pack(fill="both", expand=True, padx=10, pady=10)

    def paint(event: Any) -> None:
        width, height = event.width - 1, event.height - 1
        radius = min(corners, width // 2, height // 2)
        frame.delete("surface")
        frame.create_polygon(
            radius,
            1,
            width - radius,
            1,
            width,
            1,
            width,
            radius,
            width,
            height - radius,
            width,
            height,
            width - radius,
            height,
            radius,
            height,
            1,
            height,
            1,
            height - radius,
            1,
            radius,
            1,
            1,
            smooth=True,
            splinesteps=12,
            fill=fill,
            outline=border or fill,
            tags="surface",
        )

    frame.bind("<Configure>", paint)
    return frame, inner


class DesktopView:
    def build_account(self, parent: Any) -> None:
        app = self.app
        self.account_form = tk.Frame(parent, bg=self.colors["background"])
        self.account_storage = tk.Frame(parent, bg=self.colors["background"])
        account = self.card(self.account_form, "登录信息", "account")
        account.columnconfigure(0, weight=1)
        row = 1
        for label, variable, hidden in (("学号 / 账号", app.username, False), ("密码", app.password, True)):
            ttk.Label(account, text=label, style="CardMuted.TLabel").grid(row=row, column=0, sticky="w")
            entry = ttk.Entry(account, textvariable=variable, show="•" if hidden else "", style="Field.TEntry")
            entry.grid(row=row + 1, column=0, sticky="ew", pady=(2, 8), ipady=1)
            app.controls.append(entry)
            row += 2
        storage = self.card(self.account_storage, "本机账号存储", "lock")
        account_buttons = ttk.Frame(storage, style="Card.TFrame")
        account_buttons.grid(row=2, column=0, sticky="ew", pady=(12, 0))
        account_actions = [("保存账号", app.save_credentials)]
        if app.presentation.explicit_credentials:
            account_actions += [("读取已存账号", app.load_credentials), ("清除已存账号…", app.delete_credentials)]
        account_buttons.columnconfigure((0, 1), weight=1, uniform="account")
        account_widgets = []
        for index, (text, command) in enumerate(account_actions):
            # Save spans the first row; macOS keychain actions share the second.
            button = ttk.Button(
                account_buttons,
                text=text,
                command=command,
                style="Save.TButton" if index == 0 else "Secondary.TButton",
            )
            if index == 0:
                button.grid(row=0, column=0, columnspan=2, sticky="ew")
            else:
                button.grid(row=1, column=index - 1, sticky="ew", pady=(6, 0), padx=(0, 3) if index == 1 else (3, 0))
            account_widgets.append(button)
            app.controls.append(button)
        if app.presentation.explicit_credentials:
            previous_compact = None

            def account_layout(event: Any) -> None:
                nonlocal previous_compact
                read, clear = account_widgets[1:]
                compact = event.width < read.winfo_reqwidth() + clear.winfo_reqwidth() + 12
                if previous_compact == compact:
                    return
                previous_compact = compact
                read.grid(row=1, column=0, columnspan=2 if compact else 1, padx=(0, 0 if compact else 3))
                clear.grid(
                    row=2 if compact else 1,
                    column=0 if compact else 1,
                    columnspan=2 if compact else 1,
                    padx=(0 if compact else 3, 0),
                )

            account_buttons.bind("<Configure>", account_layout)
        notice = ttk.Label(storage, text=app.presentation.credential_notice, style="CardMuted.TLabel", wraplength=360)
        notice.grid(row=1, column=0, sticky="w")
        storage.bind("<Configure>", partial(self.wrap, notice))

        feedback = ttk.Label(storage, textvariable=app.progress, style="CardStrong.TLabel", wraplength=340)
        feedback.grid(row=3, column=0, sticky="w", pady=(8, 0))
        storage.bind("<Configure>", partial(self.wrap, feedback), add="+")

    def build_settings(self, parent: Any) -> None:
        app = self.app
        if app.presentation.scheduling:
            self.scheduler = tk.Frame(parent, bg=self.colors["background"])
            schedule = self.card(self.scheduler, "每日计划任务", "calendar")
            modes = ttk.Frame(schedule, style="Card.TFrame")
            modes.grid(row=1, column=0, sticky="w")
            for text, mode in (("只读检测（不提交）", "probe"), ("自动签到（会提交）", "checkin")):
                control = ttk.Radiobutton(
                    modes, text=text, variable=app.schedule_mode, value=mode, style="Card.TRadiobutton"
                )
                control.pack(anchor="w", pady=2)
                app.controls.append(control)
                app.mode_controls.append(control)
            app.schedule_toggle = ttk.Checkbutton(
                schedule,
                text="启用每日计划任务",
                variable=app.schedule,
                command=app.change_schedule,
                style="Card.TCheckbutton",
            )
            app.schedule_toggle.grid(row=2, column=0, sticky="w", pady=(8, 0))
            app.controls.append(app.schedule_toggle)
            ttk.Label(schedule, textvariable=app.schedule_status, style="CardStrong.TLabel").grid(
                row=3, column=0, sticky="w", pady=(6, 0)
            )
            note = ttk.Label(
                schedule,
                text="北京时间每日 21:10、21:29、21:45 运行；电脑须开机联网且用户已登录，睡眠或关机时不保证运行。"
                "切换模式前请先关闭任务，再选择模式并重新启用。计划任务需要先保存账号。",
                style="CardMuted.TLabel",
                wraplength=430,
            )
            note.grid(row=4, column=0, sticky="w", pady=(6, 0))
            schedule.bind("<Configure>", partial(self.wrap, note))

        self.diagnostics = tk.Frame(parent, bg=self.colors["background"])
        tools = self.card(self.diagnostics, "诊断工具", "settings")
        for index, (label, action) in enumerate((("检测登录", app.diagnose), ("本地状态", app.local_status))):
            button = ttk.Button(tools, text=label, command=action, style="Secondary.TButton")
            button.grid(row=index + 1, column=0, sticky="w", pady=4)
            app.controls.append(button)
        feedback = ttk.Label(tools, textvariable=app.progress, style="CardMuted.TLabel", wraplength=340)
        feedback.grid(row=3, column=0, sticky="w")
        tools.bind("<Configure>", partial(self.wrap, feedback))
        self.history = tk.Frame(parent, bg=self.colors["background"])
        self.build_log(self.history)

    def build_log(self, parent: Any) -> None:
        app = self.app
        log = self.card(parent, "运行记录", "clock")
        log.columnconfigure(0, weight=1)
        log.rowconfigure(1, weight=1)
        app.output = tk.Text(
            log,
            height=6,
            wrap="word",
            width=20,
            state="disabled",
            font=(app.presentation.font_family, 10),
            background=self.colors["log_bg"],
            foreground=self.colors["text"],
            relief="flat",
            borderwidth=0,
            highlightthickness=0,
            padx=10,
            pady=8,
            spacing1=2,
            spacing3=2,
        )
        app.output.grid(row=1, column=0, sticky="nsew")
        scrollbar = ttk.Scrollbar(log, orient="vertical", command=app.output.yview)
        scrollbar.grid(row=1, column=1, sticky="ns")
        app.output.configure(yscrollcommand=scrollbar.set)

    def __init__(self, app: DesktopApp, *, dark: bool | None) -> None:
        self.app = app
        root = app.root
        self.colors = c = DARK if (system_is_dark(root) if dark is None else dark) else LIGHT
        self.family = family = app.presentation.font_family
        root.configure(bg=c["background"])
        style = ttk.Style(root)
        self.button_images = _apply_styles(style, family, c, root)
        for name, size, weight, color in (
            ("CardTitle", 13, "bold", "text"),
            ("CardStrong", 10, "bold", "text"),
            ("CardMuted", 10, "normal", "muted"),
        ):
            style.configure(name + ".TLabel", background=c["card"], foreground=c[color], font=(family, size, weight))
        self.shell = tk.Frame(root, bg=c["background"])
        self.shell.pack(fill="both", expand=True)
        self.nav = tk.Frame(self.shell, bg=c["card"], padx=14, pady=16)
        self.brand = tk.Frame(self.nav, bg=c["card"])
        from PIL import Image, ImageTk

        self.brand_icon = glyph(root, "campus", c["on_primary"], 19)
        try:
            with (
                files("swu_checkin").joinpath("assets", "app_icon.png").open("rb") as stream,
                Image.open(stream) as icon,
            ):
                side = max(22, round(root.winfo_fpixels("1p") * 20))
                self.brand_icon = ImageTk.PhotoImage(
                    icon.convert("RGBA").resize((side, side), Image.Resampling.LANCZOS), master=root
                )
                if sys.platform == "win32":
                    self.window_icon = ImageTk.PhotoImage(
                        icon.convert("RGBA").resize((64, 64), Image.Resampling.LANCZOS), master=root
                    )
                    root.iconphoto(True, self.window_icon)
        except (OSError, tk.TclError):
            pass
        self.brand_mark = tk.Label(self.brand, image=self.brand_icon, bg=c["card"], bd=0)
        self.brand_mark.pack(side="left")
        tk.Label(self.brand, text="西大查寝", font=(family, 14, "bold"), fg=c["ink"], bg=c["card"]).pack(
            side="left", padx=(8, 0)
        )
        self.brand.pack(anchor="w", padx=4, pady=(0, 26))
        self.nav_buttons = {}
        self.nav_icons = {key: glyph(root, key, c["primary"]) for key in ("home", "account", "settings")}
        self.status_icons = {
            tone: glyph(root, tone, c[tone], 13) for tone in ("primary", "caution_text", "error", "success")
        }
        self.section_icons = {
            name: glyph(root, name, c["primary"], 13) for name in ("account", "calendar", "clock", "settings", "lock")
        }
        self.titles = {"home": "今日概览", "account": "账号管理", "settings": "更多"}
        for key, label in (("home", "概览"), ("account", "账号"), ("settings", "更多")):
            button = ttk.Button(
                self.nav,
                text="  " + label,
                width=5,
                image=self.nav_icons[key],
                compound="left",
                style="Nav.TButton",
                command=partial(self.show_page, key),
            )
            self.nav_buttons[key] = button
        self.canvas = tk.Canvas(self.shell, background=c["background"], highlightthickness=0, borderwidth=0)
        self.scroll = ttk.Scrollbar(self.shell, orient="vertical", command=self.canvas.yview)
        self.canvas.configure(yscrollcommand=self.set_scroll)
        self.body = tk.Frame(self.canvas, bg=c["background"], padx=22, pady=20)
        self.window = self.canvas.create_window(0, 0, window=self.body, width=1, anchor="nw")
        self.canvas.bind("<Configure>", lambda e: self.canvas.itemconfigure(self.window, width=e.width))
        self.body.bind("<Configure>", lambda e: self.canvas.configure(scrollregion=self.canvas.bbox(self.window)))
        header = tk.Frame(self.body, bg=c["background"])
        header.pack(fill="x", pady=(0, 16))
        self.title = tk.Label(header, anchor="w", bg=c["background"], fg=c["ink"], font=(family, 21, "bold"))
        self.title.pack(side="left")
        self.date = tk.Label(header, bg=c["background"], fg=c["muted"], font=(family, 10))
        self.date.pack(side="right")
        self.pages = {key: tk.Frame(self.body, bg=c["background"]) for key in self.titles}
        self.build_home(self.pages["home"])
        self.build_account(self.pages["account"])
        self.build_settings(self.pages["settings"])
        self.wide: bool | None = None
        self.compact_nav = False
        self.page = ""
        self.layout(root.winfo_fpixels("1i") * 10)
        self.show_page("home")
        root.bind("<Configure>", lambda e: self.layout(e.width) if e.widget is root else None, add="+")
        root.bind("<MouseWheel>", self.mousewheel, add="+")
        root.bind("<FocusIn>", self.reveal_focus, add="+")
        root.bind("<Escape>", lambda _: self.show_page("home"), add="+")
        root.bind_class("TButton", "<Return>", lambda e: e.widget.invoke())

    def section_heading(self, parent: Any, title: str, icon: str) -> tk.Frame:
        c = self.colors
        row = tk.Frame(parent, bg=c["card"])
        tile = tk.Label(row, image=self.section_icons[icon], bg=c["well"], bd=0, padx=5, pady=5)
        tile.pack(side="left")
        tk.Label(row, text=title, font=(self.family, 12, "bold"), bg=c["card"], fg=c["ink"]).pack(
            side="left", padx=(9, 0)
        )
        return row

    def card(self, parent: Any, title: str, icon: str = "settings") -> ttk.Frame:
        c = self.colors
        outer, content = surface(parent, c["card"], border=c["border"])
        outer.pack(fill="both", expand=True)
        inner = ttk.Frame(content, style="Card.TFrame", padding=(9, 7))
        inner.pack(fill="both", expand=True)
        inner.columnconfigure(0, weight=1)
        self.section_heading(inner, title, icon).grid(row=0, column=0, sticky="w", pady=(0, 14))
        return inner

    def build_home(self, parent: Any) -> None:
        from PIL import Image

        app, c, family = self.app, self.colors, self.family
        self.hero_surface, self.hero = surface(parent, c["hero"], border=c["hero_line"], corners=32)
        self.hero.configure(padx=14, pady=13)
        self.hero_surface.grid(row=0, column=0, columnspan=2, sticky="ew", pady=(0, 16))
        self.scene_source = None
        try:
            resource = files("swu_checkin").joinpath("assets", "campus_scene.png")
            with resource.open("rb") as stream, Image.open(stream) as art:
                self.scene_source = art.convert("RGBA")
        except (FileNotFoundError, OSError):
            pass
        self.scene_size = (0, 0)
        self.scene = tk.Label(self.hero, bg=c["hero"], bd=0, padx=0, pady=0)
        self.hero_copy = tk.Frame(self.hero, bg=c["hero"])
        self.hero_copy.pack(fill="both", expand=True)
        self.state_label = tk.Label(
            self.hero_copy, text="  查寝状态", bg=c["hero"], fg=c["primary"], font=(family, 10, "bold"), compound="left"
        )
        self.state_label.pack(anchor="w")
        self.status = tk.Label(
            self.hero_copy, bg=c["hero"], fg=c["ink"], anchor="w", justify="left", font=(family, 26, "bold")
        )
        self.status.pack(anchor="w", pady=(5, 2))
        self.detail = tk.Label(self.hero_copy, bg=c["hero"], fg=c["muted"], justify="left", font=(family, 10))
        self.detail.pack(anchor="w")
        self.actions = tk.Frame(self.hero_copy, bg=c["hero"])
        self.actions.pack(fill="x", pady=(16, 0))
        self.primary = ttk.Button(self.actions, style="Primary.TButton")
        self.primary.pack(side="left")
        self.requery = ttk.Button(self.actions, text="重新查询", command=app.probe, style="Hero.TButton")
        self.actions.bind("<Configure>", lambda _: self.layout_actions())
        app.controls.extend((self.primary, self.requery))
        self.result_surface, self.last = surface(parent, c["card"], border=c["border"])
        self.last.configure(padx=9, pady=7)
        self.section_heading(self.last, "最近结果", "clock").pack(anchor="w")
        self.last_time = tk.StringVar(master=app.root, value="暂无查询记录")
        self.last_detail = tk.StringVar(master=app.root, value="查询或签到完成后在此显示。")
        last_time = tk.Label(
            self.last,
            textvariable=self.last_time,
            bg=c["card"],
            fg=c["ink"],
            font=(family, 15, "bold"),
            justify="left",
            anchor="w",
        )
        last_time.pack(anchor="w", pady=(16, 5))
        last_label = tk.Label(
            self.last, textvariable=self.last_detail, bg=c["card"], fg=c["muted"], font=(family, 10), justify="left"
        )
        last_label.pack(anchor="w", pady=(2, 4))
        self.summary = tk.Frame(parent, bg=c["background"])
        info = self.card(self.summary, "本机配置", "settings")
        self.account_summary = tk.StringVar(master=app.root)
        rows = [("校园账号", self.account_summary, "账号管理", "account")]
        if app.presentation.scheduling:
            rows.append(("计划任务", app.schedule_status, "计划设置", "settings"))
        self.shortcut_buttons = []
        for i, (label, value, link, page) in enumerate(rows, start=1):
            line = ttk.Frame(info, style="Card.TFrame")
            line.grid(row=i, column=0, sticky="ew", pady=(4, 7))
            line.columnconfigure(0, weight=1)
            ttk.Label(line, text=label, style="CardStrong.TLabel").grid(row=0, column=0, sticky="w")
            summary_label = ttk.Label(line, textvariable=value, style="CardMuted.TLabel")
            summary_label.grid(row=1, column=0, sticky="w")
            shortcut = ttk.Button(line, text=link, style="Secondary.TButton", command=partial(self.show_page, page))
            self.shortcut_buttons.append(shortcut)
        self.hero.bind("<Configure>", self.layout_hero)
        self.last.bind("<Configure>", partial(self.wrap, last_label))
        self.last.bind("<Configure>", partial(self.wrap, last_time), add="+")

    def layout_hero(self, event: Any) -> None:
        from PIL import Image, ImageOps, ImageTk

        width = max(1, event.width - 32)
        dpi = self.app.root.winfo_fpixels("1i")
        art_width = min(round(width * 0.45), round(dpi * 4.5))
        show_art = self.scene_source is not None and width - art_width >= dpi * 2.85
        gutter = art_width + 14 if show_art else 0
        self.hero_copy.pack_configure(padx=(0, gutter), pady=(7, 7) if show_art else 0)
        copy_width = width - gutter
        self.status.configure(wraplength=max(80, copy_width))
        self.detail.configure(wraplength=max(90, copy_width))
        if not show_art:
            self.scene.place_forget()
            return
        assert self.scene_source is not None
        target = (art_width, max(48, event.height - 10))
        if self.scene_size != target:
            self.scene_size = target
            resized = ImageOps.contain(self.scene_source, target, Image.Resampling.LANCZOS)
            self.scene_image = ImageTk.PhotoImage(resized, master=self.app.root)
            self.scene.configure(image=self.scene_image)
        self.scene.place(relx=1, rely=0.5, anchor="e")

    @staticmethod
    def wrap(paragraph: Any, event: Any) -> None:
        paragraph.configure(wraplength=max(100, event.width - 48))

    def refresh(self) -> None:
        app = self.app
        current = now_shanghai()
        self.date.configure(text=f"{current.month}月{current.day}日  ·  星期{'一二三四五六日'[current.weekday()]}")
        username, password = app.username.get().strip(), app.password.get()
        credentials_ready = bool(username and password)
        if credentials_ready:
            self.account_summary.set("已填写")
        elif username or password:
            self.account_summary.set("待补全")
        else:
            self.account_summary.set("尚未填写")
        state = app.overview
        self.state_label.configure(image=self.status_icons[state.tone], fg=self.colors[state.tone])
        self.status.configure(text=state.title)
        self.detail.configure(text=state.detail)
        self.requery.pack_forget()
        if not credentials_ready:
            self.primary.configure(text="填写校园账号", command=lambda: self.show_page("account"))
        elif state.pending:
            self.primary.configure(text="手动签到…", command=app.check_in)
            self.requery.pack(side="left", padx=(8, 0))
            self.layout_actions()
        else:
            self.primary.configure(text="查询签到状态", command=app.probe)
        self.primary.configure(state="disabled" if app.controller.busy else "normal")

    def layout_actions(self) -> None:
        if not self.requery.winfo_manager():
            return
        compact = self.actions.winfo_width() < self.primary.winfo_reqwidth() + self.requery.winfo_reqwidth() + 12
        self.primary.pack_configure(side="top" if compact else "left", anchor="w")
        self.requery.pack_configure(
            side="top" if compact else "left", anchor="w", padx=(0 if compact else 8, 0), pady=(4 if compact else 0, 0)
        )

    def layout(self, width: int) -> None:
        wide = width >= self.app.root.winfo_fpixels("1i") * 8.7
        compact = width < self.app.root.winfo_fpixels("1i") * 2.8
        if self.wide == wide and self.compact_nav == compact:
            return
        self.wide = wide
        self.compact_nav = compact
        for widget in (self.nav, self.scroll, self.canvas):
            widget.pack_forget()
        self.nav.pack(side="left" if wide else "top", fill="y" if wide else "x")
        self.nav.configure(pady=16 if wide else 6)
        self.brand.pack_forget()
        if wide:
            self.brand.pack(anchor="w", padx=4, pady=(2, 25))
        for key, button in self.nav_buttons.items():
            button.configure(
                image="" if compact else self.nav_icons[key],
                width=2 if compact else 7,
                text=button.cget("text").strip() if compact else "  " + button.cget("text").strip(),
            )
            button.pack_forget()
            button.pack(side="top" if wide else "left", fill="x", expand=not wide, pady=2, padx=2)
        for name in ("Nav.TButton", "Selected.TButton"):
            ttk.Style(self.app.root).configure(name, anchor="w" if wide else "center")
        self.canvas.pack(side="left", fill="both", expand=True)
        # The illustrated status gets a full-width canvas; compact task cards share the row beneath.
        for parent in self.pages.values():
            parent.columnconfigure(0, weight=1, uniform="pane")
            parent.columnconfigure(1, weight=1 if wide else 0, uniform="pane" if wide else "")
        self.result_surface.grid(row=1, column=0, sticky="nsew", padx=(0, 7 if wide else 0))
        self.summary.grid(
            row=1 if wide else 2,
            column=1 if wide else 0,
            sticky="nsew",
            padx=(7 if wide else 0, 0),
            pady=(0 if wide else 12, 0),
        )
        self.account_form.grid(row=0, column=0, sticky="nsew", padx=(0, 7 if wide else 0))
        self.account_storage.grid(
            row=0 if wide else 1,
            column=1 if wide else 0,
            sticky="nsew",
            padx=(7 if wide else 0, 0),
            pady=(0 if wide else 12, 0),
        )
        if self.app.presentation.scheduling:
            self.scheduler.grid(row=0, column=0, sticky="nsew", padx=(0, 7 if wide else 0))
            self.diagnostics.grid(
                row=0 if wide else 1,
                column=1 if wide else 0,
                sticky="nsew",
                padx=(7 if wide else 0, 0),
                pady=(0 if wide else 12, 0),
            )
        else:
            self.diagnostics.grid(row=0, column=0, columnspan=2, sticky="ew")
        self.history.grid(row=2, column=0, columnspan=2, sticky="ew", pady=(12, 0))
        for shortcut in self.shortcut_buttons:
            shortcut.grid(
                row=2 if compact else 0,
                column=0 if compact else 1,
                rowspan=1 if compact else 2,
                sticky="w" if compact else "e",
                padx=(0 if compact else 4, 0),
                pady=(6 if compact else 0, 0),
            )
        self.body.configure(padx=24 if wide else 12, pady=21 if wide else 14)
        if compact:
            self.date.pack_forget()
        else:
            self.date.pack(side="right")

    def show_page(self, page: str) -> None:
        if self.page == page:
            return
        if self.page:
            old_page = self.pages[self.page]
            focused = self.app.root.focus_get()
            if focused and str(focused).startswith(str(old_page) + "."):
                self.nav_buttons[page].focus_set()
            old_page.pack_forget()
            self.nav_buttons[self.page].configure(style="Nav.TButton")
        self.page = page
        self.pages[page].pack(fill="both", expand=True)
        self.title.configure(text=self.titles[page])
        self.nav_buttons[page].configure(style="Selected.TButton")
        self.canvas.yview_moveto(0)
        self.refresh()

    def set_scroll(self, first: float, last: float) -> None:
        self.scroll.set(first, last)
        if float(first) <= 0 and float(last) >= 1:
            self.scroll.pack_forget()
        elif not self.scroll.winfo_manager() and self.canvas.winfo_manager():
            self.scroll.pack(side="right", fill="y", before=self.canvas)

    def mousewheel(self, event: Any) -> None:
        if isinstance(event.widget, tk.Text):
            return
        if self.body.winfo_height() > self.canvas.winfo_height():
            step = event.delta if sys.platform == "darwin" else int(event.delta / 120)
            self.canvas.yview_scroll(-step, "units")

    def reveal_focus(self, event: Any) -> None:
        # Keyboard traversal must bring an off-screen control into view.
        widget = event.widget
        if not str(widget).startswith(str(self.body) + "."):
            return
        top = widget.winfo_rooty() - self.canvas.winfo_rooty()
        height = self.canvas.winfo_height()
        bottom = top + widget.winfo_height()
        if top < 0 or bottom > height:
            target = self.canvas.canvasy(0) + (top - 8 if top < 0 else bottom - height + 8)
            self.canvas.yview_moveto(max(0, target) / max(1, self.body.winfo_height()))
