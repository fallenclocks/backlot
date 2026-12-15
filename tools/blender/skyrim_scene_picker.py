"""Local, offline OStim take picker. Run via import_skyrim_scene.pyw."""

import ctypes
import hashlib
import os
from pathlib import Path
import queue
import re
import subprocess
import tempfile
import threading
import tkinter as tk
from tkinter import filedialog, messagebox, ttk
from uuid import uuid4

from import_hkx import hkx_hash, require
from skyrim_scene import ROLES, import_scene, list_scenes, validate_clothing

BASE = "Skeleton Rig/HDT/meshes/actors/character/character assets"
MEMBERS = (BASE + "/skeleton.hkx", BASE + " female/skeleton_female.hkx")
RIG_LIMIT = 16 << 20


def local(path, suffix=None):
    def check(p):
        require(p.is_absolute(), "Select an absolute local path.")
        if os.name == "nt":
            require(len(p.drive) == 2 and ctypes.windll.kernel32.GetDriveTypeW(p.anchor) in (2, 3, 6)
                    and ":" not in str(p)[2:], "Choose a local drive.")

    check(path)
    resolved = path.resolve(strict=True)
    check(resolved)
    if suffix:
        require(resolved.is_file() and resolved.suffix.lower() == suffix, f"Expected a {suffix} file.")
    else:
        require(resolved.is_dir(), "Expected a directory.")
    return resolved


def tar_bytes(archive, flag, member, limit):
    # Use the Windows system binary and stdout only. No archive paths reach disk.
    tar = Path(os.environ["SystemRoot"]) / "System32" / "tar.exe"
    with subprocess.Popen([tar, flag, archive, "--no-recursion", "--", member],
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW) as proc:
        timer = threading.Timer(30, proc.kill)
        timer.start()
        try:
            data = proc.stdout.read(limit + 1)
            require(0 < len(data) <= limit and proc.wait() == 0, "Invalid or oversized XP32 rig. Try loose HKX.")
            return data
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()


def rigs(paths, temp):
    if "XP32" in paths:
        archive = local(paths["XP32"], ".7z")
        require(archive.stat().st_size <= 128 << 20, "XP32 archive exceeds 128 MiB.")
        files = []
        for member in MEMBERS:
            listing = tar_bytes(archive, "-tf", member, 1024)
            require(listing.splitlines() == [member.encode()], "Expected exactly one HDT rig per role.")
            rig = temp / Path(member).name
            rig.write_bytes(tar_bytes(archive, "-xOf", member, RIG_LIMIT))
            files.append(rig)
    else:
        files = [local(paths[key], ".hkx") for key in ("Male", "Female")]
    for rig in files:
        require(rig.stat().st_size <= RIG_LIMIT, "Rig exceeds 16 MiB.")
        hkx_hash(rig)
    return files


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").digest()


def scan(path):
    archive = local(path, ".zip")
    require(archive.stat().st_size <= 512 << 20, "ZIP over 512 MiB")
    fingerprint = digest(archive)
    rows = list_scenes(archive)
    require(fingerprint == digest(archive), "Archive changed. Select it again.")
    return rows, fingerprint


def export(paths, row, fingerprint, adult, bake, temporary_coats=False):
    validate_clothing(adult, temporary_coats)
    archive = local(paths["ZIP"], ".zip")
    reader = local(paths["Reader"])
    local(reader / "anim_skyrim.py", ".py")
    parent = local(paths["Output"])
    require(not any(p.name.lower() == "packs" and p.parent.name.lower() == "backlot"
                    for p in (parent, *parent.parents)), "Choose a private output outside Backlot/packs.")
    out = parent / ("preview_" + uuid4().hex[:12])
    with tempfile.TemporaryDirectory() as work:
        temp = Path(work)
        male, female = rigs(paths, temp)
        # Import the exact bytes that were scanned, even if the ZIP gets replaced.
        snapshot = temp / "input.zip"
        with archive.open("rb") as src, snapshot.open("xb") as dst:
            remaining = 512 << 20
            while block := src.read(1 << 20):
                remaining -= len(block)
                require(remaining >= 0, "ZIP over 512 MiB")
                dst.write(block)
        require(digest(snapshot) == fingerprint, "Archive changed. Select it again.")
        result = import_scene(snapshot, row["member"], row["speed"], male, female, reader,
                              out, adult=adult, bake_affine=bake, temporary_coats=temporary_coats)
    scene = result["scene"]
    require(re.fullmatch(r"pair_[0-9a-f]{16}", scene), "Unexpected scene ID.")
    names = ["manifest.toml", *(f"clips/{scene}_{role}.bclip" for role in ROLES)]
    hashes = {name: digest(out / "pack" / name) for name in names}
    return out, scene, hashes, result["warnings"]


def install(bundle, folder):
    out, scene, hashes, _ = bundle
    parent = local(folder)
    require(parent.name.lower() == "packs" and parent.parent.name.lower() == "backlot",
            "Select the existing Backlot/packs folder.")
    target = parent / scene
    require(not target.exists(), f"{target} already exists. Nothing copied.")
    data = {}
    for name, expected in hashes.items():
        path = out / "pack" / name
        require(path.resolve(strict=True) == path and path.stat().st_size <= 64 << 20,
                "Invalid pack file. Export again.")
        data[name] = path.read_bytes()
        require(hashlib.sha256(data[name]).digest() == expected, "Pack changed. Export again.")
    # Publish the manifest last. Never remove or replace existing user files.
    target.mkdir()
    (target / "clips").mkdir()
    for name in sorted(data):
        with (target / name).open("xb") as dst:
            dst.write(data[name])
    return target


class Picker:
    def __init__(self, root):
        self.root = root
        root.title("Backlot | Offline paired scene importer")
        root.minsize(810, 580)
        self.paths = {}
        self.rows = []
        self.selection = self.bundle = None
        self.busy = False
        self.adult = tk.BooleanVar(root)
        self.temporary_coats = tk.BooleanVar(root)
        self.bake = tk.BooleanVar(root)
        self.query = tk.StringVar(root)
        self.status = tk.StringVar(root, "Choose an animation ZIP to list supported pairs.")
        frame = ttk.Frame(root, padding=14)
        frame.pack(fill="both", expand=True)
        frame.columnconfigure(1, weight=1)
        self.labels = {}
        self.controls = []
        for i, (key, title, suffix) in enumerate([
            ("ZIP", "1   Animation ZIP", ".zip"), ("XP32", "2   XP32 HDT (.7z)", ".7z"),
            ("Male", "or   Male HKX", ".hkx"), ("Female", "and   Female HKX", ".hkx"),
            ("Reader", "3   PyNifly reader folder", None), ("Output", "4   Private output folder", None)
        ]):
            btn = ttk.Button(frame, text=title, command=lambda k=key, s=suffix: self.choose(k, s))
            btn.grid(row=i, column=0, sticky="ew", pady=2)
            self.controls.append(btn)
            self.labels[key] = ttk.Label(frame, text="—", width=60)
            self.labels[key].grid(row=i, column=1, sticky="ew", padx=10)
        ttk.Label(frame, text="Export executes local Python code. Use only a reader you trust.").grid(
            row=6, columnspan=2, sticky="w", pady=6)
        ttk.Label(frame, text="Search scenes and takes").grid(row=7, column=0, sticky="w")
        search = ttk.Entry(frame, textvariable=self.query)
        search.grid(row=7, column=1, sticky="ew")
        self.controls.append(search)
        self.query.trace_add("write", self.filter)
        table = ttk.Frame(frame)
        table.grid(row=8, columnspan=2, sticky="nsew", pady=8)
        frame.rowconfigure(8, weight=1)
        self.tree = ttk.Treeview(table, columns=("Scene", "Take", "Speed", "0 initiator", "1 target"),
                                 show="headings", selectmode="browse", height=9)
        for name, width in zip(self.tree["columns"], (240, 225, 65, 105, 105)):
            self.tree.heading(name, text=name)
            self.tree.column(name, width=width)
        scroll = ttk.Scrollbar(table, command=self.tree.yview)
        self.tree.configure(yscrollcommand=scroll.set)
        scroll.pack(side="right", fill="y")
        self.tree.pack(fill="both", expand=True)
        self.tree.bind("<<TreeviewSelect>>", self.select)
        for i, (flag, label) in enumerate([
            (self.adult, "Classify this take as mature (--adult). Clothing stays on by default."),
            (self.bake, "Bake affine centers (--bake-affine, for Billyy scale tracks)")
        ]):
            check = ttk.Checkbutton(frame, text=label, variable=flag)
            check.grid(row=9+i, columnspan=2, sticky="w")
            self.controls.append(check)
        self.coats_check = ttk.Checkbutton(
            frame, variable=self.temporary_coats, command=self.invalidate,
            text="Allow temporary removal of both coats. Opt in each play in F4. Both outfits must be exactly restorable.")
        self.coats_check.grid(row=11, columnspan=2, sticky="w")
        self.controls.append(self.coats_check)
        self.adult.trace_add("write", self.reset_coats)
        self.bake.trace_add("write", self.reset_coats)
        self.build = ttk.Button(frame, text="Export offline", command=self.build_pack)
        self.copy = ttk.Button(frame, text="Copy exported pack to Backlot/packs…", command=self.copy_pack)
        self.build.grid(row=12, column=0, sticky="ew", pady=8)
        self.copy.grid(row=12, column=1, sticky="w", padx=10)
        ttk.Label(frame, textvariable=self.status, wraplength=760).grid(row=13, columnspan=2, sticky="w")
        self.invalidate()
        root.protocol("WM_DELETE_WINDOW", lambda: None if self.busy else root.destroy())

    def reset_coats(self, *_):
        self.temporary_coats.set(False)
        self.invalidate()

    def invalidate(self):
        self.coats_check.configure(state="normal" if self.adult.get() and not self.busy else "disabled")
        self.bundle = None
        ready = self.selection is not None and {"Reader", "Output"} <= self.paths.keys() and (
            "XP32" in self.paths or {"Male", "Female"} <= self.paths.keys())
        self.build.configure(state="normal" if ready else "disabled")
        self.copy.configure(state="disabled")

    def select(self, *_):
        selected = self.tree.selection()
        index = int(selected[0]) if selected else None
        if index != self.selection:
            self.selection = index
            self.adult.set(False)
            if index is not None:
                self.status.set(self.rows[index]["member"])

    def filter(self, *_):
        self.tree.delete(*self.tree.get_children())
        self.select()
        query = self.query.get().strip().casefold()
        count = 0
        for i, row in enumerate(self.rows):
            values = (row["name"], row["animation"], row["speed"], *row["sexes"])
            if query in (" ".join(map(str, values)) + " " + row["member"]).casefold():
                if count == 1000:
                    self.status.set("Showing the first 1,000 matches. Narrow the search to see more.")
                    return
                self.tree.insert("", "end", iid=str(i), values=values)
                count += 1
        self.status.set(f"{count} of {len(self.rows)} candidate takes. Select one to export.")

    def choose(self, key, suffix):
        value = filedialog.askopenfilename(filetypes=[(key, "*" + suffix)]) if suffix else filedialog.askdirectory()
        if not value:
            return
        conflicts = {"XP32": ("Male", "Female"), "Male": ("XP32",), "Female": ("XP32",)}
        for old in conflicts.get(key, ()):
            self.paths.pop(old, None)
            self.labels[old].configure(text="—")
        self.paths[key] = path = Path(value)
        self.labels[key].configure(text=str(path)[-85:])
        self.reset_coats()
        if key == "ZIP":
            self.rows = []
            self.query.set("")
            self.run("Reading ZIP…", lambda: scan(path), self.scanned)

    def scanned(self, result):
        self.rows, self.fingerprint = result
        self.filter()

    def build_pack(self):
        reader = self.paths["Reader"]
        if messagebox.askokcancel("Run trusted reader?", f"Export runs Python from\n{reader}\n"
                                  "with your permissions. Continue only if you trust this code."):
            args = (self.paths.copy(), self.rows[self.selection], self.fingerprint,
                    self.adult.get(), self.bake.get(), self.temporary_coats.get())
            self.run("Exporting both roles…", lambda: export(*args), self.built)

    def built(self, bundle):
        self.bundle = bundle
        self.copy.configure(state="normal")
        self.status.set(f"Exported {bundle[1]} to {bundle[0]}  •  Private report.json stays here.")

        if bundle[3]:
            messagebox.showwarning("Smaller actors may lose pelvis motion", "\n".join(bundle[3]))

    def copy_pack(self):
        folder = filedialog.askdirectory(title="Select Backlot/packs", mustexist=True)
        bundle = self.bundle
        if folder and messagebox.askokcancel("Copy pack?", f"Create {Path(folder) / bundle[1]}?"):
            self.run("Copying…", lambda: install(bundle, Path(folder)),
                     lambda path: self.status.set(f"Copied pack to {path}"))

    def run(self, status, action, done):
        self.busy = True
        self.status.set(status)
        self.invalidate()
        for control in [*self.controls, self.build]:
            control.configure(state="disabled")
        self.tree.configure(selectmode="none")
        selected = self.selection
        results = queue.Queue()

        def work():
            try:
                results.put(action())
            except Exception as exc:
                results.put(exc)

        def poll():
            try:
                result = results.get_nowait()
            except queue.Empty:
                self.root.after(75, poll)
                return
            self.busy = False
            for control in self.controls:
                control.configure(state="normal")
            self.tree.configure(selectmode="browse")
            self.invalidate()
            if isinstance(result, Exception):
                self.status.set(str(result)[:500])
                messagebox.showerror("Could not complete operation", str(result)[:1000])
            elif selected == self.selection:
                done(result)
            else:
                self.status.set("Selection changed during operation. Check the output folder.")

        threading.Thread(target=work, daemon=True).start()
        poll()


def main():
    root = tk.Tk()
    Picker(root)
    root.mainloop()
