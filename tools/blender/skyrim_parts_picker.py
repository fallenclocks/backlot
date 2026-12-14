"""Offline set import. Keep discovery conservative and reuse the checked parts converter."""

from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path, PureWindowsPath
import re
import sys
from tempfile import TemporaryDirectory
import tkinter as tk
from tkinter import filedialog, ttk
from tkinter.scrolledtext import ScrolledText
import zipfile

import skyrim_recipe as recipe
import skyrim_materials as materials
from skyrim_nif import Nif, require
from skyrim_parts import convert_parts
from skyrim_picker import members, read_member, summary


ROLES = ("body", "hands", "feet")
RIGS = {"Female": ("skeleton_female_sse.nif", "skeleton_female.nif"),
        "Male": ("skeleton_male_sse.nif", "skeleton_male.nif", "skeleton.nif")}
SKIP = re.compile(r"(?<!\d)1st|first[\W_]*person|collision|3bca|virtualground|smp object", re.I)
FILTER = [("NIF or archive", "*.nif *.zip *.rar *.7z")]


def local_path(path):
    # Reject UNC and device paths lexically before listing, stat or archive reads.
    require(path.is_absolute() and not str(path).replace("/", "\\").startswith("\\\\"),
            "Choose an absolute local path. Copy network files to a local folder first.")
    if path.suffix.lower() == ".nif":
        require(not SKIP.search(str(path)), "Choose third-person files outside first-person or collision folders.")
    return path


def discover(path, sex):
    """Group by exact parent and build, normalizing only known release role folders."""
    local_path(path)
    loose = path.suffix.lower() == ".nif"
    names = ([p.name for p in path.parent.iterdir() if p.suffix.lower() == ".nif" and p.is_file()]
             if loose else members(path))
    grouped = {}
    for name in names:
        item = PureWindowsPath(name)
        if SKIP.search(name):
            continue
        parent = item.parent
        standard = re.fullmatch(r"(female|male)?(body|hands|feet)(_[01])?", item.stem, re.I)
        release = re.fullmatch(r"(UBE .+ Release) (Body|Hands|Feet)", item.stem, re.I)
        if standard:
            prefix, role, endpoint = standard.groups()
            if (prefix and prefix.lower() != sex.lower()) or (not prefix and not loose):
                continue
            build = (prefix or "Generic").title() + (f"  ·  Weight {endpoint[1]}" if endpoint else "")
        elif release and sex == "Female":
            build, role = release.groups()
            if parent.name == item.stem:
                parent = parent.parent
        else:
            continue
        key = f"{build}  /  {parent.as_posix()}"
        group = grouped.setdefault(key, {})
        role = role.lower()
        require(role not in group, f"Duplicate {role} in {key}. Choose loose files instead.")
        group[role] = (path.with_name(name) if loose else path, name)

    sets = {key: group for key, group in sorted(grouped.items())
            if set(group) == set(ROLES) and (not loose or group["body"][0] == path)}
    require(sets, f"No complete {sex.lower()} set. Choose a third-person body NIF with matching "
            "hands and feet in the same folder, or a prebuilt archive. Check the sex and weight.")
    return sets


def skeletons(path, sex):
    local_path(path)
    names = [name for name in members(path, skeleton=True)
             if PureWindowsPath(name).name.lower() in RIGS[sex] and not SKIP.search(name)]
    require(names, f"No matching skeleton. Choose {RIGS[sex][0]} or {RIGS[sex][1]}.")
    return names


def inspect_set(group):
    for path, name in group.values():
        local_path(path)
        require(not SKIP.search(name), "Choose a third-person set.")
    sources, choices = {}, {}
    for role, (path, name) in group.items():
        data = read_member(path, name)
        shapes = [s for _, s in Nif(data).objects("BSTriShape") if s and not SKIP.search(s)]
        require(shapes and len(set(shapes)) == len(shapes),
                f"{role.title()} needs uniquely named Skyrim SE shapes. Check {name}.")
        sources[role] = recipe.source(path, data, name)
        choices[role] = shapes
    return sources, choices


def review(sources, shapes, scale, *, sex=None, skin=None, **flags):
    require(set(sources) == {*ROLES, "skeleton"}, "Choose a complete set and a skeleton.")
    for role in ROLES:
        require(shapes.get(role), f"Choose the {role} shape.")
    try:
        meters = float(scale) if scale.strip() else None
    except ValueError:
        raise ValueError("Enter meters per unit as a decimal or leave it blank.") from None
    inputs = {role: recipe.read_source(role, record) for role, record in sources.items()}
    meshes, report = convert_parts(**inputs, body_shape=shapes["body"], hand_shape=shapes["hands"],
                                   foot_shape=shapes["feet"], meters_per_unit=meters, **flags)
    lines = [f"Offline conversion  ·  {report['meters_per_unit']:.10g} meters per unit",
             "Source rest boundary pairs (left / right)    " +
             "    ".join(f"{role}  {pairs['L']} / {pairs['R']}"
                         for role, pairs in report["boundary_pairs"].items())]
    neck = report["neck"]
    lines.append(f"Neck boundary    {neck['vertices']} points, "
                 f"{'closed loops' if neck['closed_loops'] else 'inspect rim'} · head fit untested")
    limit = report["match_mm"]
    lines.append(f"Maximum exported rest gap (tolerance {limit:g} mm)")
    for role, joint in (("hands", "wrist"), ("feet", "ankle")):
        for side, label in (("L", "Left"), ("R", "Right")):
            gap = report["exported_rest_max_mm"][role][side]
            warning = "  WARNING exceeds tolerance" if gap > limit else ""
            posed = report["exported_pose_max_mm"][role][side]
            lines.append(f"{label} {joint}    {gap:.4g} mm{warning}    ±15° probe {posed:.4g} mm")
    for role, part in report["parts"].items():
        lines.extend(["", f"{role.upper()}    {part['shape']}", summary(part)])
        if part["collapsed_bones"]:
            lines.append("Merged helpers    " + ", ".join(sorted(part["collapsed_bones"])))
    settings = recipe.settings(sources.copy(), report, meshes, **flags)
    if sex:
        settings["skin"] = str(skin) if skin else None
        settings["body_set"] = materials.package(settings, inputs, meshes, sex.lower(), skin)
        lines.insert(0, materials.summary(settings["body_set"]))
    return settings, "\n".join(lines)


def destination(parent, name):
    require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 _-]{0,63}", name)
            and not name.endswith(" ") and not PureWindowsPath(name).is_reserved(),
            "Start with a letter or digit. Use up to 64 letters, digits, spaces, underscores "
            "or hyphens. Avoid device names and trailing spaces.")
    local_path(parent)
    target = parent / name
    require(not os.path.lexists(target), "Set already exists. Choose another name to keep both sets.")
    return target


def publish(staged, target):
    # POSIX rename can replace an empty directory created after destination().
    if os.name == "nt":
        staged.rename(target)
        return
    import ctypes
    libc = ctypes.CDLL(None, use_errno=True)
    if sys.platform.startswith("linux") and hasattr(libc, "renameat2"):
        # AT_FDCWD, RENAME_NOREPLACE
        result = libc.renameat2(-100, os.fsencode(staged), -100, os.fsencode(target), 1)
    elif sys.platform == "darwin" and hasattr(libc, "renamex_np"):
        result = libc.renamex_np(os.fsencode(staged), os.fsencode(target), 4)  # RENAME_EXCL
    else:
        raise OSError("This system lacks an exclusive directory rename.")
    if result:
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error), target)


def export(settings, parent, name, private):
    require(settings, "Check the set before saving.")
    target = destination(parent, name)
    parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(dir=parent, prefix=".backlot-") as folder:
        staged = Path(folder) / "set"
        recipe.replay(settings, staged)
        if private:
            recipe.save(staged / "settings.json", settings)
        publish(staged, target)
    return target


class PartsPicker:
    def __init__(self, parent=None):
        self.window = tk.Toplevel(parent) if parent is not None else tk.Tk()
        self.window.title("Backlot  /  Import a body set")
        if parent is not None:
            self.window.transient(parent)
            self.window.grab_set()
        panel = self.panel = ttk.Frame(self.window, padding=18)
        panel.pack(fill="both", expand=True)
        panel.columnconfigure(1, weight=1)
        panel.rowconfigure(8, weight=1)
        ttk.Label(panel, text="Body, hands and feet", font=("Segoe UI", 15, "bold")).grid(
            row=0, columnspan=2, sticky="w")
        self.sex = tk.StringVar(value="Female")
        bar = ttk.Frame(panel)
        bar.grid(row=0, column=2, sticky="e")
        for sex in RIGS:
            ttk.Radiobutton(bar, text=sex, variable=self.sex, value=sex, command=self.reset).pack(side="left")

        self.build = ttk.Combobox(panel, state="readonly", width=66)
        self.rig = ttk.Combobox(panel, state="readonly")
        for row, title, box, action in ((1, "Choose body…", self.build, self.load_set),
                                        (5, "Choose skeleton…", self.rig, self.load_rig)):
            ttk.Button(panel, text=title, command=lambda a=action: self.browse(a)).grid(
                row=row, column=0, sticky="ew", padx=(0, 8), pady=6)
            box.grid(row=row, column=1, columnspan=2, sticky="ew")
        self.build.bind("<<ComboboxSelected>>", lambda _: self.select_set())
        self.rig.bind("<<ComboboxSelected>>", lambda _: self.select_rig())
        self.shapes, self.labels = {}, {}
        for row, role in enumerate(ROLES, 2):
            ttk.Label(panel, text=role.title()).grid(row=row, column=0, sticky="w")
            label = self.labels[role] = ttk.Label(panel, foreground="#526171")
            label.grid(row=row, column=1, sticky="w")
            shape = self.shapes[role] = ttk.Combobox(panel, state="readonly", width=24)
            shape.grid(row=row, column=2, sticky="ew", pady=2)
            shape.bind("<<ComboboxSelected>>", lambda _: self.invalidate())

        options = ttk.Frame(panel)
        options.grid(row=6, columnspan=3, sticky="ew")
        self.flags = {}
        for key, text in (("fit_hands", "Fit hands to rig"), ("collapse", "Merge helper weights"),
                          ("drop_degenerate", "Remove zero-area faces")):
            flag = self.flags[key] = tk.BooleanVar(value=key == "fit_hands")
            ttk.Checkbutton(options, text=text, variable=flag, command=self.invalidate).pack(
                side="left", padx=(0, 12))
        ttk.Label(options, text="m/unit").pack(side="left")
        self.scale = tk.StringVar()
        self.scale.trace_add("write", lambda *_: self.invalidate())
        ttk.Entry(options, textvariable=self.scale, width=11).pack(side="left", padx=6)
        skins = ttk.Frame(panel)
        skins.grid(row=7, columnspan=3, sticky="ew", pady=(2, 8))
        self.skin_label = ttk.Label(skins, width=36)
        self.skin_label.pack(side="right")
        ttk.Button(skins, text="Skin archive…", command=lambda: self.accept_path(
            filedialog.askopenfilename(parent=self.window, filetypes=[("Skin", "*.zip *.rar *.7z")]),
            self.set_skin)).pack(side="left")
        ttk.Button(skins, text="Skin folder…", command=lambda: self.accept_path(
            filedialog.askdirectory(parent=self.window, mustexist=True), self.set_skin)).pack(side="left")
        ttk.Button(skins, text="Use neutral", command=lambda: self.set_skin(None)).pack(side="left")
        self.details = ScrolledText(panel, width=80, height=10, wrap="word", font=("Segoe UI", 10),
                                    relief="flat", padx=10, pady=6)
        self.details.grid(row=8, columnspan=3, sticky="nsew")

        base = os.environ.get("LOCALAPPDATA")
        self.parent = tk.StringVar(value=str(Path(base) / "Backlot/user/bodies") if base else "")
        ttk.Button(panel, text="Parent folder…", command=self.choose_parent).grid(
            row=9, column=0, sticky="ew", padx=(0, 8), pady=8)
        ttk.Entry(panel, textvariable=self.parent, state="readonly").grid(row=9, column=1, columnspan=2, sticky="ew")
        ttk.Label(panel, text="New set name").grid(row=10, column=0, sticky="w")
        self.name = tk.StringVar()
        ttk.Entry(panel, textvariable=self.name).grid(row=10, column=1, sticky="ew", padx=(0, 8))
        self.private = tk.BooleanVar()
        ttk.Checkbutton(panel, text="Save settings (local paths)", variable=self.private).grid(
            row=10, column=2, sticky="w")
        actions = ttk.Frame(panel)
        actions.grid(row=11, columnspan=3, sticky="ew", pady=(12, 0))
        self.status = ttk.Label(actions, foreground="#526171")
        self.status.pack(side="left")
        self.save = ttk.Button(actions, text="Save new set", command=self.write)
        self.save.pack(side="right")
        ttk.Button(actions, text="Check set", command=self.check).pack(side="right", padx=8)
        self.reset()

    def show(self, text):
        self.details.configure(state="normal")
        self.details.delete("1.0", "end")
        self.details.insert("end", text)
        self.details.configure(state="disabled")

    def invalidate(self):
        self.settings = None
        self.save.state(["disabled"])
        self.status.configure(text="Check the set before saving.")
        paths = [f"{role.title()}    {src['path']}    /    {src['member']}"
                 for role, src in self.sources.items()]
        self.show("\n".join(paths) or "Choose Female or Male, then select a ZIP, RAR, 7z or loose body NIF.\n"
                  "Use a matching third-person set and choose a Skyrim SE skeleton.")

    def clear_parts(self):
        for role, box in self.shapes.items():
            self.sources.pop(role, None)
            box.set("")
            box.configure(values=())
            self.labels[role].configure(text="—")
        self.invalidate()

    def set_skin(self, path):
        self.skin = path
        self.skin_chosen = True
        self.skin_label.configure(text=path.name if path else "Neutral · no maps")
        self.invalidate()

    def reset(self):
        self.sources, self.groups = {}, {}
        self.skin_chosen = False
        self.skin_label.configure(text='Choose skin or neutral')
        for box in (self.build, self.rig):
            box.set("")
            box.configure(values=())
        self.clear_parts()

    def run(self, message, work, done):
        # Archive reads and conversion can take seconds. Only this thread touches Tk.
        def controls(frame):
            for child in frame.winfo_children():
                if isinstance(child, ttk.Frame):
                    yield from controls(child)
                elif isinstance(child, ttk.Widget) and not child.instate(["disabled"]):
                    yield child

        enabled = list(controls(self.panel))
        for widget in enabled:
            widget.state(["disabled"])
        self.status.configure(text=message)
        pool = ThreadPoolExecutor(max_workers=1)
        job = pool.submit(work)
        pool.shutdown(wait=False)

        def poll():
            if not job.done():
                self.window.after(60, poll)
                return
            for widget in enabled:
                widget.state(["!disabled"])
            self.status.configure(text="")
            try:
                done(job.result())
            except (OSError, ValueError, RuntimeError, OverflowError, zipfile.BadZipFile) as error:
                self.invalidate()
                text = str(error).replace("use --collapse", "enable Merge helper weights")
                text = text.replace("--drop-degenerate", "Remove zero-area faces")
                self.show(text)

        poll()

    def accept_path(self, path, action):
        if not path:
            return
        try:
            selected = local_path(Path(path))
        except ValueError as error:
            self.invalidate()
            self.show(str(error))
            return
        action(selected)

    def browse(self, action):
        path = filedialog.askopenfilename(parent=self.window, filetypes=FILTER)
        self.accept_path(path, action)

    def load_set(self, path):
        self.clear_parts()
        self.groups = {}
        self.build.set("")
        self.build.configure(values=())
        sex = self.sex.get()

        def loaded(groups):
            self.groups = groups
            self.build.configure(values=list(groups))
            if len(groups) == 1:
                self.build.current(0)
                self.select_set()
            else:
                self.status.configure(text="Choose a build and weight from the body list.")

        self.run("Looking for complete sets…", lambda: discover(path, sex), loaded)

    def select_set(self):
        self.clear_parts()
        group = self.groups[self.build.get()]

        def loaded(result):
            sources, choices = result
            self.sources.update(sources)
            for role, values in choices.items():
                self.labels[role].configure(text=PureWindowsPath(sources[role]["member"]).name)
                self.shapes[role].configure(values=values)
                if len(values) == 1:
                    self.shapes[role].current(0)
            self.invalidate()
            if any(len(values) > 1 for values in choices.values()):
                self.status.configure(text="Select a shape for each blank row.")

        self.run("Reading shapes…", lambda: inspect_set(group), loaded)

    def load_rig(self, path):
        self.sources.pop("skeleton", None)
        self.invalidate()
        self.rig.set("")
        self.rig.configure(values=())
        self.rig_path = path
        sex = self.sex.get()

        def loaded(names):
            self.rig.configure(values=names)
            self.status.configure(text="Choose a matching skeleton from the list.")

        self.run("Finding Skyrim SE skeletons…", lambda: skeletons(path, sex), loaded)

    def select_rig(self):
        self.sources.pop("skeleton", None)
        self.invalidate()
        path, name = self.rig_path, self.rig.get()

        def loaded(data):
            self.sources["skeleton"] = recipe.source(path, data, name)
            self.invalidate()

        self.run("Reading skeleton…", lambda: read_member(path, name), loaded)

    def check(self):
        self.invalidate()
        if not self.skin_chosen:
            self.show("Choose a skin folder or archive, or select Use neutral for a set without maps.")
            return
        sources = self.sources.copy()
        shapes = {role: box.get() for role, box in self.shapes.items()}
        flags = {key: flag.get() for key, flag in self.flags.items()}
        scale = self.scale.get()
        flags.update(sex=self.sex.get(), skin=self.skin)

        def checked(result):
            self.settings, text = result
            self.show(text)
            self.status.configure(text="Review the results and enter a new set name.")
            self.save.state(["!disabled"])

        self.run("Checking scale, weights and seams…", lambda: review(sources, shapes, scale, **flags), checked)

    def choose_parent(self):
        path = filedialog.askdirectory(parent=self.window, mustexist=True)
        self.accept_path(path, lambda selected: self.parent.set(str(selected)))

    def write(self):
        args = self.settings, Path(self.parent.get()), self.name.get(), self.private.get()

        try:
            destination(args[1], args[2])
        except (ValueError, OSError) as error:
            self.show(str(error))
            self.status.configure(text="Correct the destination and save again.")
            return

        def saved(path):
            self.status.configure(text="Saved verified body set.")
            self.show(f"Saved {path}\n\nbody-set.json\nbody.bmesh\nhands.bmesh\nfeet.bmesh" +
                      ("\nsettings.json" if args[-1] else ""))

        self.run("Rechecking inputs and output bytes…", lambda: export(*args), saved)
