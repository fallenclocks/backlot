"""Inspect one local slider source and preview explicit mappings before applying them."""

from pathlib import Path
import tkinter as tk
from tkinter import ttk
import zipfile

from import_skyrim_body import convert
from skyrim_nif import require
from skyrim_picker import (MORPH_CHANNELS, MorphSelection, add_mapping,
                           members, slider_options)


class MorphDialog:
    def __init__(self, parent, path, mesh, options, apply, previous=None):
        names = members(path, sliders=True)
        if previous:
            require(previous.member in names, "Slider member missing. Choose a new source.")
        self.path, self.mesh, self.options, self.apply = path, mesh, options, apply
        window = self.window = tk.Toplevel(parent)
        window.title(f"Morphs  /  {options['shape']}  /  {path.name}")
        window.transient(parent)
        window.grab_set()
        panel = ttk.Frame(window, padding=16)
        panel.pack(fill="both", expand=True)
        panel.columnconfigure(1, weight=1)

        def choice(row, label, values=()):
            ttk.Label(panel, text=label).grid(row=row, column=0, sticky="w", padx=(0, 10))
            box = ttk.Combobox(panel, values=values, state="readonly", width=72)
            box.grid(row=row, column=1, sticky="ew", pady=3)
            return box

        self.names = names
        self.member = choice(0, "Slider file", [f"{i + 1}. {Path(n).name}   /   {n}"
                                                for i, n in enumerate(names)])
        self.member.current(names.index(previous.member) if previous else 0)
        self.member.bind("<<ComboboxSelected>>", lambda event: self.run(self.inspect))
        self.pin = tk.StringVar(window)
        ttk.Label(panel, text="Pair SHA-256").grid(row=1, column=0, sticky="w")
        ttk.Entry(panel, textvariable=self.pin, state="readonly").grid(row=1, column=1, sticky="ew")
        ttk.Label(panel, text="Verify the pair and position offsets in the source project. "
                  "OSD candidates can include UV or zap data.", wraplength=650
                  ).grid(row=2, columnspan=2, sticky="w", pady=8)
        self.source = choice(3, "Source slider")
        self.target = choice(4, "Target channel", MORPH_CHANNELS)
        mapped = ttk.Frame(panel)
        mapped.grid(row=5, column=1, sticky="ew", pady=8)
        self.rows = tk.Listbox(mapped, height=5, exportselection=False, selectmode="browse")
        scroll = ttk.Scrollbar(mapped, command=self.rows.yview)
        self.rows.configure(yscrollcommand=scroll.set)
        scroll.pack(side="right", fill="y")
        self.rows.pack(fill="x")
        self.rows.bind("<<ListboxSelect>>", lambda event: self.draw())
        buttons = ttk.Frame(panel)
        buttons.grid(row=5, column=0, sticky="w")
        ttk.Button(buttons, text="Add", command=lambda: self.run(self.add)).pack()
        ttk.Button(buttons, text="Remove", command=lambda: self.run(self.remove)).pack()
        self.chart = tk.Canvas(panel, width=640, height=116, bg="#f3f6fa", highlightthickness=0)
        self.chart.grid(row=6, columnspan=2, sticky="ew")
        self.status = tk.StringVar(window)
        ttk.Label(panel, textvariable=self.status, wraplength=640).grid(
            row=7, columnspan=2, sticky="w", pady=8)
        controls = ttk.Frame(panel)
        controls.grid(row=8, columnspan=2, sticky="e")
        ttk.Button(controls, text="Cancel", command=window.destroy).pack(side="left")
        ttk.Button(controls, text="Preview mappings", command=lambda: self.run(self.preview)).pack(
            side="left", padx=8)
        self.use = ttk.Button(controls, text="Use mappings", command=lambda: self.run(self.accept))
        self.use.pack(side="left")
        self.run(lambda: self.inspect(previous))

    def run(self, action):
        self.window.configure(cursor="watch")
        self.window.update_idletasks()
        try:
            action()
        except (ValueError, OSError, OverflowError, RuntimeError, zipfile.BadZipFile) as error:
            self.status.set(str(error)[:300])
        finally:
            if self.window.winfo_exists():
                self.window.configure(cursor="")

    def invalidate(self):
        self.reviewed = None
        self.effects = {}
        self.chart.delete("all")
        self.use.configure(state="disabled")
        self.status.set("Preview the mapped channels before applying them.")

    def selected_member(self):
        index = self.member.current()
        require(index >= 0, "Choose a slider file.")
        return self.names[index]

    def inspect(self, previous=None):
        self.invalidate()
        self.rows.delete(0, "end")
        self.mapping = {}
        self.pin.set("")
        self.sources = []
        self.source.set("")
        self.source.configure(values=())
        self.target.set("")
        opts = previous.options() if previous else slider_options(self.path, self.selected_member())
        _, report = convert(self.mesh, **self.options, **opts)
        self.sources = report["position_sliders"] or report["osd_candidates"]
        require(self.sources, "No position sliders found for this shape.")
        self.source.configure(values=self.sources)
        self.pin.set(report["slider_pair_sha256"])
        if previous:
            for source, target in previous.morph_map.items():
                self.append(source, target)
        self.status.set(f"{len(self.sources)} candidates. Choose a slider and channel, then click Add.")

    def append(self, source, target):
        add_mapping(self.mapping, self.sources, source, target)
        self.invalidate()
        self.rows.insert("end", f"{source}    →    {target}")
        self.rows.selection_clear(0, "end")
        self.rows.selection_set("end")
        self.rows.see("end")

    def add(self):
        self.append(self.source.get(), self.target.get())
        self.source.set("")
        self.target.set("")

    def remove(self):
        require(self.rows.curselection(), "Select a mapping to remove.")
        index = self.rows.curselection()[0]
        self.invalidate()
        del self.mapping[list(self.mapping)[index]]
        self.rows.delete(index)

    def selection(self):
        return MorphSelection(self.path, self.selected_member(), dict(self.mapping), self.pin.get())

    def preview(self):
        self.invalidate()
        self.reviewed, self.effects = self.selection().preview(self.mesh, **self.options)
        if not self.rows.curselection():
            self.rows.selection_set(0)
        self.draw()
        self.status.set("Pair checked. Select a mapping to see its range of offsets at full strength.")
        self.use.configure(state="normal")

    def draw(self):
        chart = self.chart
        chart.delete("all")
        if not self.effects or not self.rows.curselection():
            return
        channel = list(self.mapping.values())[self.rows.curselection()[0]]
        count, peak, vertex, lows, highs = self.effects[channel]
        chart.create_text(12, 14, anchor="w",
                          text=f"{channel}   /   {count:,} vertices moved   /   peak {peak:.4g} mm at vertex {vertex}")
        chart.create_line(255, 28, 255, 110, fill="#8595a5")
        scale = 195 / peak if peak else 0
        for i, (low, high) in enumerate(zip(lows, highs)):
            y = 42 + i * 26
            chart.create_text(20, y, text="XYZ"[i])
            left, right = 255 + low * scale, 255 + high * scale
            chart.create_rectangle(left - 1, y - 3, right + 1, y + 3, fill="#147c83", outline="")
            chart.create_text(465, y, anchor="w", text=f"{low:+.3g} to {high:+.3g} mm")

    def accept(self):
        require(self.effects, "Preview the mappings first.")
        self.apply(self.reviewed)
        self.window.destroy()
