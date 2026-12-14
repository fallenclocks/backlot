"""Double-click on Windows, or run with Python 3.11+ and NumPy installed."""

from pathlib import Path
import tkinter as tk
from tkinter import filedialog, messagebox, ttk
import zipfile

try:
    import skyrim_recipe as recipe
    from import_skyrim_body import convert
    from skyrim_morph_dialog import MorphDialog
    from skyrim_nif import Nif, require
    from skyrim_picker import members, read_member, save_mesh, summary
except ModuleNotFoundError as error:
    if __name__ == "__main__":
        messagebox.showerror("Backlot", f"{error}\nSee tools/blender/skyrim-body.md for setup.")
    raise


class Picker:
    def __init__(self, root):
        self.root = root
        root.title("Backlot  /  Skyrim body import")
        root.minsize(740, 540)
        root.columnconfigure(0, weight=1)
        panel = ttk.Frame(root, padding=24)
        panel.grid(sticky="nsew")
        panel.columnconfigure(1, weight=1)
        ttk.Label(panel, text="Import a Skyrim SE mesh", font=("Segoe UI", 16, "bold")).grid(
            row=0, columnspan=3, sticky="w")
        ttk.Label(panel, text="Choose local files or archives. Export one shape with skin weights. "
                  "Morphs are optional.").grid(row=1, columnspan=3, sticky="w", pady=(4, 16))
        from skyrim_parts_picker import PartsPicker
        ttk.Button(panel, text="Import body set...", command=lambda: PartsPicker(root)).grid(
            row=0, column=1, columnspan=2, sticky="e")
        self.paths = [None, None]
        self.items = [[], []]
        self.boxes = []
        self.mesh = None
        self.morphs = None
        self.output = None
        self.status = tk.StringVar(value="Choose a body, hands or feet to start.")
        for i, title in enumerate(("Mesh", "Skeleton")):
            row = 2 + 2 * i
            ttk.Button(panel, text="Choose " + title.lower() + "…", command=lambda i=i: self.browse(i)
                       ).grid(row=row, column=0, sticky="ew", padx=(0, 10))
            box = ttk.Combobox(panel, state="readonly", width=66)
            box.grid(row=row, column=1, sticky="ew")
            box.bind("<<ComboboxSelected>>", lambda event, i=i: self.run(lambda: self.select(i)))
            self.boxes.append(box)
            label = ttk.Label(panel, text="Optional for meshes with a pelvis" if i else "NIF, ZIP, RAR or 7z",
                              foreground="#526171", wraplength=590)
            label.grid(row=row + 1, column=1, columnspan=2, sticky="w", pady=(2, 10))
            if i:
                self.rig_label = label
            else:
                self.mesh_label = label
        ttk.Button(panel, text="Clear", command=self.clear_rig).grid(row=4, column=2, padx=(6, 0))
        ttk.Label(panel, text="Shape").grid(row=6, column=0, sticky="w")
        self.shape = ttk.Combobox(panel, state="readonly")
        self.shape.grid(row=6, column=1, sticky="ew")
        self.shape.bind("<<ComboboxSelected>>", lambda event: self.set_morphs(None))
        self.collapse, self.drop, self.fit = tk.BooleanVar(), tk.BooleanVar(), tk.BooleanVar(value=True)
        for i, (flag, text) in enumerate((
            (self.fit, "Fit hands and fingers to the selected skeleton"),
            (self.collapse, "Merge known helper weights into primary bones (loses helper motion)"),
            (self.drop, "Remove zero-area faces and keep original vertex numbers"),
        )):
            ttk.Checkbutton(panel, text=text, variable=flag, command=self.invalidate).grid(
                row=7 + i, columnspan=3, sticky="w", pady=(9 if not i else 2, 0))
        morph_bar = ttk.Frame(panel)
        morph_bar.grid(row=10, columnspan=3, sticky="ew", pady=10)
        ttk.Button(morph_bar, text="Choose sliders…", command=self.browse_sliders).pack(side="left")
        self.edit = ttk.Button(morph_bar, text="Review mappings", state="disabled",
                               command=lambda: self.run(lambda: self.dialog(self.morphs.path, self.morphs)))
        self.edit.pack(side="left", padx=6)
        ttk.Button(morph_bar, text="Clear", command=lambda: self.set_morphs(None)).pack(side="left")
        self.slider_label = ttk.Label(morph_bar, text="No mapped sliders", wraplength=350)
        self.slider_label.pack(side="left", padx=10)
        ttk.Label(panel, textvariable=self.status, wraplength=660, justify="left").grid(
            row=11, columnspan=3, sticky="nw")
        panel.rowconfigure(11, minsize=110)
        actions = ttk.Frame(panel)
        actions.grid(row=12, columnspan=3, sticky="e", pady=(10, 0))
        ttk.Button(actions, text="Check import", command=lambda: self.run(self.preview)).pack(side="left")
        self.save = ttk.Button(actions, text="Save mesh…", state="disabled", command=lambda: self.run(self.export))
        self.save.pack(side="left", padx=(10, 0))
        self.save_options = ttk.Button(actions, text="Save settings\u2026", state="disabled",
                                       command=lambda: self.run(self.export_settings))
        self.save_options.pack(side="left", padx=(10, 0))

    def run(self, action):
        self.root.configure(cursor="watch")
        self.root.update_idletasks()
        try:
            action()
        except FileExistsError:
            self.status.set("That file already exists. Choose another filename to keep both files.")
        except (ValueError, OSError, OverflowError, RuntimeError, zipfile.BadZipFile) as error:
            text = str(error)
            if "use --collapse" in text:
                text = "This mesh uses helper bones. Enable “Merge known helper weights” and check again."
            elif "zero-area faces" in text:
                text = text.split(" (")[0] + ". Enable “Remove zero-area faces” to omit them."
            elif "positive pelvis height" in text:
                text = "This part needs a skeleton to set its scale. Choose the XP32 skeleton or archive."
            elif "unmapped weighted bones" in text:
                text = "Unsupported weighted bones. " + text.split(": ", 1)[-1]
            self.status.set(text[:300])
        finally:
            self.root.configure(cursor="")

    def invalidate(self):
        self.output = None
        self.save.configure(state="disabled")
        self.settings = None
        self.save_options.configure(state="disabled")
        self.status.set("Check the import to review geometry, joint alignment and any data loss.")

    def browse(self, i):
        path = filedialog.askopenfilename(parent=self.root, title="Select skeleton" if i else "Select mesh",
                                          filetypes=[("NIF or archive", "*.nif *.zip *.7z *.rar")])
        if path:
            self.run(lambda: self.load(i, Path(path)))

    def load(self, i, path):
        self.invalidate()
        names = members(path, skeleton=bool(i))
        self.paths[i], self.items[i] = path, names
        self.boxes[i].configure(values=[f"{Path(name).name}   /   {Path(name).parent}" for name in names])
        self.boxes[i].current(0)
        self.select(i)

    def select(self, i):
        self.invalidate()
        index = self.boxes[i].current()
        require(index >= 0, "Select a file from the archive.")
        name = self.items[i][index]
        label = self.rig_label if i else self.mesh_label
        label.configure(text=f"{self.paths[i].name}  ·  {name}" if len(self.items[i]) > 1 else name)
        if not i:
            self.set_morphs(None)
            self.mesh = None
            self.shape.set("")
            self.shape.configure(values=())
            data = read_member(self.paths[0], name)
            shapes = [s for _, s in Nif(data).objects("BSTriShape")]
            require(shapes, "No Skyrim SE BSTriShape found. Select another mesh.")
            self.mesh = data
            self.shape.configure(values=shapes)
            self.shape.current(0)

    def clear_rig(self):
        self.paths[1], self.items[1] = None, []
        self.boxes[1].set("")
        self.boxes[1].configure(values=())
        self.rig_label.configure(text="Optional for meshes with a pelvis")
        self.invalidate()

    def set_morphs(self, selection):
        self.invalidate()
        self.morphs = selection
        self.edit.configure(state="normal" if selection else "disabled")
        self.slider_label.configure(text=f"{len(selection.morph_map)} mapped  /  {Path(selection.member).name}"
                                    if selection else "No mapped sliders")

    def browse_sliders(self):
        path = filedialog.askopenfilename(parent=self.root, title="Select position sliders",
                                          filetypes=[("Sliders or archive", "*.tri *.osd *.zip *.7z *.rar")])
        if path:
            self.run(lambda: self.dialog(Path(path)))

    def dialog(self, path, previous=None):
        self.invalidate()
        MorphDialog(self.root, path, self.mesh, self.options(), self.set_morphs, previous)

    def options(self):
        require(self.mesh is not None, "Choose a skinned mesh first.")
        name = self.items[0][self.boxes[0].current()]
        require(read_member(self.paths[0], name) == self.mesh, "Mesh changed. Choose the mesh again.")
        skeleton = None
        if self.paths[1]:
            index = self.boxes[1].current()
            require(index >= 0, "Select a skeleton from the archive.")
            skeleton = read_member(self.paths[1], self.items[1][index])
        return dict(shape=self.shape.get(), skeleton=skeleton, collapse=self.collapse.get(),
                    drop_degenerate=self.drop.get(), fit_hands=self.fit.get())

    def preview(self):
        self.invalidate()
        options = self.options()
        slider = self.morphs.options() if self.morphs else {}
        data, report = convert(self.mesh, **options, **slider)
        if self.morphs:
            self.morphs.verify_preview(data)
        sources = {}
        for i, role in enumerate(("mesh", "skeleton")):
            if self.paths[i]:
                member = self.items[i][self.boxes[i].current()]
                raw = self.mesh if i == 0 else options["skeleton"]
                sources[role] = recipe.source(self.paths[i], raw, member)
        if self.morphs:
            role = Path(self.morphs.member).suffix.lower()[1:]
            sources[role] = recipe.source(self.morphs.path, slider[role], self.morphs.member)
        self.settings = recipe.settings(
            sources, report, {"mesh": data}, collapse=options["collapse"],
            drop_degenerate=options["drop_degenerate"], fit_hands=options["fit_hands"])
        text = summary(report)
        if self.morphs:
            text += f"\nSlider pair checked    /    {len(report['mapped_morphs'])} mapped channels"
        self.status.set(text)
        self.output = data
        self.save.configure(state="normal")
        self.save_options.configure(state="normal")

    def export_settings(self):
        path = filedialog.asksaveasfilename(parent=self.root, title="Save private local import settings",
                                            defaultextension=".json", filetypes=[("JSON", "*.json")],
                                            confirmoverwrite=False)
        if path:
            for role, record in self.settings["sources"].items():
                recipe.read_source(role, record)
            recipe.save(Path(path), self.settings)
            self.status.set(f"Saved {path}. Replay with skyrim_recipe.py.")

    def export(self):
        name = Path(self.items[0][self.boxes[0].current()]).stem
        path = filedialog.asksaveasfilename(parent=self.root, title="Save a new mesh", defaultextension=".bmesh",
                                            filetypes=[("Backlot mesh", "*.bmesh")], initialfile=name + ".bmesh",
                                            confirmoverwrite=False)
        if path:
            if self.morphs:
                reviewed = self.output
                self.preview()
                if reviewed != self.output:
                    self.invalidate()
                    raise ValueError("Import changed. Check the import again before saving.")
            save_mesh(Path(path), self.output)
            self.status.set(f"Saved {path}")


if __name__ == "__main__":
    window = tk.Tk()
    Picker(window)
    window.mainloop()
