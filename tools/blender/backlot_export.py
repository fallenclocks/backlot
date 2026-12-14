#!/usr/bin/env python3
"""
Backlot Scene Pack Exporter (Blender 4.x / 5.x Add-on + Standalone CLI).

Runs in two modes:
  1. Inside Blender 4.x / 5.x: registers an N-Panel ("Backlot"), Add-on Preferences,
     and File -> Export -> Backlot Scene Pack (manifest.toml) operator that extracts
     armatures, timeline markers (nodes/postures/windows/keyframes), animated IKPIN_*
     weight curves, and SKEL_ROOT root-motion velocity into a schema-compliant
     `manifest.toml` + `rig_export_report.json`, with one-click Backlot Live Studio preview.
  2. Standalone CLI (macOS / Windows / Linux, zero external pip deps):
       python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-demo
       python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-demo --lint
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import webbrowser
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Sequence, Set, Tuple, Union

try:
    import tomllib  # type: ignore[import-not-found]
except ImportError:
    tomllib = None  # type: ignore[assignment]

bl_info = {
    "name": "Backlot Scene Pack Exporter",
    "author": "Backlot Framework",
    "version": (0, 5, 0),
    "blender": (4, 0, 0),
    "location": "View3D > Sidebar > Backlot & File > Export",
    "description": "1-click Mixamo/FBX/BVH Quick-Pack, body_profile.toml export, preflight validator, IK weight curves, and manifest.toml pack exporter",
    "category": "Import-Export",
}

VALID_POSTURES = {"standing", "kneeling", "seated", "prone", "wall", "elevated"}
VALID_LIMBS = {"left_hand", "right_hand", "left_foot", "right_foot"}
VALID_WINDOWS = {"hit", "parry", "branch_input"}
VALID_KEYFRAMES = {"audio_cue", "prop_attach", "variation_swap", "euphoria_pulse", "garment_state"}
VALID_GARMENT_SLOTS = {
    "hat",
    "eyewear",
    "mask",
    "outerwear",
    "top",
    "under_top",
    "bottom",
    "under_bottom",
    "footwear",
    "gloves",
    "accessory",
}
VALID_GARMENT_STATES = {"worn", "open", "displaced", "removed"}
VALID_MOVE_SPEEDS = {"walk", "jog", "sprint"}
VALID_CONTACT_ANCHORS = {
    "chest_to_chest",
    "pelvis_to_pelvis",
    "pelvis_to_thigh",
    "bone_to_bone",
    "corridor_align",
}
VALID_SOCKET_KINDS = {"point", "corridor", "chain", "surface_patch"}
VALID_CONTACT_ARCHETYPES = {
    "hand_body_wrap",
    "limb_capsule_wrap",
    "surface_press",
    "surface_slide",
    "orifice_seal",
}
DEFAULT_LIVE_IPC_HOST = "127.0.0.1"
DEFAULT_LIVE_IPC_PORT = 7879
DEFAULT_LIVE_IPC_TIMEOUT_SEC = 2.5
MIN_PELVIS_HEIGHT_MM = 300
MAX_PELVIS_HEIGHT_MM = 2000
# Procedural grasp archetypes (mirror of `GraspArchetype` in `crates/backlot-bridge/src/calibration.rs`).
VALID_GRASP_ARCHETYPES = {"cylinder_wrap", "pinch_neck", "handle_grip", "palm_cup"}
_GRASP_ARCHETYPE_ALIASES = {
    "cylinder": "cylinder_wrap",
    "wrap": "cylinder_wrap",
    "pinch": "pinch_neck",
    "neck": "pinch_neck",
    "handle": "handle_grip",
    "grip": "handle_grip",
    "cup": "palm_cup",
    "palm": "palm_cup",
}
_LANDMARK_ID_RE = re.compile(r"^[a-z0-9_]+(?:\.[a-z0-9_]+)*$")


def normalize_grasp_archetype(raw: Any) -> Optional[str]:
    """Normalize a `grasp_archetype` value (aliases accepted) into its canonical snake_case id, or None."""
    if raw is None:
        return None
    key = str(raw).strip().lower()
    if not key:
        return None
    key = _GRASP_ARCHETYPE_ALIASES.get(key, key)
    return key if key in VALID_GRASP_ARCHETYPES else None
VALID_PROXY_PARTS = {
    "pelvis",
    "belly",
    "chest",
    "head",
    "l_upper_arm",
    "l_forearm",
    "l_hand",
    "r_upper_arm",
    "r_forearm",
    "r_hand",
    "l_thigh",
    "l_calf",
    "l_foot",
    "r_thigh",
    "r_calf",
    "r_foot",
}
CONTACT_ANCHOR_CANDIDATE_BONES = ("SKEL_Head", "SKEL_Spine3", "SKEL_Spine1", "SKEL_Pelvis")
STUDIO_NUDGE_FILENAME = ".backlot_studio_nudges.json"
MAX_NUDGE_BYTES = 4 * 1024 * 1024
_IK_PIN_NAME_RE = re.compile(
    r"^IKPIN_([a-z0-9_]+)_(left_hand|right_hand|left_foot|right_foot)_to_([a-z0-9_]+)_(.+)$"
)
POLE_HINT_FOR_LIMB = {
    "left_hand": "SKEL_L_Forearm",
    "right_hand": "SKEL_R_Forearm",
    "left_foot": "SKEL_L_Calf",
    "right_foot": "SKEL_R_Calf",
}
REQUIRED_BIPED_BONES = (
    "SKEL_ROOT",
    "SKEL_Pelvis",
    "SKEL_Spine3",
    "SKEL_Head",
    "SKEL_L_UpperArm",
    "SKEL_L_Forearm",
    "SKEL_L_Hand",
    "SKEL_R_UpperArm",
    "SKEL_R_Forearm",
    "SKEL_R_Hand",
    "SKEL_L_Thigh",
    "SKEL_L_Calf",
    "SKEL_L_Foot",
    "SKEL_R_Thigh",
    "SKEL_R_Calf",
    "SKEL_R_Foot",
)

RAGE9_BIPED_V1_BONE_IDS: Dict[str, int] = {
    "SKEL_ROOT": 0,
    "SKEL_Pelvis": 11816,
    "SKEL_Spine0": 23553,
    "SKEL_Spine1": 24816,
    "SKEL_Spine2": 24817,
    "SKEL_Spine3": 24818,
    "SKEL_Neck_1": 39317,
    "SKEL_Head": 31086,
    "SKEL_L_Clavicle": 64729,
    "SKEL_L_UpperArm": 45509,
    "SKEL_L_Forearm": 61163,
    "SKEL_L_Hand": 18905,
    "SKEL_R_Clavicle": 10706,
    "SKEL_R_UpperArm": 40269,
    "SKEL_R_Forearm": 28252,
    "SKEL_R_Hand": 57005,
    "SKEL_L_Thigh": 58271,
    "SKEL_L_Calf": 63931,
    "SKEL_L_Foot": 14201,
    "SKEL_R_Thigh": 51826,
    "SKEL_R_Calf": 36864,
    "SKEL_R_Foot": 52301,
}

# Canonical prop-hand attachment sockets (mirror of `RAGE9_BIPED_V1_PROP_SOCKETS` in
# `crates/backlot-bridge/src/bones.rs`).
RAGE9_BIPED_V1_PROP_SOCKET_IDS: Dict[str, int] = {
    "PH_L_Hand": 60309,
    "PH_R_Hand": 28422,
}

# All 38 canonical finger phalanx bones (mirror of `RAGE9_BIPED_V1_FINGER_BONES` in
# `crates/backlot-bridge/src/bones.rs`).
RAGE9_BIPED_V1_FINGER_BONE_IDS: Dict[str, int] = {
    "SKEL_L_Finger00": 26610,
    "SKEL_L_Finger01": 4089,
    "SKEL_L_Finger02": 4090,
    "SKEL_L_Finger10": 26611,
    "SKEL_L_Finger11": 4169,
    "SKEL_L_Finger12": 4170,
    "SKEL_L_Finger13": 4171,
    "SKEL_L_Finger20": 26612,
    "SKEL_L_Finger21": 4185,
    "SKEL_L_Finger22": 4186,
    "SKEL_L_Finger23": 4187,
    "SKEL_L_Finger30": 26613,
    "SKEL_L_Finger31": 4137,
    "SKEL_L_Finger32": 4138,
    "SKEL_L_Finger33": 4139,
    "SKEL_L_Finger40": 26614,
    "SKEL_L_Finger41": 4153,
    "SKEL_L_Finger42": 4154,
    "SKEL_L_Finger43": 4155,
    "SKEL_R_Finger00": 58866,
    "SKEL_R_Finger01": 64016,
    "SKEL_R_Finger02": 64017,
    "SKEL_R_Finger10": 58867,
    "SKEL_R_Finger11": 64096,
    "SKEL_R_Finger12": 64097,
    "SKEL_R_Finger13": 64098,
    "SKEL_R_Finger20": 58868,
    "SKEL_R_Finger21": 64112,
    "SKEL_R_Finger22": 64113,
    "SKEL_R_Finger23": 64114,
    "SKEL_R_Finger30": 58869,
    "SKEL_R_Finger31": 64064,
    "SKEL_R_Finger32": 64065,
    "SKEL_R_Finger33": 64066,
    "SKEL_R_Finger40": 58870,
    "SKEL_R_Finger41": 64080,
    "SKEL_R_Finger42": 64081,
    "SKEL_R_Finger43": 64082,
}

# Full 62-bone extended registry (22 core + 2 `PH_*_Hand` + 38 fingers), 1-to-1 with
# `RAGE9_BIPED_V1_EXTENDED_BONES` in `crates/backlot-bridge/src/bones.rs`.
RAGE9_BIPED_V1_EXTENDED_BONE_IDS: Dict[str, int] = {
    **RAGE9_BIPED_V1_BONE_IDS,
    **RAGE9_BIPED_V1_PROP_SOCKET_IDS,
    **RAGE9_BIPED_V1_FINGER_BONE_IDS,
}

MIXAMO_TO_RAGE9_BONE_MAP: Dict[str, str] = {
    "mixamorig:Root": "SKEL_ROOT",
    "mixamorig:Hips": "SKEL_Pelvis",
    "mixamorig:Spine": "SKEL_Spine0",
    "mixamorig:Spine1": "SKEL_Spine1",
    "mixamorig:Spine2": "SKEL_Spine3",
    "mixamorig:Spine3": "SKEL_Spine3",
    "mixamorig:Neck": "SKEL_Neck_1",
    "mixamorig:Head": "SKEL_Head",
    "mixamorig:LeftShoulder": "SKEL_L_Clavicle",
    "mixamorig:LeftArm": "SKEL_L_UpperArm",
    "mixamorig:LeftForeArm": "SKEL_L_Forearm",
    "mixamorig:LeftHand": "SKEL_L_Hand",
    "mixamorig:RightShoulder": "SKEL_R_Clavicle",
    "mixamorig:RightArm": "SKEL_R_UpperArm",
    "mixamorig:RightForeArm": "SKEL_R_Forearm",
    "mixamorig:RightHand": "SKEL_R_Hand",
    "mixamorig:LeftUpLeg": "SKEL_L_Thigh",
    "mixamorig:LeftLeg": "SKEL_L_Calf",
    "mixamorig:LeftFoot": "SKEL_L_Foot",
    "mixamorig:RightUpLeg": "SKEL_R_Thigh",
    "mixamorig:RightLeg": "SKEL_R_Calf",
    "mixamorig:RightFoot": "SKEL_R_Foot",
}

BVH_STANDARD_TO_RAGE9_BONE_MAP: Dict[str, str] = {
    "Root": "SKEL_ROOT",
    "root": "SKEL_ROOT",
    "Reference": "SKEL_ROOT",
    "Hips": "SKEL_Pelvis",
    "hips": "SKEL_Pelvis",
    "Pelvis": "SKEL_Pelvis",
    "pelvis": "SKEL_Pelvis",
    "Spine": "SKEL_Spine0",
    "spine": "SKEL_Spine0",
    "LowerBack": "SKEL_Spine0",
    "Waist": "SKEL_Spine0",
    "Spine1": "SKEL_Spine1",
    "spine1": "SKEL_Spine1",
    "Spine_01": "SKEL_Spine1",
    "Spine2": "SKEL_Spine2",
    "spine2": "SKEL_Spine2",
    "Chest": "SKEL_Spine2",
    "chest": "SKEL_Spine2",
    "Spine3": "SKEL_Spine3",
    "spine3": "SKEL_Spine3",
    "UpperChest": "SKEL_Spine3",
    "upper_chest": "SKEL_Spine3",
    "Neck": "SKEL_Neck_1",
    "neck": "SKEL_Neck_1",
    "Neck1": "SKEL_Neck_1",
    "Head": "SKEL_Head",
    "head": "SKEL_Head",
    "LeftShoulder": "SKEL_L_Clavicle",
    "LeftCollar": "SKEL_L_Clavicle",
    "L_Clavicle": "SKEL_L_Clavicle",
    "clavicle_l": "SKEL_L_Clavicle",
    "shoulder.L": "SKEL_L_Clavicle",
    "LeftArm": "SKEL_L_UpperArm",
    "LeftUpperArm": "SKEL_L_UpperArm",
    "L_UpperArm": "SKEL_L_UpperArm",
    "upperarm_l": "SKEL_L_UpperArm",
    "upper_arm.L": "SKEL_L_UpperArm",
    "LeftForeArm": "SKEL_L_Forearm",
    "LeftLowerArm": "SKEL_L_Forearm",
    "L_Forearm": "SKEL_L_Forearm",
    "lowerarm_l": "SKEL_L_Forearm",
    "forearm.L": "SKEL_L_Forearm",
    "LeftHand": "SKEL_L_Hand",
    "L_Hand": "SKEL_L_Hand",
    "hand_l": "SKEL_L_Hand",
    "hand.L": "SKEL_L_Hand",
    "RightShoulder": "SKEL_R_Clavicle",
    "RightCollar": "SKEL_R_Clavicle",
    "R_Clavicle": "SKEL_R_Clavicle",
    "clavicle_r": "SKEL_R_Clavicle",
    "shoulder.R": "SKEL_R_Clavicle",
    "RightArm": "SKEL_R_UpperArm",
    "RightUpperArm": "SKEL_R_UpperArm",
    "R_UpperArm": "SKEL_R_UpperArm",
    "upperarm_r": "SKEL_R_UpperArm",
    "upper_arm.R": "SKEL_R_UpperArm",
    "RightForeArm": "SKEL_R_Forearm",
    "RightLowerArm": "SKEL_R_Forearm",
    "R_Forearm": "SKEL_R_Forearm",
    "lowerarm_r": "SKEL_R_Forearm",
    "forearm.R": "SKEL_R_Forearm",
    "RightHand": "SKEL_R_Hand",
    "R_Hand": "SKEL_R_Hand",
    "hand_r": "SKEL_R_Hand",
    "hand.R": "SKEL_R_Hand",
    "LeftUpLeg": "SKEL_L_Thigh",
    "LeftThigh": "SKEL_L_Thigh",
    "L_Thigh": "SKEL_L_Thigh",
    "thigh_l": "SKEL_L_Thigh",
    "thigh.L": "SKEL_L_Thigh",
    "LeftLeg": "SKEL_L_Calf",
    "LeftShin": "SKEL_L_Calf",
    "LeftLowerLeg": "SKEL_L_Calf",
    "L_Calf": "SKEL_L_Calf",
    "calf_l": "SKEL_L_Calf",
    "shin.L": "SKEL_L_Calf",
    "LeftFoot": "SKEL_L_Foot",
    "L_Foot": "SKEL_L_Foot",
    "foot_l": "SKEL_L_Foot",
    "foot.L": "SKEL_L_Foot",
    "RightUpLeg": "SKEL_R_Thigh",
    "RightThigh": "SKEL_R_Thigh",
    "R_Thigh": "SKEL_R_Thigh",
    "thigh_r": "SKEL_R_Thigh",
    "thigh.R": "SKEL_R_Thigh",
    "RightLeg": "SKEL_R_Calf",
    "RightShin": "SKEL_R_Calf",
    "RightLowerLeg": "SKEL_R_Calf",
    "R_Calf": "SKEL_R_Calf",
    "calf_r": "SKEL_R_Calf",
    "shin.R": "SKEL_R_Calf",
    "RightFoot": "SKEL_R_Foot",
    "R_Foot": "SKEL_R_Foot",
    "foot_r": "SKEL_R_Foot",
    "foot.R": "SKEL_R_Foot",
    # 3ds Max Character Studio Biped & glTF/Sketchfab (`Bip001 ...`, `bip ...`, `_rootJoint`)
    "_rootJoint": "SKEL_ROOT",
    "bip": "SKEL_ROOT",
    "Bip": "SKEL_ROOT",
    "Bip001": "SKEL_ROOT",
    "Bip01": "SKEL_ROOT",
    "L Clavicle": "SKEL_L_Clavicle",
    "L UpperArm": "SKEL_L_UpperArm",
    "L Forearm": "SKEL_L_Forearm",
    "L Hand": "SKEL_L_Hand",
    "R Clavicle": "SKEL_R_Clavicle",
    "R UpperArm": "SKEL_R_UpperArm",
    "R Forearm": "SKEL_R_Forearm",
    "R Hand": "SKEL_R_Hand",
    "L Thigh": "SKEL_L_Thigh",
    "L Calf": "SKEL_L_Calf",
    "L Foot": "SKEL_L_Foot",
    "R Thigh": "SKEL_R_Thigh",
    "R Calf": "SKEL_R_Calf",
    "R Foot": "SKEL_R_Foot",
    # Rigify (`DEF-*` / `ORG-*` stripped in `_strip_bone_namespace`)
    "spine.001": "SKEL_Spine0",
    "spine.002": "SKEL_Spine1",
    "spine.003": "SKEL_Spine3",
    "spine.004": "SKEL_Neck_1",
    "spine.005": "SKEL_Neck_1",
    "spine.006": "SKEL_Head",
    "pelvis.L": "SKEL_Pelvis",
    "pelvis.R": "SKEL_Pelvis",
    "breast.L": "AUX_chest_L",
    "breast.R": "AUX_chest_R",
    "upper_arm.L.001": "SKEL_L_UpperArm",
    "forearm.L.001": "SKEL_L_Forearm",
    "upper_arm.R.001": "SKEL_R_UpperArm",
    "forearm.R.001": "SKEL_R_Forearm",
    "thigh.L.001": "SKEL_L_Thigh",
    "shin.L.001": "SKEL_L_Calf",
    "thigh.R.001": "SKEL_R_Thigh",
    "shin.R.001": "SKEL_R_Calf",
    "thumb.01.L": "SKEL_L_Finger00",
    "thumb.02.L": "SKEL_L_Finger01",
    "thumb.03.L": "SKEL_L_Finger02",
    "f_index.01.L": "SKEL_L_Finger11",
    "f_index.02.L": "SKEL_L_Finger12",
    "f_index.03.L": "SKEL_L_Finger13",
    "f_middle.01.L": "SKEL_L_Finger21",
    "f_middle.02.L": "SKEL_L_Finger22",
    "f_middle.03.L": "SKEL_L_Finger23",
    "f_ring.01.L": "SKEL_L_Finger31",
    "f_ring.02.L": "SKEL_L_Finger32",
    "f_ring.03.L": "SKEL_L_Finger33",
    "f_pinky.01.L": "SKEL_L_Finger41",
    "f_pinky.02.L": "SKEL_L_Finger42",
    "f_pinky.03.L": "SKEL_L_Finger43",
    "thumb.01.R": "SKEL_R_Finger00",
    "thumb.02.R": "SKEL_R_Finger01",
    "thumb.03.R": "SKEL_R_Finger02",
    "f_index.01.R": "SKEL_R_Finger11",
    "f_index.02.R": "SKEL_R_Finger12",
    "f_index.03.R": "SKEL_R_Finger13",
    "f_middle.01.R": "SKEL_R_Finger21",
    "f_middle.02.R": "SKEL_R_Finger22",
    "f_middle.03.R": "SKEL_R_Finger23",
    "f_ring.01.R": "SKEL_R_Finger31",
    "f_ring.02.R": "SKEL_R_Finger32",
    "f_ring.03.R": "SKEL_R_Finger33",
    "f_pinky.01.R": "SKEL_R_Finger41",
    "f_pinky.02.R": "SKEL_R_Finger42",
    "f_pinky.03.R": "SKEL_R_Finger43",
    # DAZ Genesis 8 / 8.1 / 9
    "hip": "SKEL_Pelvis",
    "abdomenLower": "SKEL_Spine0",
    "abdomenUpper": "SKEL_Spine1",
    "chestLower": "SKEL_Spine2",
    "chestUpper": "SKEL_Spine3",
    "neckLower": "SKEL_Neck_1",
    "neckUpper": "SKEL_Neck_1",
    "lCollar": "SKEL_L_Clavicle",
    "lShldrBend": "SKEL_L_UpperArm",
    "lForearmBend": "SKEL_L_Forearm",
    "lHand": "SKEL_L_Hand",
    "rCollar": "SKEL_R_Clavicle",
    "rShldrBend": "SKEL_R_UpperArm",
    "rForearmBend": "SKEL_R_Forearm",
    "rHand": "SKEL_R_Hand",
    "lThighBend": "SKEL_L_Thigh",
    "lShin": "SKEL_L_Calf",
    "lFoot": "SKEL_L_Foot",
    "rThighBend": "SKEL_R_Thigh",
    "rShin": "SKEL_R_Calf",
    "rFoot": "SKEL_R_Foot",
    "lThumb1": "SKEL_L_Finger00",
    "lThumb2": "SKEL_L_Finger01",
    "lThumb3": "SKEL_L_Finger02",
    "lIndex1": "SKEL_L_Finger11",
    "lIndex2": "SKEL_L_Finger12",
    "lIndex3": "SKEL_L_Finger13",
    "lMid1": "SKEL_L_Finger21",
    "lMid2": "SKEL_L_Finger22",
    "lMid3": "SKEL_L_Finger23",
    "lRing1": "SKEL_L_Finger31",
    "lRing2": "SKEL_L_Finger32",
    "lRing3": "SKEL_L_Finger33",
    "lPinky1": "SKEL_L_Finger41",
    "lPinky2": "SKEL_L_Finger42",
    "lPinky3": "SKEL_L_Finger43",
    "rThumb1": "SKEL_R_Finger00",
    "rThumb2": "SKEL_R_Finger01",
    "rThumb3": "SKEL_R_Finger02",
    "rIndex1": "SKEL_R_Finger11",
    "rIndex2": "SKEL_R_Finger12",
    "rIndex3": "SKEL_R_Finger13",
    "rMid1": "SKEL_R_Finger21",
    "rMid2": "SKEL_R_Finger22",
    "rMid3": "SKEL_R_Finger23",
    "rRing1": "SKEL_R_Finger31",
    "rRing2": "SKEL_R_Finger32",
    "rRing3": "SKEL_R_Finger33",
    "rPinky1": "SKEL_R_Finger41",
    "rPinky2": "SKEL_R_Finger42",
    "rPinky3": "SKEL_R_Finger43",
    # Cascadeur standard biped
    "stomach": "SKEL_Spine1",
    "neck_01": "SKEL_Neck_1",
    "upperarm_l": "SKEL_L_UpperArm",
    "lowerarm_l": "SKEL_L_Forearm",
    "upperarm_r": "SKEL_R_UpperArm",
    "lowerarm_r": "SKEL_R_Forearm",
    # Mixamo fingers (after namespace strip)
    "LeftHandThumb1": "SKEL_L_Finger00",
    "LeftHandThumb2": "SKEL_L_Finger01",
    "LeftHandThumb3": "SKEL_L_Finger02",
    "LeftHandIndex1": "SKEL_L_Finger11",
    "LeftHandIndex2": "SKEL_L_Finger12",
    "LeftHandIndex3": "SKEL_L_Finger13",
    "LeftHandMiddle1": "SKEL_L_Finger21",
    "LeftHandMiddle2": "SKEL_L_Finger22",
    "LeftHandMiddle3": "SKEL_L_Finger23",
    "LeftHandRing1": "SKEL_L_Finger31",
    "LeftHandRing2": "SKEL_L_Finger32",
    "LeftHandRing3": "SKEL_L_Finger33",
    "LeftHandPinky1": "SKEL_L_Finger41",
    "LeftHandPinky2": "SKEL_L_Finger42",
    "LeftHandPinky3": "SKEL_L_Finger43",
    "RightHandThumb1": "SKEL_R_Finger00",
    "RightHandThumb2": "SKEL_R_Finger01",
    "RightHandThumb3": "SKEL_R_Finger02",
    "RightHandIndex1": "SKEL_R_Finger11",
    "RightHandIndex2": "SKEL_R_Finger12",
    "RightHandIndex3": "SKEL_R_Finger13",
    "RightHandMiddle1": "SKEL_R_Finger21",
    "RightHandMiddle2": "SKEL_R_Finger22",
    "RightHandMiddle3": "SKEL_R_Finger23",
    "RightHandRing1": "SKEL_R_Finger31",
    "RightHandRing2": "SKEL_R_Finger32",
    "RightHandRing3": "SKEL_R_Finger33",
    "RightHandPinky1": "SKEL_R_Finger41",
    "RightHandPinky2": "SKEL_R_Finger42",
    "RightHandPinky3": "SKEL_R_Finger43",
}


_SPINE3_CANDIDATE_NAMES = frozenset({"SKEL_Spine3", "Spine3", "spine3", "UpperChest", "upper_chest"})
_SPINE2_CANDIDATE_NAMES = frozenset({"SKEL_Spine2", "Spine2", "spine2", "Chest", "chest"})
_SPINE1_CANDIDATE_NAMES = frozenset({"Spine1", "spine1", "Spine_01"})


def _strip_bone_namespace(raw_name: str) -> str:
    s = re.sub(r"^(?:mixamorig\d*[:_]|Armature\||DEF-|ORG-)", "", raw_name)
    # Strip trailing glTF/Sketchfab numeric joint suffixes (`_00`, `_01`, `_02`, `_010`, `_029`),
    # preserving single-digit canonical suffixes like `SKEL_Neck_1`.
    s = re.sub(r"_\d{2,}$", "", s)
    # Strip case-insensitive 3ds Max Biped prefix (`Bip001 `, `Bip01 `, `bip `, `bip_`) when followed by a bone name.
    s = re.sub(r"^(?:[Bb]ip0*\d*)[\s_-]+", "", s)
    return s


def _has_explicit_spine2(all_bone_names: Optional[Iterable[str]]) -> bool:
    if all_bone_names is None:
        return False
    for name in all_bone_names:
        if name in _SPINE2_CANDIDATE_NAMES or _strip_bone_namespace(name) in _SPINE2_CANDIDATE_NAMES:
            return True
    return False


def _has_explicit_spine3(all_bone_names: Optional[Iterable[str]]) -> bool:
    if all_bone_names is None:
        return False
    for name in all_bone_names:
        if name in _SPINE3_CANDIDATE_NAMES or _strip_bone_namespace(name) in _SPINE3_CANDIDATE_NAMES:
            return True
    return False


def _remap_bone_name(raw_name: str, all_bone_names: Optional[Iterable[str]] = None) -> str:
    """Map Mixamo, standard BVH, 3ds Max Biped, or Sketchfab glTF bone names to canonical `rage9_biped_v1` names.

    When `all_bone_names` is supplied:
    - 4-spine rigs (`Spine`/`Spine1`/`Spine2`/`Spine3`): `Spine2` -> `SKEL_Spine2`, `Spine3` -> `SKEL_Spine3`.
    - 3-spine rigs (`Spine`/`Spine1`/`Spine2` with no `Spine3`/`UpperChest`): `Spine2`/`Chest` -> `SKEL_Spine3`.
    - 2-spine rigs (`Spine`/`Spine1` with no `Spine2`/`Chest` or `Spine3`/`UpperChest`): `Spine1` -> `SKEL_Spine3`.
    """
    if raw_name in RAGE9_BIPED_V1_EXTENDED_BONE_IDS:
        return raw_name

    stripped = _strip_bone_namespace(raw_name)
    if all_bone_names is not None:
        if raw_name in _SPINE2_CANDIDATE_NAMES or stripped in _SPINE2_CANDIDATE_NAMES:
            return "SKEL_Spine2" if _has_explicit_spine3(all_bone_names) else "SKEL_Spine3"
        if raw_name in _SPINE1_CANDIDATE_NAMES or stripped in _SPINE1_CANDIDATE_NAMES:
            if not _has_explicit_spine2(all_bone_names) and not _has_explicit_spine3(all_bone_names):
                return "SKEL_Spine3"

    if raw_name in MIXAMO_TO_RAGE9_BONE_MAP:
        return MIXAMO_TO_RAGE9_BONE_MAP[raw_name]
    if raw_name in BVH_STANDARD_TO_RAGE9_BONE_MAP:
        return BVH_STANDARD_TO_RAGE9_BONE_MAP[raw_name]

    if stripped in RAGE9_BIPED_V1_EXTENDED_BONE_IDS:
        return stripped
    mixamo_key = f"mixamorig:{stripped}"
    if mixamo_key in MIXAMO_TO_RAGE9_BONE_MAP:
        return MIXAMO_TO_RAGE9_BONE_MAP[mixamo_key]
    if stripped in BVH_STANDARD_TO_RAGE9_BONE_MAP:
        return BVH_STANDARD_TO_RAGE9_BONE_MAP[stripped]
    return raw_name


def _canonical_bone_set(bone_names: Iterable[str]) -> Set[str]:
    """Resolve a rig's bone names into canonical `rage9_biped_v1` names with 2/3-spine & root tolerance."""
    names_list = list(bone_names)
    mapped = {_remap_bone_name(b, names_list) for b in names_list}
    # Standard Mixamo / BVH rigs often omit SKEL_ROOT (using Hips/SKEL_Pelvis as top bone);
    # the exporter synthesizes identity root / object-root motion cleanly.
    if "SKEL_Pelvis" in mapped and "SKEL_ROOT" not in mapped:
        mapped.add("SKEL_ROOT")
    # Also tolerate already-renamed 3-spine rigs that have SKEL_Spine2 as upper chest without SKEL_Spine3.
    if "SKEL_Spine2" in mapped and "SKEL_Spine3" not in mapped:
        mapped.add("SKEL_Spine3")
    return mapped


def _missing_required_biped_bones(bone_names: Iterable[str]) -> List[str]:
    """Return any required canonical biped bones missing after Mixamo/BVH remapping & 3-spine tolerance."""
    effective = _canonical_bone_set(bone_names)
    return [b for b in REQUIRED_BIPED_BONES if b not in effective]

MAX_BCLIP_BONES = 256
TRANSLATION_ENABLED_BONES = frozenset({"SKEL_ROOT", "SKEL_Pelvis"})
TRANSLATION_ENABLED_PREFIXES = ("FB_", "FACIAL_", "FACE_", "AUX_")
CONTROL_RIG_BONE_PREFIXES = ("CTRL_", "MCH_")
SECONDARY_PHYSICS_BONE_PREFIXES = ("PH_", "MH_", "CLOTH_", "HAIR_")
_CORE_ROTATION_ONLY_BONES = frozenset(RAGE9_BIPED_V1_EXTENDED_BONE_IDS.keys()) - TRANSLATION_ENABLED_BONES
_CANONICAL_BONE_IDS = frozenset(RAGE9_BIPED_V1_EXTENDED_BONE_IDS.values()) | {0}


def _is_control_rig_bone(bone_name: str, dbone: Any = None, pbone: Any = None) -> bool:
    """Return True if a bone is a non-deforming animator control/mechanism bone (`CTRL_*`, `MCH_*`)."""
    if str(bone_name or "").upper().startswith(CONTROL_RIG_BONE_PREFIXES):
        return True
    if dbone is not None and hasattr(dbone, "get") and dbone.get("backlot_control_bone", False):
        return True
    if pbone is not None and hasattr(pbone, "get") and pbone.get("backlot_control_bone", False):
        return True
    return False


def extract_translation_enabled_bones_from_body_profile(
    profile_or_toml: Optional[Union[str, Path, Dict[str, Any]]],
) -> Set[str]:
    """Extract custom auxiliary/orifice bone names eligible for local translation export from a
    `body_profile.toml` dict, path, or raw TOML string.

    Includes all bone names mapped under `[aux_bones]` (`@role:aux.*` entries) and any explicit
    `translation_enabled_bones` list if present. Core humanoid limb/spine bones are excluded.
    """
    if profile_or_toml is None:
        return set()
    parsed: Optional[Dict[str, Any]] = None
    if isinstance(profile_or_toml, dict):
        parsed = profile_or_toml
    elif isinstance(profile_or_toml, Path):
        if profile_or_toml.is_file() and tomllib is not None:
            parsed = tomllib.loads(profile_or_toml.read_text(encoding="utf-8"))
    elif isinstance(profile_or_toml, str):
        raw = profile_or_toml.strip()
        if raw:
            p = Path(raw)
            if p.is_file() and tomllib is not None:
                parsed = tomllib.loads(p.read_text(encoding="utf-8"))
            elif tomllib is not None and ("=" in raw or "[" in raw):
                parsed = tomllib.loads(raw)
    if not isinstance(parsed, dict):
        return set()

    out: Set[str] = set()
    aux_bones = parsed.get("aux_bones")
    if isinstance(aux_bones, dict):
        for role_key, bone_val in aux_bones.items():
            if not str(role_key).startswith("@role:aux."):
                continue
            if isinstance(bone_val, str) and bone_val.strip():
                b = bone_val.strip()
                if b not in _CORE_ROTATION_ONLY_BONES:
                    out.add(b)
            elif isinstance(bone_val, (list, tuple)):
                for item in bone_val:
                    b = str(item).strip()
                    if b and b not in _CORE_ROTATION_ONLY_BONES:
                        out.add(b)
    explicit_list = parsed.get("translation_enabled_bones")
    if isinstance(explicit_list, (list, tuple)):
        for item in explicit_list:
            b = str(item).strip()
            if b and b not in _CORE_ROTATION_ONLY_BONES:
                out.add(b)
    return out


def is_translation_enabled_bone(
    bone_name: str,
    canonical_name: Optional[str] = None,
    root_bone_name: str = "SKEL_ROOT",
    extra_translation_bones: Optional[Iterable[str]] = None,
    bone_role: Optional[str] = None,
    explicit_enable: Optional[bool] = None,
) -> bool:
    """Return True if a bone should export local translation tracks alongside rotations in `.bclip`.

    - Always True for `SKEL_ROOT`, `SKEL_Pelvis`, and `root_bone_name`.
    - Always False for core humanoid limb/spine/hand/finger bones (`SKEL_Spine*`, `SKEL_*_UpperArm`,
      `SKEL_*_Forearm`, `SKEL_*_Hand`, `SKEL_*_Thigh`, `SKEL_*_Calf`, `SKEL_*_Foot`, `SKEL_*_Finger*`,
      `SKEL_Head`, `SKEL_Neck_1`, `PH_*_Hand`) unless `explicit_enable=True`, so runtime proportion
      retargeting preserves native ped rest bone lengths.
    - True for facial bones (`FB_*`, `FACIAL_*`, `FACE_*`), custom auxiliary/orifice bones (`AUX_*`),
      bones tagged with `@role:aux.*` (via `bone_role` or `classify_aux_bone_role_pure`), and bones
      declared in `body_profile.toml` (`extra_translation_bones`).
    """
    if explicit_enable is not None:
        return bool(explicit_enable)

    raw = str(bone_name or "").strip()
    if not raw:
        return False
    canon = str(canonical_name or raw).strip()

    if raw in TRANSLATION_ENABLED_BONES or canon in TRANSLATION_ENABLED_BONES:
        return True
    if raw == root_bone_name or canon == root_bone_name:
        return True

    # Core humanoid limb/spine/head/finger/socket bones stay rotations-only.
    if raw in _CORE_ROTATION_ONLY_BONES or canon in _CORE_ROTATION_ONLY_BONES:
        return False

    if extra_translation_bones is not None:
        extra_set = set(extra_translation_bones)
        if raw in extra_set or canon in extra_set:
            return True

    upper_raw = raw.upper()
    upper_canon = canon.upper()
    if upper_raw.startswith(TRANSLATION_ENABLED_PREFIXES) or upper_canon.startswith(TRANSLATION_ENABLED_PREFIXES):
        return True

    if bone_role is not None and str(bone_role).strip().lower().startswith("@role:aux."):
        return True

    classified = classify_aux_bone_role_pure(raw)
    if classified is not None and classified.startswith("@role:aux."):
        return True

    return False


def encode_source_pelvis_height_mm(pelvis_z_m: Optional[float]) -> int:
    """Encode rest pelvis height in meters into `.bclip` header `reserved` u16 (`300..=2000`, `0` if unavailable)."""
    if pelvis_z_m is None:
        return 0
    try:
        val = float(pelvis_z_m)
    except (TypeError, ValueError):
        return 0
    if not math.isfinite(val) or val <= 0.0:
        return 0
    mm = int(round(val * 1000.0))
    return max(MIN_PELVIS_HEIGHT_MM, min(MAX_PELVIS_HEIGHT_MM, mm))


def decode_source_pelvis_height_mm(reserved_u16: int) -> Optional[int]:
    """Decode `.bclip` header `reserved` u16 into `source_pelvis_height_mm` (`None` if legacy/0)."""
    val = int(reserved_u16)
    if MIN_PELVIS_HEIGHT_MM <= val <= MAX_PELVIS_HEIGHT_MM:
        return val
    return None
_POSE_BONE_FPATH_RE = re.compile(
    r'^pose\.bones\[(?:"((?:[^"\\]|\\.)*)"|\'((?:[^\'\\]|\\.)*)\')\]\.'
    r"(location|rotation_quaternion|rotation_euler|rotation_axis_angle|scale)\b"
)

_STUDIO_PROC: Optional[subprocess.Popen[Any]] = None
_STUDIO_PORT: int = 7878
_LAST_EXPORT_DIR: Optional[str] = None


@dataclass
class RoleData:
    slot: str
    anim_dict: str
    bone_mask: str = "full_body_locomotion"
    allow_pelvis_compensation: bool = True
    max_knee_flex_deg: float = 48.0
    bones: List[str] = field(default_factory=list)
    bclip_path: Optional[str] = None


@dataclass
class BclipBoneTrack:
    bone_id: int
    translations: Optional[List[Tuple[float, float, float]]] = None
    rotations: Optional[List[Tuple[float, float, float, float]]] = None


@dataclass
class BclipMarker:
    time_ms: int
    kind: int
    name: str


@dataclass
class BclipData:
    clip_name: str
    fps: int
    frame_count: int
    duration_ms: int
    looping: bool = False
    additive: bool = False
    tpose_reference: bool = False
    source_pelvis_height_mm: int = 0
    tracks: List[BclipBoneTrack] = field(default_factory=list)
    root_motion: Optional[List[Tuple[float, float, float, float]]] = None
    markers: List[BclipMarker] = field(default_factory=list)


@dataclass
class IkPinData:
    source_role: str
    limb: str
    target_role: str
    target_bone: str
    offset_local: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    weight_curve: List[List[float]] = field(default_factory=lambda: [[0.0, 1.0]])


@dataclass
class WindowData:
    kind: str
    role: str
    start_sec: float
    end_sec: float
    input_action: Optional[str] = None


@dataclass
class KeyframeData:
    time_sec: float
    kind: str
    role: str
    params: Dict[str, Any] = field(default_factory=dict)
    garment_slot: Optional[str] = None
    garment_state: Optional[str] = None


@dataclass
class RootMotionMetrics:
    bone: str = "SKEL_ROOT"
    displacement_m: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    horizontal_distance_m: float = 0.0
    avg_speed_mps: float = 0.0
    peak_speed_mps: float = 0.0
    yaw_delta_deg: float = 0.0
    start_world: Optional[Tuple[float, float, float, float]] = None


@dataclass
class SocketData:
    name: str
    parent_bone: str
    offset_local: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    rotation_deg: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    proxy_part: Optional[str] = None
    kind: str = "point"
    entry_radius_m: Optional[float] = None
    entry_radius_x_m: Optional[float] = None
    entry_radius_z_m: Optional[float] = None
    funnel_depth_m: Optional[float] = None
    funnel_flare_ratio: Optional[float] = None
    keep_out_normal_local: Optional[Tuple[float, float, float]] = None
    keep_out_clearance_m: Optional[float] = None
    entry_yield_threshold: Optional[float] = None
    min_depth_m: Optional[float] = None
    max_depth_m: Optional[float] = None
    curve_bend_deg: Optional[Tuple[float, float]] = None
    chain_bones: Optional[List[str]] = None
    segment_radii_m: Optional[List[float]] = None
    max_bend_per_joint_deg: Optional[float] = None
    patch_radii_m: Optional[Tuple[float, float, float]] = None
    compliance: Optional[float] = None
    max_squish_mm: Optional[float] = None
    sdf_path: Optional[str] = None
    anchor_landmark: Optional[str] = None
    grasp_archetype: Optional[str] = None
    contact_archetype: Optional[str] = None
    soft_tissue_profile: Optional[str] = None


@dataclass
class ContactAnchorData:
    source_role: str
    target_role: str
    kind: str
    offset_local: List[float] = field(default_factory=lambda: [0.0, 0.0, 0.0])
    source_bone: Optional[str] = None
    target_bone: Optional[str] = None


@dataclass
class NodeData:
    id: str
    start_frame: int
    end_frame: int
    duration_sec: float
    looping: bool = False
    posture_in: str = "standing"
    posture_out: str = "standing"
    contact_anchor: Optional[ContactAnchorData] = None
    ik_pins: List[IkPinData] = field(default_factory=list)
    windows: List[WindowData] = field(default_factory=list)
    keyframes: List[KeyframeData] = field(default_factory=list)
    root_motion: Dict[str, RootMotionMetrics] = field(default_factory=dict)
    bclips: Dict[str, BclipData] = field(default_factory=dict)


@dataclass
class SceneExportData:
    pack_id: str
    pack_name: str
    pack_version: str
    scene_id: str
    display_name: str
    fps: int
    unit_scale: float
    roles: List[RoleData]
    nodes: List[NodeData]
    sockets: List[SocketData] = field(default_factory=list)
    capture_radius_m: Optional[float] = None
    move_speed: str = "walk"
    max_slope_deg: float = 15.0
    visibility_tags: List[str] = field(default_factory=list)
    allowed_anchors: List[str] = field(default_factory=lambda: ["open_ground"])
    paired_take: Optional[Dict[str, Any]] = None


def _toml_str(val: str) -> str:
    escaped = val.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _toml_val(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, int):
        return str(val)
    if isinstance(val, float):
        return f"{val:.4f}".rstrip("0").rstrip(".") if "." in f"{val:.4f}" else f"{val:.1f}"
    if isinstance(val, str):
        return _toml_str(val)
    if isinstance(val, list):
        return "[" + ", ".join(_toml_val(x) for x in val) + "]"
    return _toml_str(str(val))


def _clamp(value: float, lo: float, hi: float) -> float:
    return max(lo, min(hi, value))


_BCLIP_MAGIC = b"BCLP"
_BCLIP_VERSION = 1
_BCLIP_HEADER_STRUCT = struct.Struct("<4sHHHHIHHIQ")
_BCLIP_TRACK_DESC_STRUCT = struct.Struct("<HH")
_BCLIP_VEC3_I16_STRUCT = struct.Struct("<hhh")
_BCLIP_VEC4_I16_STRUCT = struct.Struct("<hhhh")
_BCLIP_MARKER_STRUCT = struct.Struct("<IHH")
_BCLIP_TRAILER_STRUCT = struct.Struct("<Q")


def _fnv1a_64(data: bytes) -> int:
    """Compute 64-bit FNV-1a hash (offset 0xcbf29ce484222325, prime 0x00000100000001b3)."""
    h = 0xCBF29CE484222325
    for b in data:
        h ^= b
        h = (h * 0x00000100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def resolve_bclip_bone_id(bone_name: str, used_ids: Optional[Set[int]] = None) -> int:
    """Return the exact canonical u16 ID for any of the 62 extended `rage9_biped_v1` bones (22 core,
    `PH_{L,R}_Hand`, 38 fingers), or a deterministic non-colliding u16 ID for non-canonical bones."""
    canonical = RAGE9_BIPED_V1_EXTENDED_BONE_IDS.get(bone_name)
    if canonical is not None:
        if used_ids is not None:
            used_ids.add(canonical)
        return canonical

    h = _fnv1a_64(bone_name.encode("utf-8"))
    cand = ((h >> 48) ^ (h >> 32) ^ (h >> 16) ^ h) & 0xFFFF
    blocked = _CANONICAL_BONE_IDS | (used_ids if used_ids is not None else set())
    for _ in range(0x10000):
        if cand != 0 and cand not in blocked:
            if used_ids is not None:
                used_ids.add(cand)
            return cand
        cand = (cand + 1) & 0xFFFF
    raise ValueError(f"Exhausted u16 bone_id space while resolving '{bone_name}'")


def _is_secondary_physics_bone(bone_name: str) -> bool:
    if bone_name in RAGE9_BIPED_V1_PROP_SOCKET_IDS:
        return False
    return bone_name.upper().startswith(SECONDARY_PHYSICS_BONE_PREFIXES)


def _clamp_i16(val: int) -> int:
    return max(-32767, min(32767, val))


def _quantize_half_mm(meters: float) -> int:
    return _clamp_i16(int(round(meters * 2000.0)))


def _quantize_quat_i16(qx: float, qy: float, qz: float, qw: float) -> Tuple[int, int, int, int]:
    norm = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
    if norm < 1e-12:
        qx, qy, qz, qw = 0.0, 0.0, 0.0, 1.0
    else:
        inv = 1.0 / norm
        qx, qy, qz, qw = qx * inv, qy * inv, qz * inv, qw * inv
    return (
        _clamp_i16(int(round(qx * 32767.0))),
        _clamp_i16(int(round(qy * 32767.0))),
        _clamp_i16(int(round(qz * 32767.0))),
        _clamp_i16(int(round(qw * 32767.0))),
    )


def _quantize_centideg(deg: float) -> int:
    return _clamp_i16(int(round(deg * 100.0)))


def serialize_bclip(clip: BclipData) -> bytes:
    """Serialize a BclipData into canonical BCLP v1 binary bytes."""
    if not (1 <= clip.fps <= 240):
        raise ValueError(f"bclip fps out of range [1, 240]: {clip.fps}")
    if not (0 <= len(clip.tracks) <= MAX_BCLIP_BONES):
        raise ValueError(f"bclip bone_count out of range [0, {MAX_BCLIP_BONES}]: {len(clip.tracks)}")
    if not (1 <= clip.frame_count <= 18000):
        raise ValueError(f"bclip frame_count out of range [1, 18000]: {clip.frame_count}")
    if not (0 <= len(clip.markers) <= 512):
        raise ValueError(f"bclip marker_count out of range [0, 512]: {len(clip.markers)}")

    has_root_motion = clip.root_motion is not None
    flags = (
        (1 if clip.looping else 0)
        | (2 if has_root_motion else 0)
        | (4 if clip.additive else 0)
        | (8 if clip.tpose_reference else 0)
    )
    clip_id_hash = _fnv1a_64(clip.clip_name.encode("utf-8"))
    raw_pelvis_mm = int(getattr(clip, "source_pelvis_height_mm", 0) or 0)
    reserved_u16 = (
        0
        if raw_pelvis_mm <= 0
        else max(MIN_PELVIS_HEIGHT_MM, min(MAX_PELVIS_HEIGHT_MM, raw_pelvis_mm))
    )

    buf = bytearray()
    buf.extend(
        _BCLIP_HEADER_STRUCT.pack(
            _BCLIP_MAGIC,
            _BCLIP_VERSION,
            flags,
            clip.fps,
            len(clip.tracks),
            clip.frame_count,
            len(clip.markers),
            reserved_u16,
            clip.duration_ms,
            clip_id_hash,
        )
    )

    for track in clip.tracks:
        track_flags = (
            (1 if track.translations is not None else 0)
            | (2 if track.rotations is not None else 0)
        )
        buf.extend(_BCLIP_TRACK_DESC_STRUCT.pack(track.bone_id, track_flags))

    for track in clip.tracks:
        if track.translations is not None:
            if len(track.translations) != clip.frame_count:
                raise ValueError(
                    f"Track {track.bone_id} translation count {len(track.translations)} != {clip.frame_count}"
                )
            for tx, ty, tz in track.translations:
                buf.extend(
                    _BCLIP_VEC3_I16_STRUCT.pack(
                        _quantize_half_mm(tx),
                        _quantize_half_mm(ty),
                        _quantize_half_mm(tz),
                    )
                )
        if track.rotations is not None:
            if len(track.rotations) != clip.frame_count:
                raise ValueError(
                    f"Track {track.bone_id} rotation count {len(track.rotations)} != {clip.frame_count}"
                )
            for qx, qy, qz, qw in track.rotations:
                buf.extend(_BCLIP_VEC4_I16_STRUCT.pack(*_quantize_quat_i16(qx, qy, qz, qw)))

    if clip.root_motion is not None:
        if len(clip.root_motion) != clip.frame_count:
            raise ValueError(
                f"Root motion count {len(clip.root_motion)} != {clip.frame_count}"
            )
        for dx, dy, dz, dyaw in clip.root_motion:
            buf.extend(
                _BCLIP_VEC4_I16_STRUCT.pack(
                    _quantize_half_mm(dx),
                    _quantize_half_mm(dy),
                    _quantize_half_mm(dz),
                    _quantize_centideg(dyaw),
                )
            )

    for marker in clip.markers:
        name_bytes = marker.name.encode("utf-8")
        if len(name_bytes) > 128:
            raise ValueError(f"Marker name exceeds 128 UTF-8 bytes: {marker.name}")
        buf.extend(_BCLIP_MARKER_STRUCT.pack(marker.time_ms, marker.kind, len(name_bytes)))
        buf.extend(name_bytes)

    checksum = _fnv1a_64(bytes(buf))
    buf.extend(_BCLIP_TRAILER_STRUCT.pack(checksum))
    return bytes(buf)


def write_bclip(clip: BclipData, path: Path) -> Path:
    """Serialize and write a BclipData file to `path`."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(serialize_bclip(clip))
    return path


def verify_bclip_bytes(raw: bytes) -> Dict[str, Any]:
    """Verify magic, version, structural offsets, and FNV-1a trailer checksum of a `.bclip` buffer."""
    min_len = _BCLIP_HEADER_STRUCT.size + _BCLIP_TRAILER_STRUCT.size
    if len(raw) < min_len:
        raise ValueError(f"bclip buffer too short: {len(raw)} < {min_len}")

    magic, version, flags, fps, bone_count, frame_count, marker_count, reserved, duration_ms, clip_id_hash = (
        _BCLIP_HEADER_STRUCT.unpack_from(raw, 0)
    )
    if magic != _BCLIP_MAGIC:
        raise ValueError(f"Invalid bclip magic: {magic!r}")
    if version != _BCLIP_VERSION:
        raise ValueError(f"Unsupported bclip version: {version}")

    payload_end = len(raw) - _BCLIP_TRAILER_STRUCT.size
    (stored_checksum,) = _BCLIP_TRAILER_STRUCT.unpack_from(raw, payload_end)
    computed_checksum = _fnv1a_64(raw[:payload_end])
    if stored_checksum != computed_checksum:
        raise ValueError(
            f"bclip checksum mismatch: stored=0x{stored_checksum:016x}, computed=0x{computed_checksum:016x}"
        )

    offset = _BCLIP_HEADER_STRUCT.size
    tracks: List[Dict[str, int]] = []
    for _ in range(bone_count):
        if offset + _BCLIP_TRACK_DESC_STRUCT.size > payload_end:
            raise ValueError("Truncated bclip track descriptors")
        bone_id, track_flags = _BCLIP_TRACK_DESC_STRUCT.unpack_from(raw, offset)
        offset += _BCLIP_TRACK_DESC_STRUCT.size
        tracks.append({"bone_id": bone_id, "track_flags": track_flags})

    for t in tracks:
        tflags = t["track_flags"]
        if tflags & 1:
            offset += frame_count * _BCLIP_VEC3_I16_STRUCT.size
        if tflags & 2:
            offset += frame_count * _BCLIP_VEC4_I16_STRUCT.size
        if offset > payload_end:
            raise ValueError("Truncated bclip track sample data")

    if flags & 2:
        offset += frame_count * _BCLIP_VEC4_I16_STRUCT.size
        if offset > payload_end:
            raise ValueError("Truncated bclip root motion table")

    markers: List[Dict[str, Any]] = []
    for _ in range(marker_count):
        if offset + _BCLIP_MARKER_STRUCT.size > payload_end:
            raise ValueError("Truncated bclip marker header")
        time_ms, kind, name_len = _BCLIP_MARKER_STRUCT.unpack_from(raw, offset)
        offset += _BCLIP_MARKER_STRUCT.size
        if name_len > 128 or offset + name_len > payload_end:
            raise ValueError("Invalid or truncated bclip marker name")
        name = raw[offset : offset + name_len].decode("utf-8")
        offset += name_len
        markers.append({"time_ms": time_ms, "kind": kind, "name": name})

    if offset != payload_end:
        raise ValueError(f"bclip payload size mismatch: parsed {offset} != {payload_end}")

    return {
        "magic": magic.decode("ascii"),
        "version": version,
        "flags": flags,
        "looping": bool(flags & 1),
        "has_root_motion": bool(flags & 2),
        "additive": bool(flags & 4),
        "fps": fps,
        "bone_count": bone_count,
        "frame_count": frame_count,
        "marker_count": marker_count,
        "reserved": reserved,
        "source_pelvis_height_mm": decode_source_pelvis_height_mm(reserved),
        "duration_ms": duration_ms,
        "clip_id_hash": clip_id_hash,
        "tracks": tracks,
        "markers": markers,
        "checksum_fnv1a64": stored_checksum,
        "byte_length": len(raw),
    }


def _round_half_away_from_zero(val: float) -> int:
    """Round to nearest integer with halves rounded away from zero (matching Rust `f32::round`)."""
    if val >= 0.0:
        return int(math.floor(val + 0.5))
    return int(math.ceil(val - 0.5))


def _quat_mul(
    a: Tuple[float, float, float, float], b: Tuple[float, float, float, float]
) -> Tuple[float, float, float, float]:
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    )


def _quat_normalize(q: Tuple[float, float, float, float]) -> Tuple[float, float, float, float]:
    norm = math.sqrt(q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3])
    if norm > 1e-12:
        inv = 1.0 / norm
        return (q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv)
    return (0.0, 0.0, 0.0, 1.0)


def _quat_conj(q: Tuple[float, float, float, float]) -> Tuple[float, float, float, float]:
    return (-q[0], -q[1], -q[2], q[3])


def _quat_dot(a: Tuple[float, float, float, float], b: Tuple[float, float, float, float]) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]


def _quat_rotate_vec(
    q: Tuple[float, float, float, float], v: Tuple[float, float, float]
) -> Tuple[float, float, float]:
    qx, qy, qz, qw = _quat_normalize(q)
    vx, vy, vz = v
    # v' = v + 2 * q_xyz x (q_xyz x v + qw * v)
    tx = 2.0 * (qy * vz - qz * vy)
    ty = 2.0 * (qz * vx - qx * vz)
    tz = 2.0 * (qx * vy - qy * vx)
    return (
        vx + qw * tx + (qy * tz - qz * ty),
        vy + qw * ty + (qz * tx - qx * tz),
        vz + qw * tz + (qx * ty - qy * tx),
    )


def _quat_yaw_rad(q: Tuple[float, float, float, float]) -> float:
    """Extract world-Z heading yaw in radians cleanly without XYZ Euler gimbal lock."""
    qx, qy, qz, qw = _quat_normalize(q)
    return math.atan2(2.0 * (qw * qz + qx * qy), 1.0 - 2.0 * (qy * qy + qz * qz))


def _quat_decompose_z_twist_swing(
    q: Tuple[float, float, float, float],
) -> Tuple[Tuple[float, float, float, float], Tuple[float, float, float, float]]:
    """Decompose unit quaternion `q = q_twist_z * q_swing` around world `+Z`.

    `q_twist_z` is a pure world-Z heading yaw `(0, 0, tz, tw)` and `q_swing` is the
    non-yaw basis rotation (e.g. `RotX(+90°)` on unapplied Mixamo FBX imports).
    """
    qn = _quat_normalize(q)
    z_norm = math.hypot(qn[2], qn[3])
    if z_norm > 1e-8:
        q_twist_z = (0.0, 0.0, qn[2] / z_norm, qn[3] / z_norm)
    else:
        q_twist_z = (0.0, 0.0, 0.0, 1.0)
    q_swing = _quat_normalize(_quat_mul(_quat_conj(q_twist_z), qn))
    return q_twist_z, q_swing


def _quat_to_euler_xyz_deg(q: Tuple[float, float, float, float]) -> Tuple[float, float, float]:
    """Convert unit quaternion (x, y, z, w) into extrinsic XYZ Euler angles in degrees."""
    qx, qy, qz, qw = _quat_normalize(q)
    r00 = 1.0 - 2.0 * (qy * qy + qz * qz)
    r10 = 2.0 * (qx * qy + qw * qz)
    r20 = 2.0 * (qx * qz - qw * qy)
    r21 = 2.0 * (qy * qz + qw * qx)
    r22 = 1.0 - 2.0 * (qx * qx + qy * qy)

    sin_y = _clamp(-r20, -1.0, 1.0)
    ry = math.asin(sin_y)
    if abs(sin_y) < 1.0 - 1e-6:
        rx = math.atan2(r21, r22)
        rz = math.atan2(r10, r00)
    else:
        r01 = 2.0 * (qx * qy - qw * qz)
        r11 = 1.0 - 2.0 * (qx * qx + qz * qz)
        rz = 0.0
        rx = math.atan2(r01, r11) if sin_y > 0.0 else math.atan2(-r01, r11)
    return (math.degrees(rx), math.degrees(ry), math.degrees(rz))


def extract_armature_basis_transform(
    arm_quat_xyzw: Tuple[float, float, float, float],
    arm_scale_xyz: Tuple[float, float, float],
) -> Tuple[Tuple[float, float, float, float], Tuple[float, float, float, float], Tuple[float, float, float]]:
    """Decompose an armature's world rotation & scale into `(q_twist_z, q_basis, scale_xyz)`.

    Strips world-Z staging yaw (`q_twist_z`) so character-local `.bclip` tracks stay aligned
    to Backlot's canonical `-Y` forward / `+Z` up frame while folding unapplied object basis
    rotations (such as Mixamo FBX `rot_x = +90°`) and scales (`0.01`) into Z-up meters.
    """
    q_twist_z, q_basis = _quat_decompose_z_twist_swing(arm_quat_xyzw)
    scale = (float(arm_scale_xyz[0]), float(arm_scale_xyz[1]), float(arm_scale_xyz[2]))
    return q_twist_z, q_basis, scale


def armature_bone_delta_to_canonical(
    loc_delta_arm: Tuple[float, float, float],
    rot_delta_arm_xyzw: Tuple[float, float, float, float],
    arm_quat_xyzw: Tuple[float, float, float, float],
    arm_scale_xyz: Tuple[float, float, float],
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float, float]]:
    """Convert armature-local rest-pose translation/rotation deltas into canonical Z-up meters."""
    _q_twist_z, q_basis, (sx, sy, sz) = extract_armature_basis_transform(arm_quat_xyzw, arm_scale_xyz)
    loc_scaled = (loc_delta_arm[0] * sx, loc_delta_arm[1] * sy, loc_delta_arm[2] * sz)
    loc_canon = _quat_rotate_vec(q_basis, loc_scaled)
    rot_norm = _quat_normalize(rot_delta_arm_xyzw)
    rot_canon = _quat_normalize(_quat_mul(_quat_mul(q_basis, rot_norm), _quat_conj(q_basis)))
    return loc_canon, rot_canon


def _as_xyz(v: Any) -> Tuple[float, float, float]:
    if hasattr(v, "x") and hasattr(v, "y") and hasattr(v, "z"):
        return (float(v.x), float(v.y), float(v.z))
    return (float(v[0]), float(v[1]), float(v[2]))


def _vec3_sub(
    a: Tuple[float, float, float], b: Tuple[float, float, float]
) -> Tuple[float, float, float]:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _vec3_cross(
    a: Tuple[float, float, float], b: Tuple[float, float, float]
) -> Tuple[float, float, float]:
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _vec3_dot(
    a: Tuple[float, float, float], b: Tuple[float, float, float]
) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def _vec3_len(v: Tuple[float, float, float]) -> float:
    return math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])


def _vec3_is_finite(v: Tuple[float, float, float]) -> bool:
    return math.isfinite(v[0]) and math.isfinite(v[1]) and math.isfinite(v[2])


def _vec3_normalize(v: Tuple[float, float, float]) -> Optional[Tuple[float, float, float]]:
    n = _vec3_len(v)
    if not math.isfinite(n) or n <= 1e-8:
        return None
    inv = 1.0 / n
    return (v[0] * inv, v[1] * inv, v[2] * inv)


def _quat_from_rotation_arc(
    from_vec: Tuple[float, float, float],
    to_vec: Tuple[float, float, float],
) -> Tuple[float, float, float, float]:
    """Compute the minimal shortest-arc unit quaternion `(qx, qy, qz, qw)` rotating `from_vec` onto `to_vec`."""
    u = _vec3_normalize(from_vec)
    v = _vec3_normalize(to_vec)
    if u is None or v is None:
        return (0.0, 0.0, 0.0, 1.0)
    d = _clamp(_vec3_dot(u, v), -1.0, 1.0)
    if d >= 1.0 - 1e-12:
        return (0.0, 0.0, 0.0, 1.0)
    if d <= -1.0 + 1e-7:
        ref = (1.0, 0.0, 0.0) if abs(u[0]) < 0.9 else (0.0, 1.0, 0.0)
        axis = _vec3_normalize(_vec3_cross(u, ref))
        if axis is None:
            return (0.0, 0.0, 0.0, 1.0)
        return (axis[0], axis[1], axis[2], 0.0)
    c = _vec3_cross(u, v)
    qx, qy, qz, qw = _quat_normalize((c[0], c[1], c[2], 1.0 + d))
    if qw < 0.0:
        qx, qy, qz, qw = (-qx, -qy, -qz, -qw)
    return (qx, qy, qz, qw)


def _mat3_to_quat_xyzw(
    row0: Tuple[float, float, float],
    row1: Tuple[float, float, float],
    row2: Tuple[float, float, float],
) -> Tuple[float, float, float, float]:
    """Convert a right-handed 3x3 rotation matrix (specified by rows) into unit `(qx, qy, qz, qw)`."""
    m00, m01, m02 = row0
    m10, m11, m12 = row1
    m20, m21, m22 = row2
    tr = m00 + m11 + m22
    if tr > 0.0:
        s = 2.0 * math.sqrt(tr + 1.0)
        qw = 0.25 * s
        qx = (m21 - m12) / s
        qy = (m02 - m20) / s
        qz = (m10 - m01) / s
    elif m00 > m11 and m00 > m22:
        s = 2.0 * math.sqrt(max(1e-16, 1.0 + m00 - m11 - m22))
        qw = (m21 - m12) / s
        qx = 0.25 * s
        qy = (m01 + m10) / s
        qz = (m02 + m20) / s
    elif m11 > m22:
        s = 2.0 * math.sqrt(max(1e-16, 1.0 + m11 - m00 - m22))
        qw = (m02 - m20) / s
        qx = (m01 + m10) / s
        qy = 0.25 * s
        qz = (m12 + m21) / s
    else:
        s = 2.0 * math.sqrt(max(1e-16, 1.0 + m22 - m00 - m11))
        qw = (m10 - m01) / s
        qx = (m02 + m20) / s
        qy = (m12 + m21) / s
        qz = 0.25 * s
    qx, qy, qz, qw = _quat_normalize((qx, qy, qz, qw))
    if qw < 0.0:
        qx, qy, qz, qw = (-qx, -qy, -qz, -qw)
    return (qx, qy, qz, qw)


def compute_rest_to_upright_quat(
    pelvis_pos: Any,
    head_pos: Any,
    l_shoulder_pos: Any,
    r_shoulder_pos: Any,
) -> Tuple[float, float, float, float]:
    """Compute the alignment quaternion `(qx, qy, qz, qw)` mapping a rest skeleton to canonical Z-up `-Y`-forward.

    Detects Y-up lying rest skeletons (such as Sketchfab glTF imports whose parent Empty
    `Sketchfab_model` rotates `-90°` X while the animation stands upright in `+Z`) and returns
    the exact rotation mapping `(left, back = up x left, up) -> (+X, +Y, +Z)`.
    Returns exact identity `(0.0, 0.0, 0.0, 1.0)` when the rest skeleton is already upright Z-up
    with `-Y` forward (or when landmark positions are degenerate).
    """
    pelvis = _as_xyz(pelvis_pos)
    head = _as_xyz(head_pos)
    l_sh = _as_xyz(l_shoulder_pos)
    r_sh = _as_xyz(r_shoulder_pos)

    up = _vec3_normalize(_vec3_sub(head, pelvis))
    left_raw = _vec3_normalize(_vec3_sub(l_sh, r_sh))
    if up is None or left_raw is None:
        return (0.0, 0.0, 0.0, 1.0)

    back = _vec3_normalize(_vec3_cross(up, left_raw))
    if back is None:
        return (0.0, 0.0, 0.0, 1.0)
    left = _vec3_normalize(_vec3_cross(back, up))
    if left is None:
        return (0.0, 0.0, 0.0, 1.0)

    # Already upright canonical Z-up (`+X = Left`, `+Y = Back` / `-Y = Forward`, `+Z = Up`).
    if up[2] > 0.95 and left[0] > 0.95 and back[1] > 0.95:
        return (0.0, 0.0, 0.0, 1.0)

    return _mat3_to_quat_xyzw(left, back, up)


# Data-driven Retarget Rig Profiles in canonical `z_up_rh` (`+X = Left`, `-Y = Forward`, `+Z = Up`),
# mirroring `backlot_bridge::RetargetRigProfile`.
# Each `"limbs"` entry maps `bone_name -> (child_bone_name, canonical_target_dir, child_is_world_level)`.
# When `child_is_world_level` is True, the terminal ground-contact child bone keeps `R_tpose = identity`
# so paws/hooves/feet stay flat on the floor regardless of parent rest slant.
DEFAULT_RETARGET_RIG_PROFILES: Dict[str, Dict[str, Any]] = {
    "rage9_biped_v1": {
        "limbs": {
            "SKEL_L_UpperArm": ("SKEL_L_Forearm", (1.0, 0.0, 0.0), False),
            "SKEL_L_Forearm":  ("SKEL_L_Hand",    (1.0, 0.0, 0.0), False),
            "SKEL_R_UpperArm": ("SKEL_R_Forearm", (-1.0, 0.0, 0.0), False),
            "SKEL_R_Forearm":  ("SKEL_R_Hand",    (-1.0, 0.0, 0.0), False),
            "SKEL_L_Thigh":    ("SKEL_L_Calf",    (0.0, 0.0, -1.0), False),
            "SKEL_L_Calf":     ("SKEL_L_Foot",    (0.0, 0.0, -1.0), True),
            "SKEL_R_Thigh":    ("SKEL_R_Calf",    (0.0, 0.0, -1.0), False),
            "SKEL_R_Calf":     ("SKEL_R_Foot",    (0.0, 0.0, -1.0), True),
        },
        "upright_landmarks": ("SKEL_Pelvis", "SKEL_Head", "SKEL_L_UpperArm", "SKEL_R_UpperArm"),
    },
    "quadruped_v1": {
        "limbs": {
            "SKEL_L_UpperArm": ("SKEL_L_Forearm", (0.0, 0.0, -1.0), False),
            "SKEL_L_Forearm":  ("SKEL_L_Hand",    (0.0, 0.0, -1.0), True),
            "SKEL_R_UpperArm": ("SKEL_R_Forearm", (0.0, 0.0, -1.0), False),
            "SKEL_R_Forearm":  ("SKEL_R_Hand",    (0.0, 0.0, -1.0), True),
            "SKEL_L_Thigh":    ("SKEL_L_Calf",    (0.0, 0.0, -1.0), False),
            "SKEL_L_Calf":     ("SKEL_L_Foot",    (0.0, 0.0, -1.0), True),
            "SKEL_R_Thigh":    ("SKEL_R_Calf",    (0.0, 0.0, -1.0), False),
            "SKEL_R_Calf":     ("SKEL_R_Foot",    (0.0, 0.0, -1.0), True),
        },
    },
}

# Backward-compatible alias derived from the default `rage9_biped_v1` profile.
CANONICAL_TPOSE_LIMB_DIRECTIONS: Dict[str, Tuple[str, Tuple[float, float, float]]] = {
    bone: (child, target_dir)
    for bone, (child, target_dir, _child_is_world_level) in DEFAULT_RETARGET_RIG_PROFILES[
        "rage9_biped_v1"
    ]["limbs"].items()
}

_TPOSE_MAX_SWING_DEG = 85.0


def resolve_retarget_rig_profile(
    rig_profile: Optional[Union[str, Dict[str, Any]]] = None,
) -> Dict[str, Any]:
    """Resolve a retarget rig profile by preset name or inline dict (defaults to `rage9_biped_v1`)."""
    if rig_profile is None:
        return DEFAULT_RETARGET_RIG_PROFILES["rage9_biped_v1"]
    if isinstance(rig_profile, str):
        profile = DEFAULT_RETARGET_RIG_PROFILES.get(rig_profile)
        if profile is None:
            raise ValueError(
                f"Unknown rig_profile '{rig_profile}'; expected one of {sorted(DEFAULT_RETARGET_RIG_PROFILES)}"
            )
        return profile
    if isinstance(rig_profile, dict):
        return rig_profile
    raise TypeError(
        f"rig_profile must be a profile name (str), profile dict, or None; got {type(rig_profile).__name__}"
    )


def _calib_canon_to_rest_obj_rot(calib: Dict[str, Any]) -> Tuple[float, float, float, float]:
    """Return normalized `canon_to_rest_obj_rot` from `calib` (identity when unset/invalid)."""
    raw = calib.get("canon_to_rest_obj_rot")
    if isinstance(raw, (list, tuple)) and len(raw) == 4:
        try:
            q = (float(raw[0]), float(raw[1]), float(raw[2]), float(raw[3]))
            if all(math.isfinite(c) for c in q) and (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]) > 1e-10:
                return _quat_normalize(q)
        except (TypeError, ValueError):
            pass
    return (0.0, 0.0, 0.0, 1.0)


def compute_calibrated_tpose_rest_corrections(
    calib: Dict[str, Any],
    bone_names: Optional[Iterable[str]] = None,
    canonical_name_map: Optional[Dict[str, str]] = None,
    parent_map: Optional[Dict[str, Optional[str]]] = None,
) -> Dict[str, Tuple[float, float, float, float]]:
    """Compute exact swing+roll source-rest-to-virtual-T-pose rotations `R_tpose_canon(b)` from
    a live `rig_calibration.json`.

    Matches `crates/backlot-native/src/cr_skeleton.rs` verbatim:
      1. In engine rest object space, `Q_virt_obj(b) = R_tpose_obj(b) * Q_rest_obj(b)`, so
         `R_tpose_obj(b) = retarget_obj_rot(b) * inv(rest_obj_rot(b))`.
      2. Conjugating back into Backlot canonical `z_up_rh` space by `canon_to_rest_obj_rot` (`Q_align`):
         `R_tpose_canon(b) = inv(Q_align) * R_tpose_obj(b) * Q_align`.

    Unlike swing-only geometric approximation, this preserves exact 3-axis swing+roll for clamped
    elbows, pronated forearms, angled fingers, and arbitrary engine bone conventions so round-trip
    orientation error stays `< 0.5 deg` (limited only by i16 `.bclip` quantization).
    """
    identity = (0.0, 0.0, 0.0, 1.0)
    validate_rig_calibration_dict(calib)
    q_align = _calib_canon_to_rest_obj_rot(calib)
    q_align_inv = _quat_conj(q_align)

    by_name: Dict[str, Tuple[float, float, float, float]] = {}
    for entry in calib.get("bones", []):
        bname = str(entry["name"])
        rest_q = _quat_normalize(tuple(float(v) for v in entry["rest_obj_rot"]))  # type: ignore[arg-type]
        raw_retarget = entry.get("retarget_obj_rot")
        if isinstance(raw_retarget, (list, tuple)) and len(raw_retarget) == 4:
            retarget_q = _quat_normalize(tuple(float(v) for v in raw_retarget))  # type: ignore[arg-type]
        else:
            retarget_q = rest_q
        r_obj = _quat_normalize(_quat_mul(retarget_q, _quat_conj(rest_q)))
        if q_align != identity:
            r_canon = _quat_normalize(_quat_mul(_quat_mul(q_align_inv, r_obj), q_align))
        else:
            r_canon = r_obj
        if r_canon[3] < 0.0:
            r_canon = (-r_canon[0], -r_canon[1], -r_canon[2], -r_canon[3])
        by_name[bname] = r_canon

    if bone_names is None:
        return by_name

    all_bones = list(bone_names)
    result: Dict[str, Tuple[float, float, float, float]] = {}
    visiting: Set[str] = set()

    def _lookup(bname: str) -> Tuple[float, float, float, float]:
        if bname in result:
            return result[bname]
        if bname in by_name:
            result[bname] = by_name[bname]
            return by_name[bname]
        cname = (
            canonical_name_map.get(bname, bname)
            if canonical_name_map is not None
            else _remap_bone_name(bname, all_bones)
        )
        if cname in by_name:
            result[bname] = by_name[cname]
            return by_name[cname]
        if parent_map is not None and bname not in visiting:
            visiting.add(bname)
            pname = parent_map.get(bname)
            val = _lookup(pname) if pname is not None and pname != bname else identity
            visiting.discard(bname)
            result[bname] = val
            return val
        result[bname] = identity
        return identity

    for bname in all_bones:
        _lookup(bname)
    return result


def compute_source_tpose_rest_corrections(
    rest_positions_upright: Dict[str, Any],
    parent_map: Optional[Dict[str, Optional[str]]] = None,
    canonical_name_map: Optional[Dict[str, str]] = None,
    min_bone_length: Optional[float] = None,
    max_swing_deg: float = _TPOSE_MAX_SWING_DEG,
    rig_profile: Optional[Union[str, Dict[str, Any]]] = None,
    calibration: Optional[Dict[str, Any]] = None,
) -> Dict[str, Tuple[float, float, float, float]]:
    """Compute cumulative source-rest-to-Canonical-T-Pose rotations `R_tpose(b)` in canonical upright `z_up_rh` space.

    When `calibration` (`rig_calibration.json`) is provided, uses the exact swing+roll calibration
    bijection `R_tpose_obj = retarget_obj_rot * inv(rest_obj_rot)` conjugated by `canon_to_rest_obj_rot`
    for all calibrated bones (falling back to geometric swing approximation only for uncalibrated bones
    or when `calibration is None`).
    """
    if calibration is not None:
        all_requested: List[str] = list(rest_positions_upright.keys())
        seen_req: Set[str] = set(all_requested)
        if parent_map is not None:
            for bname, pname in parent_map.items():
                if bname not in seen_req:
                    all_requested.append(bname)
                    seen_req.add(bname)
                if pname is not None and pname not in seen_req:
                    all_requested.append(pname)
                    seen_req.add(pname)
        calib_r = compute_calibrated_tpose_rest_corrections(
            calibration,
            bone_names=all_requested if all_requested else None,
            canonical_name_map=canonical_name_map,
            parent_map=parent_map,
        )
        return calib_r

    profile = resolve_retarget_rig_profile(rig_profile)
    raw_limbs = profile.get("limbs", {})
    profile_limbs: Dict[str, Tuple[str, Tuple[float, float, float], bool]] = {}
    world_level_bones: Set[str] = set(profile.get("world_level_bones") or ())
    default_parents: Dict[str, str] = {}
    for limb_bone, spec in raw_limbs.items():
        if len(spec) == 3:
            child_canon, raw_dir, child_is_world_level = spec
        elif len(spec) == 2:
            child_canon, raw_dir = spec
            child_is_world_level = False
        else:
            raise ValueError(
                f"Invalid rig_profile limb entry for '{limb_bone}': expected (child, direction[, child_is_world_level])"
            )
        d_norm = _vec3_normalize(_as_xyz(raw_dir))
        if d_norm is None:
            continue
        is_wl = bool(child_is_world_level)
        profile_limbs[limb_bone] = (child_canon, d_norm, is_wl)
        default_parents[child_canon] = limb_bone
        if is_wl:
            world_level_bones.add(child_canon)

    identity = (0.0, 0.0, 0.0, 1.0)
    all_bones: List[str] = list(rest_positions_upright.keys())
    seen: Set[str] = set(all_bones)
    if parent_map is not None:
        for bname, pname in parent_map.items():
            if bname not in seen:
                all_bones.append(bname)
                seen.add(bname)
            if pname is not None and pname not in seen:
                all_bones.append(pname)
                seen.add(pname)
    if not all_bones:
        return {}

    profile_bone_names: Set[str] = set(profile_limbs.keys()) | world_level_bones | {
        child for child, _dir, _wl in profile_limbs.values()
    }
    if canonical_name_map is not None:
        canon_by_raw = {b: canonical_name_map.get(b, b) for b in all_bones}
    else:
        canon_by_raw = {
            b: (b if b in profile_bone_names else _remap_bone_name(b, all_bones))
            for b in all_bones
        }

    pos_by_bone: Dict[str, Tuple[float, float, float]] = {}
    for bname, raw_pos in rest_positions_upright.items():
        if raw_pos is None:
            continue
        xyz = _as_xyz(raw_pos)
        if _vec3_is_finite(xyz):
            pos_by_bone[bname] = xyz

    if min_bone_length is None:
        if pos_by_bone:
            zs = [p[2] for p in pos_by_bone.values()]
            z_span = max(zs) - min(zs)
            eff_min_len = max(1e-3, 0.02 * z_span) if z_span > 1e-3 else 1e-3
        else:
            eff_min_len = 1e-3
    else:
        eff_min_len = float(min_bone_length)

    raw_by_canon: Dict[str, str] = {}
    for raw_b in all_bones:
        cname = canon_by_raw[raw_b]
        if cname not in raw_by_canon:
            raw_by_canon[cname] = raw_b
        else:
            prev = raw_by_canon[cname]
            if (raw_b in pos_by_bone and prev not in pos_by_bone) or (
                raw_b == cname and raw_b in pos_by_bone
            ):
                raw_by_canon[cname] = raw_b

    if parent_map is not None:
        eff_parent_map: Dict[str, Optional[str]] = parent_map
    else:
        eff_parent_map = {}
        for raw_b in all_bones:
            par_canon = default_parents.get(canon_by_raw[raw_b])
            eff_parent_map[raw_b] = raw_by_canon.get(par_canon) if par_canon is not None else None

    max_swing_rad = math.radians(max_swing_deg)
    r_tpose: Dict[str, Tuple[float, float, float, float]] = {}
    visiting: Set[str] = set()

    def _resolve(bone_name: str) -> Tuple[float, float, float, float]:
        if bone_name in r_tpose:
            return r_tpose[bone_name]
        if bone_name in visiting:
            return identity
        visiting.add(bone_name)

        parent_name = eff_parent_map.get(bone_name)
        if parent_name is not None and parent_name != bone_name and parent_name in seen:
            r_par = _resolve(parent_name)
        else:
            r_par = identity

        canon_name = canon_by_raw.get(bone_name, bone_name)
        r_base = identity if canon_name in world_level_bones else r_par
        r_curr = r_base
        limb_spec = profile_limbs.get(canon_name)
        if limb_spec is not None and bone_name in pos_by_bone:
            child_canon, d_canon, _child_is_world_level = limb_spec
            child_raw = raw_by_canon.get(child_canon)
            if child_raw is not None and child_raw in pos_by_bone:
                v_rest = _vec3_sub(pos_by_bone[child_raw], pos_by_bone[bone_name])
                v_len = _vec3_len(v_rest)
                if math.isfinite(v_len) and v_len > eff_min_len:
                    v_shifted = _quat_rotate_vec(r_base, v_rest)
                    d_curr = _vec3_normalize(v_shifted)
                    if d_curr is not None:
                        dot = _clamp(_vec3_dot(d_curr, d_canon), -1.0, 1.0)
                        angle_rad = math.acos(dot)
                        if 1e-6 < angle_rad <= max_swing_rad + 1e-9:
                            q_swing = _quat_from_rotation_arc(d_curr, d_canon)
                            r_curr = _quat_normalize(_quat_mul(q_swing, r_base))
                            if r_curr[3] < 0.0:
                                r_curr = (-r_curr[0], -r_curr[1], -r_curr[2], -r_curr[3])

        visiting.discard(bone_name)
        r_tpose[bone_name] = r_curr
        return r_curr

    for bone_name in all_bones:
        _resolve(bone_name)
    return r_tpose


def apply_tpose_rest_correction_to_local_delta(
    local_delta_canon_xyzw: Tuple[float, float, float, float],
    bone_r_tpose_xyzw: Tuple[float, float, float, float],
    parent_r_tpose_xyzw: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
) -> Tuple[float, float, float, float]:
    """Convert a source-rest-relative local canonical delta into a Canonical T-Pose-relative local delta.

    Given `Q_local_raw = Q_obj_raw(par)^-1 * Q_obj_raw(b)` and cumulative source-rest-to-T-pose
    rotations `R_tpose(par)` and `R_tpose(b)`, returns:
        Q_local_tpose = R_tpose(par) * Q_local_raw * R_tpose(b)^-1
    Reduces identically to `local_delta_canon_xyzw` when both `R_tpose` quaternions are identity.
    """
    identity = (0.0, 0.0, 0.0, 1.0)
    if bone_r_tpose_xyzw == identity and parent_r_tpose_xyzw == identity:
        return _quat_normalize(local_delta_canon_xyzw)
    q = _quat_mul(parent_r_tpose_xyzw, _quat_normalize(local_delta_canon_xyzw))
    q = _quat_normalize(_quat_mul(q, _quat_conj(bone_r_tpose_xyzw)))
    if q[3] < 0.0:
        q = (-q[0], -q[1], -q[2], -q[3])
    return q


def canonical_bone_world_rotation(
    arm_quat_xyzw: Tuple[float, float, float, float],
    pose_quat_arm_xyzw: Optional[Tuple[float, float, float, float]] = None,
    rest_quat_arm_xyzw: Optional[Tuple[float, float, float, float]] = None,
) -> Tuple[float, float, float, float]:
    """Compute a bone's posed canonical Z-up world orientation (`IDENTITY` at rest when yaw=0).

    Multiplies by `rest_quat.inverted()` so vertical `+Z` root/spine bones (Rigify/Mixamo)
    never suffer 90° X gimbal lock, and conjugates by `q_basis` so unapplied Mixamo
    `rot_x = +90°` transforms resolve cleanly into world Z-up space.
    """
    q_twist_z, q_basis, _ = extract_armature_basis_transform(arm_quat_xyzw, (1.0, 1.0, 1.0))
    if pose_quat_arm_xyzw is not None and rest_quat_arm_xyzw is not None:
        q_delta_arm = _quat_normalize(
            _quat_mul(_quat_normalize(pose_quat_arm_xyzw), _quat_conj(_quat_normalize(rest_quat_arm_xyzw)))
        )
        q_delta_canon = _quat_normalize(_quat_mul(_quat_mul(q_basis, q_delta_arm), _quat_conj(q_basis)))
        return _quat_normalize(_quat_mul(q_twist_z, q_delta_canon))
    return q_twist_z


def extract_root_yaw_rad(
    arm_quat_xyzw: Tuple[float, float, float, float],
    root_pose_quat_arm_xyzw: Optional[Tuple[float, float, float, float]] = None,
    root_rest_quat_arm_xyzw: Optional[Tuple[float, float, float, float]] = None,
) -> float:
    """Extract gimbal-lock-free world-Z yaw in radians for `SKEL_ROOT` / armature root."""
    q_world_canon = canonical_bone_world_rotation(
        arm_quat_xyzw, root_pose_quat_arm_xyzw, root_rest_quat_arm_xyzw
    )
    return _quat_yaw_rad(q_world_canon)


def retarget_canonical_delta_to_bone_basis(
    loc_delta_canon: Tuple[float, float, float],
    rot_delta_canon_xyzw: Tuple[float, float, float, float],
    dst_rest_quat_arm_xyzw: Tuple[float, float, float, float],
    dst_arm_quat_xyzw: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
    dst_arm_scale_xyz: Tuple[float, float, float] = (1.0, 1.0, 1.0),
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float, float]]:
    """Map canonical Z-up rest-pose deltas into a target Blender pose bone's `matrix_basis`."""
    _q_dst_twist, q_dst_basis, (dsx, dsy, dsz) = extract_armature_basis_transform(
        dst_arm_quat_xyzw, dst_arm_scale_xyz
    )
    q_dst_rest = _quat_normalize(dst_rest_quat_arm_xyzw)
    q_delta_dst_arm = _quat_normalize(
        _quat_mul(_quat_mul(_quat_conj(q_dst_basis), _quat_normalize(rot_delta_canon_xyzw)), q_dst_basis)
    )
    rot_basis = _quat_normalize(
        _quat_mul(_quat_mul(_quat_conj(q_dst_rest), q_delta_dst_arm), q_dst_rest)
    )

    loc_dst_scaled = _quat_rotate_vec(_quat_conj(q_dst_basis), loc_delta_canon)
    loc_dst_arm = (
        loc_dst_scaled[0] / (dsx if abs(dsx) > 1e-8 else 1.0),
        loc_dst_scaled[1] / (dsy if abs(dsy) > 1e-8 else 1.0),
        loc_dst_scaled[2] / (dsz if abs(dsz) > 1e-8 else 1.0),
    )
    loc_basis = _quat_rotate_vec(_quat_conj(q_dst_rest), loc_dst_arm)
    return loc_basis, rot_basis


def compute_socket_local_transform_pure(
    sock_world_pos: Tuple[float, float, float],
    sock_world_quat_xyzw: Tuple[float, float, float, float],
    bone_world_pos: Tuple[float, float, float],
    bone_canon_world_quat_xyzw: Tuple[float, float, float, float],
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float]]:
    """Express socket `(offset_local, rotation_deg)` relative to `parent_bone`'s posed canonical frame."""
    inv_bone_rot = _quat_conj(_quat_normalize(bone_canon_world_quat_xyzw))
    delta_world = (
        sock_world_pos[0] - bone_world_pos[0],
        sock_world_pos[1] - bone_world_pos[1],
        sock_world_pos[2] - bone_world_pos[2],
    )
    offset_local = _quat_rotate_vec(inv_bone_rot, delta_world)
    local_rot = _quat_normalize(_quat_mul(inv_bone_rot, _quat_normalize(sock_world_quat_xyzw)))
    rot_deg = _quat_to_euler_xyz_deg(local_rot)
    return offset_local, rot_deg


# ---------------------------------------------------------------------------
# Live rig calibration (`rig_calibration.json`) helpers.
#
# Pure Python (no `bpy`/`mathutils`) so they run identically inside Blender, in CI, and in unit tests.
# Coordinate frame: skeleton object space as exported by the engine (Z-up, right-handed, metres), which is
# exactly Blender armature object space for an unrotated, unit-scale armature. Quaternions are `(x, y, z, w)`.
# ---------------------------------------------------------------------------
SUPPORTED_RIG_CALIBRATION_SCHEMA_VERSIONS = frozenset({1})
CALIBRATION_POS_TOL_M = 1.0e-3
CALIBRATION_ROT_TOL_DEG = 0.5

Vec3T = Tuple[float, float, float]
QuatT = Tuple[float, float, float, float]


def load_rig_calibration(path: Union[str, "os.PathLike[str]"]) -> Dict[str, Any]:
    """Load and structurally validate a `rig_calibration.json` exported by `backlot-cli live export-rig-calibration`."""
    with open(path, "r", encoding="utf-8") as fh:
        calib = json.load(fh)
    return validate_rig_calibration_dict(calib, source=str(path))


def validate_rig_calibration_dict(calib: Any, source: str = "<dict>") -> Dict[str, Any]:
    """Validate the minimal structural contract of a rig calibration dict; returns it unchanged."""
    if not isinstance(calib, dict):
        raise ValueError(f"{source}: rig calibration must be a JSON object")
    version = calib.get("schema_version")
    if version not in SUPPORTED_RIG_CALIBRATION_SCHEMA_VERSIONS:
        raise ValueError(
            f"{source}: unsupported rig calibration schema_version {version!r}; "
            f"supported: {sorted(SUPPORTED_RIG_CALIBRATION_SCHEMA_VERSIONS)}"
        )
    bones = calib.get("bones")
    if not isinstance(bones, list) or not bones:
        raise ValueError(f"{source}: rig calibration has no bones")
    for idx, b in enumerate(bones):
        for key in ("name", "rest_obj_pos", "rest_obj_rot"):
            if key not in b:
                raise ValueError(f"{source}: bones[{idx}] missing '{key}'")
        if len(b["rest_obj_pos"]) != 3 or len(b["rest_obj_rot"]) != 4:
            raise ValueError(f"{source}: bones[{idx}] '{b.get('name')}' has malformed rest_obj_pos/rot")
    return calib


def _calib_bones_by_name(calib: Dict[str, Any]) -> Dict[str, Dict[str, Any]]:
    return {str(b["name"]): b for b in calib.get("bones", [])}


def _calib_bone_rest_pose(bone: Dict[str, Any]) -> Tuple[Vec3T, QuatT]:
    pos = (float(bone["rest_obj_pos"][0]), float(bone["rest_obj_pos"][1]), float(bone["rest_obj_pos"][2]))
    rot = _quat_normalize(tuple(float(v) for v in bone["rest_obj_rot"]))  # type: ignore[arg-type]
    return pos, rot


def calibration_bone_world_pose(calib: Dict[str, Any], bone_name: str) -> Tuple[Vec3T, QuatT]:
    """Return `(position_m, rotation_xyzw)` of `bone_name` in rest-pose skeleton object space."""
    bone = _calib_bones_by_name(calib).get(bone_name)
    if bone is None:
        raise KeyError(f"bone '{bone_name}' not present in rig calibration")
    return _calib_bone_rest_pose(bone)


def _normalize_socket_side(side: str) -> str:
    key = str(side).strip().lower()
    if key in ("l", "left", "ph_l_hand", "hand.prop_socket_l", "prop_socket_l", "skel_l_hand"):
        return "l"
    if key in ("r", "right", "ph_r_hand", "hand.prop_socket_r", "prop_socket_r", "skel_r_hand"):
        return "r"
    raise ValueError(f"unknown prop socket side '{side}' (expected 'l' or 'r')")


def calibration_prop_socket_transform(calib: Dict[str, Any], side: str) -> Dict[str, Any]:
    """Return the true `PH_{L,R}_Hand` prop-socket frame for `side` (`'l'`/`'r'`).

    Result keys: `name`, `bone_name`, `parent_bone_name`, `position` (object space), `rotation_xyzw` (object
    space), `offset_from_parent_m` (in the parent bone's rest frame).
    """
    want = _normalize_socket_side(side)
    sock = None
    for entry in calib.get("prop_sockets", []):
        if _normalize_socket_side(str(entry.get("bone_name", entry.get("name", "")))) == want:
            sock = entry
            break
    if sock is None:
        raise KeyError(f"prop socket side '{side}' not present in rig calibration")
    bones = _calib_bones_by_name(calib)
    offset = tuple(float(v) for v in sock["offset_from_parent_m"])
    parent_name = str(sock["parent_bone_name"])
    sock_bone = bones.get(str(sock["bone_name"]))
    if sock_bone is not None:
        position, bone_rot = _calib_bone_rest_pose(sock_bone)
    else:
        parent = bones.get(parent_name)
        if parent is None:
            raise KeyError(f"parent bone '{parent_name}' of socket '{sock['bone_name']}' not in calibration")
        parent_pos, parent_rot = _calib_bone_rest_pose(parent)
        rotated = _quat_rotate_vec(parent_rot, offset)  # type: ignore[arg-type]
        position = (parent_pos[0] + rotated[0], parent_pos[1] + rotated[1], parent_pos[2] + rotated[2])
        bone_rot = (0.0, 0.0, 0.0, 1.0)
    sock_rot_raw = sock.get("rest_obj_rot")
    rotation = _quat_normalize(tuple(float(v) for v in sock_rot_raw)) if sock_rot_raw else bone_rot  # type: ignore[arg-type]
    return {
        "name": str(sock.get("name", sock["bone_name"])),
        "bone_name": str(sock["bone_name"]),
        "parent_bone_name": parent_name,
        "position": position,
        "rotation_xyzw": rotation,
        "offset_from_parent_m": offset,
    }


def _find_calibration_landmark(calib: Dict[str, Any], landmark_id: str) -> Dict[str, Any]:
    raw = str(landmark_id).strip()
    if raw.startswith("LANDMARK_"):
        raw = raw[len("LANDMARK_") :]
    key = raw.lower().replace(".", "_")
    for lm in calib.get("landmarks", []):
        if str(lm["id"]).lower().replace(".", "_") == key:
            return lm
    raise KeyError(f"landmark '{landmark_id}' not present in rig calibration")


def calibration_landmark_world_frame(calib: Dict[str, Any], landmark_id: str) -> Dict[str, Any]:
    """Return `{id, position, outward_normal, inward_axis, anchor_bone}` for a semantic landmark in object space.

    `landmark_id` accepts `face.mouth_center`, `face_mouth_center`, or the Blender empty name
    `LANDMARK_face_mouth_center`.
    """
    lm = _find_calibration_landmark(calib, landmark_id)
    anchor_pos, anchor_rot = calibration_bone_world_pose(calib, str(lm["anchor_bone"]))
    local = tuple(float(v) for v in lm["local_from_anchor_m"])
    rotated = _quat_rotate_vec(anchor_rot, local)  # type: ignore[arg-type]
    position = (anchor_pos[0] + rotated[0], anchor_pos[1] + rotated[1], anchor_pos[2] + rotated[2])
    out_n = _quat_rotate_vec(anchor_rot, tuple(float(v) for v in lm["outward_normal_local"]))  # type: ignore[arg-type]
    in_a = _quat_rotate_vec(anchor_rot, tuple(float(v) for v in lm["inward_axis_local"]))  # type: ignore[arg-type]
    return {
        "id": str(lm["id"]),
        "anchor_bone": str(lm["anchor_bone"]),
        "position": position,
        "outward_normal": out_n,
        "inward_axis": in_a,
    }


def calibration_landmark_world_pos(calib: Dict[str, Any], landmark_id: str) -> Vec3T:
    """Return the rest-pose object-space position (metres) of a semantic landmark such as `face.mouth_center`."""
    return calibration_landmark_world_frame(calib, landmark_id)["position"]


def calibration_fk_world_poses(
    calib: Dict[str, Any],
    rotation_deltas: Optional[Dict[str, QuatT]] = None,
    translation_deltas: Optional[Dict[str, Vec3T]] = None,
    use_retarget_frames: bool = False,
) -> Dict[str, Tuple[Vec3T, QuatT]]:
    """Forward-kinematics world poses of every calibrated bone given exporter-convention pose deltas.

    When `use_retarget_frames=False` (default, rest-relative deltas):
      `local_rot = conj(P_rest) * delta * P_rest * rest_local_rot`.
    When `use_retarget_frames=True` (exact `cr_skeleton.rs` T-pose-normalized `.bclip` bijection):
      `delta_obj = Q_align * delta * conj(Q_align)` and
      `local_rot = conj(P_virt) * delta_obj * B_virt`, where `P_virt`/`B_virt` are `retarget_obj_rot`
      from `rig_calibration.json`.
    """
    rot_d = rotation_deltas or {}
    loc_d = translation_deltas or {}
    bones = list(calib.get("bones", []))
    by_index = {int(b.get("index", i)): b for i, b in enumerate(bones)}
    cache: Dict[int, Tuple[Vec3T, QuatT]] = {}
    q_align = _calib_canon_to_rest_obj_rot(calib) if use_retarget_frames else (0.0, 0.0, 0.0, 1.0)
    q_align_inv = _quat_conj(q_align)

    def parent_index_of(b: Dict[str, Any]) -> int:
        return int(b.get("composite_parent_index", b.get("parent_index", -1)))

    def bone_frame_rot(b: Dict[str, Any]) -> QuatT:
        if use_retarget_frames:
            raw = b.get("retarget_obj_rot")
            if isinstance(raw, (list, tuple)) and len(raw) == 4:
                return _quat_normalize(tuple(float(v) for v in raw))  # type: ignore[arg-type]
        return _calib_bone_rest_pose(b)[1]

    def solve(idx: int, depth: int = 0) -> Tuple[Vec3T, QuatT]:
        if idx in cache:
            return cache[idx]
        if depth > 1024:
            raise ValueError("rig calibration bone hierarchy is cyclic or too deep")
        b = by_index[idx]
        rest_pos, rest_rot = _calib_bone_rest_pose(b)
        b_frame_rot = bone_frame_rot(b)
        p_idx = parent_index_of(b)
        name = str(b["name"])
        d_rot_canon = _quat_normalize(tuple(rot_d.get(name, (0.0, 0.0, 0.0, 1.0))))  # type: ignore[arg-type]
        d_rot = (
            _quat_normalize(_quat_mul(_quat_mul(q_align, d_rot_canon), q_align_inv))
            if use_retarget_frames and q_align != (0.0, 0.0, 0.0, 1.0)
            else d_rot_canon
        )
        d_loc_canon = tuple(loc_d.get(name, (0.0, 0.0, 0.0)))
        d_loc = (
            _quat_rotate_vec(q_align, d_loc_canon)  # type: ignore[arg-type]
            if use_retarget_frames and q_align != (0.0, 0.0, 0.0, 1.0)
            else d_loc_canon
        )
        if p_idx < 0 or p_idx not in by_index:
            # Root: delta applies directly in object space.
            pos = (rest_pos[0] + d_loc[0], rest_pos[1] + d_loc[1], rest_pos[2] + d_loc[2])
            rot = _quat_normalize(_quat_mul(d_rot, b_frame_rot))
        else:
            p_entry = by_index[p_idx]
            p_pos_rest, p_rot_rest = _calib_bone_rest_pose(p_entry)
            p_frame_rot = bone_frame_rot(p_entry)
            p_pos, p_rot = solve(p_idx, depth + 1)
            p_inv_rest = _quat_conj(p_rot_rest)
            p_inv_frame = _quat_conj(p_frame_rot)
            rest_rel = (rest_pos[0] - p_pos_rest[0], rest_pos[1] - p_pos_rest[1], rest_pos[2] - p_pos_rest[2])
            rest_local_pos = _quat_rotate_vec(p_inv_rest, rest_rel)
            local_rot = _quat_normalize(_quat_mul(_quat_mul(p_inv_frame, d_rot), b_frame_rot))
            loc_local = _quat_rotate_vec(p_inv_rest, d_loc)  # type: ignore[arg-type]
            local_pos = (
                rest_local_pos[0] + loc_local[0],
                rest_local_pos[1] + loc_local[1],
                rest_local_pos[2] + loc_local[2],
            )
            off = _quat_rotate_vec(p_rot, local_pos)
            pos = (p_pos[0] + off[0], p_pos[1] + off[1], p_pos[2] + off[2])
            rot = _quat_normalize(_quat_mul(p_rot, local_rot))
        cache[idx] = (pos, rot)
        return cache[idx]

    return {str(b["name"]): solve(int(b.get("index", i))) for i, b in enumerate(bones)}


def _quat_angle_deg(a: QuatT, b: QuatT) -> float:
    dot = min(1.0, abs(_quat_dot(_quat_normalize(a), _quat_normalize(b))))
    return math.degrees(2.0 * math.acos(dot))


def _vec_dist(a: Vec3T, b: Vec3T) -> float:
    return math.sqrt((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2)


def _euler_xyz_deg_to_quat(rot_deg: Tuple[float, float, float]) -> QuatT:
    """Extrinsic XYZ Euler degrees -> quaternion (inverse of `_quat_to_euler_xyz_deg`)."""
    qx = _axis_angle_quat("X", rot_deg[0])
    qy = _axis_angle_quat("Y", rot_deg[1])
    qz = _axis_angle_quat("Z", rot_deg[2])
    return _quat_normalize(_quat_mul(qz, _quat_mul(qy, qx)))


def validate_export_against_calibration(
    export_data: Any,
    calib: Dict[str, Any],
    pos_tol_m: float = CALIBRATION_POS_TOL_M,
    rot_tol_deg: float = CALIBRATION_ROT_TOL_DEG,
) -> Dict[str, Any]:
    """Check Blender-exported data against a live `rig_calibration.json` (`< 1 mm` / `< 0.5 deg` by default).

    `export_data` is a dict (or a `SceneExportData`/`BclipData`) with any of:
      - `bones`: `{bone_name: {"position": (x, y, z), "rotation_xyzw": (x, y, z, w)}}` — realised object-space
        poses of the Blender rig (rest or posed).
      - `pose_deltas`: `{bone_name: rotation_xyzw}` canonical rotation deltas that were applied; the expected
        posed world transforms come from `calibration_fk_world_poses` (optional `translation_deltas` too).
      - `sockets`: `SocketData`s or dicts (`name`, `parent_bone`, `offset_local`, `rotation_deg`, optional
        `anchor_landmark`). Sockets anchored to a calibration landmark are position-checked against it; sockets
        parented to a calibrated `PH_*_Hand` socket bone (or anchored to `hand.prop_socket_{l,r}`) are checked
        against the true prop-socket frame.
      - `landmarks`: `{landmark_id: (x, y, z)}` realised landmark positions.
      - `tracks` (e.g. `BclipData.tracks`): `bone_id`s that belong to a calibrated bone must equal that bone's
        exact canonical id (`resolve_bclip_bone_id`).

    Returns `{"ok", "errors", "max_pos_err_mm", "max_rot_err_deg", "checked": {...}}`.
    """
    errors: List[str] = []
    max_pos = 0.0
    max_rot = 0.0
    checked = {"bones": 0, "sockets": 0, "landmarks": 0, "bone_ids": 0}

    def note_pos(label: str, err: float) -> None:
        nonlocal max_pos
        max_pos = max(max_pos, err)
        if err > pos_tol_m:
            errors.append(f"{label}: position error {err * 1000.0:.3f} mm exceeds {pos_tol_m * 1000.0:.3f} mm")

    def note_rot(label: str, err: float) -> None:
        nonlocal max_rot
        max_rot = max(max_rot, err)
        if err > rot_tol_deg:
            errors.append(f"{label}: rotation error {err:.3f} deg exceeds {rot_tol_deg:.3f} deg")

    if isinstance(export_data, dict):
        data: Dict[str, Any] = export_data
    else:
        data = {}
        if hasattr(export_data, "sockets"):
            data["sockets"] = list(export_data.sockets)
        if hasattr(export_data, "tracks"):
            data["tracks"] = list(export_data.tracks)

    pose_deltas = {k: tuple(v) for k, v in (data.get("pose_deltas") or {}).items()}
    translation_deltas = {k: tuple(v) for k, v in (data.get("translation_deltas") or {}).items()}
    use_retarget = bool(data.get("use_retarget_frames", False))
    expected = calibration_fk_world_poses(
        calib, pose_deltas, translation_deltas, use_retarget_frames=use_retarget  # type: ignore[arg-type]
    )

    for name, actual in (data.get("bones") or {}).items():
        if name not in expected:
            errors.append(f"bone '{name}' not present in calibration")
            continue
        exp_pos, exp_rot = expected[name]
        act_pos = _as_xyz(actual["position"])
        checked["bones"] += 1
        note_pos(f"bone '{name}'", _vec_dist(act_pos, exp_pos))
        if actual.get("rotation_xyzw") is not None:
            act_rot = tuple(float(v) for v in actual["rotation_xyzw"])
            note_rot(f"bone '{name}'", _quat_angle_deg(act_rot, exp_rot))  # type: ignore[arg-type]

    for lm_id, pos in (data.get("landmarks") or {}).items():
        try:
            exp = calibration_landmark_world_pos(calib, lm_id)
        except KeyError as exc:
            errors.append(str(exc))
            continue
        checked["landmarks"] += 1
        note_pos(f"landmark '{lm_id}'", _vec_dist(_as_xyz(pos), exp))

    def sock_field(sock: Any, key: str, default: Any = None) -> Any:
        if isinstance(sock, dict):
            return sock.get(key, default)
        return getattr(sock, key, default)

    for sock in data.get("sockets") or []:
        sname = str(sock_field(sock, "name", "?"))
        parent = str(sock_field(sock, "parent_bone", ""))
        anchor = sock_field(sock, "anchor_landmark")
        offset = sock_field(sock, "offset_local", (0.0, 0.0, 0.0))
        rot_deg = sock_field(sock, "rotation_deg", (0.0, 0.0, 0.0))
        if parent not in expected:
            continue
        parent_pos, parent_rot = expected[parent]
        off_world = _quat_rotate_vec(parent_rot, _as_xyz(offset))
        sock_pos = (parent_pos[0] + off_world[0], parent_pos[1] + off_world[1], parent_pos[2] + off_world[2])
        sock_rot = _quat_normalize(_quat_mul(parent_rot, _euler_xyz_deg_to_quat(_as_xyz(rot_deg))))
        target_side: Optional[str] = None
        if anchor:
            try:
                lm = _find_calibration_landmark(calib, str(anchor))
                a_pos, a_rot = expected[str(lm["anchor_bone"])]
                lm_off = _quat_rotate_vec(a_rot, _as_xyz(lm["local_from_anchor_m"]))
                exp_pos: Optional[Vec3T] = (a_pos[0] + lm_off[0], a_pos[1] + lm_off[1], a_pos[2] + lm_off[2])
            except KeyError:
                exp_pos = None
                try:
                    target_side = _normalize_socket_side(str(anchor))
                except ValueError:
                    pass
            if exp_pos is not None:
                checked["sockets"] += 1
                note_pos(f"socket '{sname}' (landmark {anchor})", _vec_dist(sock_pos, exp_pos))
                continue
        if target_side is None:
            try:
                target_side = _normalize_socket_side(parent) if parent.upper().startswith("PH_") else None
            except ValueError:
                target_side = None
        if target_side is not None:
            ps = calibration_prop_socket_transform(calib, target_side)
            if ps["bone_name"] in expected:
                exp_ps_pos, exp_ps_rot = expected[ps["bone_name"]]
            else:
                p_pos, p_rot = expected[ps["parent_bone_name"]]
                ps_off = _quat_rotate_vec(p_rot, _as_xyz(ps["offset_from_parent_m"]))
                exp_ps_pos = (p_pos[0] + ps_off[0], p_pos[1] + ps_off[1], p_pos[2] + ps_off[2])
                exp_ps_rot = p_rot
            checked["sockets"] += 1
            note_pos(f"socket '{sname}' (prop socket {target_side})", _vec_dist(sock_pos, exp_ps_pos))
            note_rot(f"socket '{sname}' (prop socket {target_side})", _quat_angle_deg(sock_rot, exp_ps_rot))

    bone_ids: Dict[str, int] = {}
    for b in calib.get("bones", []):
        if b.get("canonical_bone_id") is not None:
            bone_ids[str(b["name"])] = int(b["canonical_bone_id"])
    for name, cid in bone_ids.items():
        if name in RAGE9_BIPED_V1_EXTENDED_BONE_IDS:
            checked["bone_ids"] += 1
            resolved = resolve_bclip_bone_id(name)
            if resolved != cid:
                errors.append(f"bone '{name}': exported id {resolved} != calibration canonical id {cid}")
    id_to_name = {cid: name for name, cid in bone_ids.items()}
    for trk in data.get("tracks") or []:
        tid = int(sock_field(trk, "bone_id", -1))
        owner = id_to_name.get(tid)
        if owner is not None:
            checked["bone_ids"] += 1
            if RAGE9_BIPED_V1_EXTENDED_BONE_IDS.get(owner) != tid:
                errors.append(f"track bone_id {tid} is not the exported canonical id of '{owner}'")

    return {
        "ok": not errors,
        "errors": errors,
        "max_pos_err_mm": max_pos * 1000.0,
        "max_rot_err_deg": max_rot,
        "checked": checked,
    }


def _axis_angle_quat(axis: str, deg: float) -> Tuple[float, float, float, float]:
    half = math.radians(deg) * 0.5
    s = math.sin(half)
    c = math.cos(half)
    if axis == "X":
        return (s, 0.0, 0.0, c)
    if axis == "Y":
        return (0.0, s, 0.0, c)
    return (0.0, 0.0, s, c)


@dataclass
class BvhJoint:
    name: str
    parent_idx: Optional[int]
    offset: Tuple[float, float, float] = (0.0, 0.0, 0.0)
    channels: List[str] = field(default_factory=list)
    end_site_offset: Optional[Tuple[float, float, float]] = None


def _bvh_channels_to_transform(
    channels: List[str], values: List[float]
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float, float]]:
    """Extract (tx, ty, tz) and composed intrinsic Euler quaternion (qx, qy, qz, qw)."""
    tx = ty = tz = 0.0
    quat = (0.0, 0.0, 0.0, 1.0)
    for ch, val in zip(channels, values):
        if ch == "Xposition":
            tx = val
        elif ch == "Yposition":
            ty = val
        elif ch == "Zposition":
            tz = val
        elif ch == "Xrotation":
            quat = _quat_mul(quat, _axis_angle_quat("X", val))
        elif ch == "Yrotation":
            quat = _quat_mul(quat, _axis_angle_quat("Y", val))
        elif ch == "Zrotation":
            quat = _quat_mul(quat, _axis_angle_quat("Z", val))
    return (tx, ty, tz), _quat_normalize(quat)


def _parse_bvh_hierarchy(bvh_text: str) -> Tuple[List[BvhJoint], float, List[List[float]]]:
    """Parse BVH HIERARCHY (including OFFSET and parent tree) and MOTION sections."""
    lines = [ln.strip() for ln in bvh_text.splitlines() if ln.strip()]
    if not lines or lines[0] != "HIERARCHY":
        raise ValueError("Invalid BVH: missing HIERARCHY header")

    joints: List[BvhJoint] = []
    joint_stack: List[Optional[int]] = []
    pending_kind: Optional[str] = None
    pending_name: Optional[str] = None
    motion_idx: Optional[int] = None

    for idx, line in enumerate(lines):
        if line == "MOTION":
            motion_idx = idx
            break
        tokens = line.split()
        kw = tokens[0]
        if kw in ("ROOT", "JOINT") and len(tokens) >= 2:
            pending_kind = "JOINT"
            pending_name = " ".join(tokens[1:])
        elif kw == "End" and len(tokens) >= 2 and tokens[1] == "Site":
            pending_kind = "END_SITE"
            pending_name = None
        elif kw == "{":
            if pending_kind == "JOINT" and pending_name is not None:
                parent_idx = joint_stack[-1] if joint_stack else None
                j_idx = len(joints)
                joints.append(BvhJoint(name=pending_name, parent_idx=parent_idx))
                joint_stack.append(j_idx)
            else:
                joint_stack.append(None)
            pending_kind = None
            pending_name = None
        elif kw == "}":
            if joint_stack:
                joint_stack.pop()
        elif kw == "OFFSET" and len(tokens) >= 4:
            off = (float(tokens[1]), float(tokens[2]), float(tokens[3]))
            if joint_stack:
                top = joint_stack[-1]
                if top is not None:
                    joints[top].offset = off
                elif len(joint_stack) >= 2 and joint_stack[-2] is not None:
                    joints[joint_stack[-2]].end_site_offset = off
        elif kw == "CHANNELS" and len(tokens) >= 3:
            count = int(tokens[1])
            ch_names = tokens[2 : 2 + count]
            if len(ch_names) != count:
                raise ValueError(f"BVH CHANNELS count mismatch on line: {line}")
            if joint_stack and joint_stack[-1] is not None:
                joints[joint_stack[-1]].channels = ch_names

    if motion_idx is None:
        raise ValueError("Invalid BVH: missing MOTION section")

    expected_channels = sum(len(j.channels) for j in joints)
    if expected_channels == 0:
        raise ValueError("Invalid BVH: no animated channels found in HIERARCHY")

    declared_frames: Optional[int] = None
    frame_time: float = 1.0 / 30.0
    frames: List[List[float]] = []

    for line in lines[motion_idx + 1 :]:
        if line.startswith("Frames:"):
            declared_frames = int(line.split(":", 1)[1].strip())
        elif line.startswith("Frame Time:"):
            frame_time = float(line.split(":", 1)[1].strip())
        else:
            vals = [float(x) for x in line.split()]
            if len(vals) < expected_channels:
                raise ValueError(
                    f"BVH frame has {len(vals)} values, expected {expected_channels}"
                )
            frames.append(vals[:expected_channels])

    if declared_frames is not None and len(frames) > declared_frames:
        frames = frames[:declared_frames]
    if not frames:
        raise ValueError("Invalid BVH: MOTION section contains 0 frames")

    return joints, frame_time, frames


def _parse_bvh(bvh_text: str) -> Tuple[List[Tuple[str, List[str]]], float, List[List[float]]]:
    """Parse BVH HIERARCHY and MOTION sections into `(animated_joints, frame_time, frames)`."""
    bvh_joints, frame_time, frames = _parse_bvh_hierarchy(bvh_text)
    animated = [(j.name, j.channels) for j in bvh_joints if j.channels]
    return animated, frame_time, frames


def _compute_bvh_rest_positions(bvh_joints: List[BvhJoint]) -> List[Tuple[float, float, float]]:
    positions: List[Tuple[float, float, float]] = []
    for joint in bvh_joints:
        ox, oy, oz = joint.offset
        if joint.parent_idx is not None and 0 <= joint.parent_idx < len(positions):
            px, py, pz = positions[joint.parent_idx]
            positions.append((px + ox, py + oy, pz + oz))
        else:
            positions.append((ox, oy, oz))
    return positions


def _detect_bvh_up_axis_and_scale(
    bvh_joints: List[BvhJoint],
    rest_positions: List[Tuple[float, float, float]],
    mapped_names: List[str],
    up_axis: str = "auto",
    unit_scale: Optional[float] = None,
) -> Tuple[str, Tuple[float, float, float, float], float]:
    """Auto-detect BVH up-axis (`y` vs `z`) and unit scale (cm/inch/mm -> meters) from rest pose."""
    mode = str(up_axis or "auto").strip().lower()
    if mode not in ("auto", "y", "z"):
        raise ValueError(f"Invalid BVH up_axis '{up_axis}'; expected 'auto', 'y', or 'z'")

    by_canonical: Dict[str, int] = {}
    for idx, cname in enumerate(mapped_names):
        if cname not in by_canonical:
            by_canonical[cname] = idx

    pelvis_idx = by_canonical.get("SKEL_Pelvis")
    if pelvis_idx is None:
        pelvis_idx = by_canonical.get("SKEL_ROOT", 0 if bvh_joints else None)

    head_idx: Optional[int] = None
    for cand in ("SKEL_Head", "SKEL_Neck_1", "SKEL_Spine3", "SKEL_Spine2", "SKEL_Spine1"):
        if cand in by_canonical and by_canonical[cand] != pelvis_idx:
            head_idx = by_canonical[cand]
            break

    up_vec = (0.0, 0.0, 0.0)
    pelvis_to_head_dist = 0.0
    if pelvis_idx is not None and head_idx is not None:
        p0 = rest_positions[pelvis_idx]
        p1 = rest_positions[head_idx]
        up_vec = (p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2])
        pelvis_to_head_dist = math.sqrt(up_vec[0] ** 2 + up_vec[1] ** 2 + up_vec[2] ** 2)
    elif rest_positions:
        pts = list(rest_positions)
        for idx, j in enumerate(bvh_joints):
            if j.end_site_offset is not None:
                p = rest_positions[idx]
                e = j.end_site_offset
                pts.append((p[0] + e[0], p[1] + e[1], p[2] + e[2]))
        span_x = max(p[0] for p in pts) - min(p[0] for p in pts)
        span_y = max(p[1] for p in pts) - min(p[1] for p in pts)
        span_z = max(p[2] for p in pts) - min(p[2] for p in pts)
        up_vec = (span_x, span_y, span_z)
        # Approximate pelvis_to_head (~38% of full vertical span) when Head/Pelvis are unnamed.
        pelvis_to_head_dist = max(span_y, span_z) * 0.38

    if mode == "auto":
        if abs(up_vec[1]) > abs(up_vec[2]) and abs(up_vec[1]) > 1e-5:
            resolved_up = "y"
        else:
            resolved_up = "z"
    else:
        resolved_up = mode

    if resolved_up == "y":
        q_basis = _axis_angle_quat("X", -90.0 if (mode == "auto" and up_vec[1] < -1e-5) else 90.0)
    else:
        q_basis = (0.0, 0.0, 0.0, 1.0)

    # In auto mode, check if Left/Right landmarks indicate a reversed facing (+Y instead of -Y in Z-up).
    if mode == "auto":
        l_idx = by_canonical.get("SKEL_L_UpperArm", by_canonical.get("SKEL_L_Thigh"))
        r_idx = by_canonical.get("SKEL_R_UpperArm", by_canonical.get("SKEL_R_Thigh"))
        if l_idx is not None and r_idx is not None:
            l_rot = _quat_rotate_vec(q_basis, rest_positions[l_idx])
            r_rot = _quat_rotate_vec(q_basis, rest_positions[r_idx])
            if l_rot[0] < r_rot[0] - 1e-3:
                q_basis = _quat_normalize(_quat_mul(_axis_angle_quat("Z", 180.0), q_basis))

    if unit_scale is not None:
        resolved_scale = float(unit_scale)
        if not math.isfinite(resolved_scale) or resolved_scale <= 0.0:
            raise ValueError(f"BVH unit_scale must be finite and > 0, got {unit_scale}")
    else:
        # Canonical rage9_biped_v1 pelvis-to-head distance is ~0.66m (66cm, 26in, 660mm).
        h = pelvis_to_head_dist
        if h <= 1e-5:
            resolved_scale = 1.0
        elif h > 300.0:
            resolved_scale = 0.001  # millimeters -> meters
        elif h > 35.0:
            resolved_scale = 0.01  # centimeters -> meters (Mixamo / MotionBuilder / Rokoko)
        elif h > 15.0:
            resolved_scale = 0.0254  # inches -> meters
        elif h > 3.0:
            resolved_scale = 0.66 / h  # CMU / decimeter custom mocap units -> canonical meters
        else:
            resolved_scale = 1.0  # already meters

    return resolved_up, q_basis, resolved_scale


def _bvh_to_bclip_data(
    bvh_text: str,
    clip_id: str,
    up_axis: str = "auto",
    unit_scale: Optional[float] = None,
) -> BclipData:
    """Convert BVH text into a canonical Z-up meter `BclipData` structure mapped to `rage9_biped_v1`.

    Automatically detects Y-up vs Z-up basis and cm/inch/mm vs meter units from the rest-pose
    hierarchy (with optional `up_axis` / `unit_scale` overrides), transforms joint rotations into
    canonical armature-space rest-pose deltas, and extracts per-frame `root_motion` deltas.
    """
    bvh_joints, frame_time, frames = _parse_bvh_hierarchy(bvh_text)
    fps = max(1, min(240, int(round(1.0 / frame_time)))) if frame_time > 1e-6 else 30
    frame_count = len(frames)
    duration_ms = max(1, int(round(frame_count * (1.0 / fps) * 1000.0)))

    all_raw_names = [j.name for j in bvh_joints]
    mapped_names = [_remap_bone_name(j.name, all_raw_names) for j in bvh_joints]
    rest_positions = _compute_bvh_rest_positions(bvh_joints)
    _resolved_up, q_basis, resolved_scale = _detect_bvh_up_axis_and_scale(
        bvh_joints, rest_positions, mapped_names, up_axis=up_axis, unit_scale=unit_scale
    )
    q_basis_inv = _quat_conj(q_basis)

    # Precompute channel slice offset for every BVH joint.
    joint_channel_offsets: List[int] = []
    running_off = 0
    for joint in bvh_joints:
        joint_channel_offsets.append(running_off)
        running_off += len(joint.channels)

    # Choose root-motion source joint: prefer SKEL_ROOT, fallback to SKEL_Pelvis, then first animated joint.
    root_joint_idx: Optional[int] = None
    for target_name in ("SKEL_ROOT", "SKEL_Pelvis"):
        for idx, (joint, cname) in enumerate(zip(bvh_joints, mapped_names)):
            if joint.channels and cname == target_name:
                root_joint_idx = idx
                break
        if root_joint_idx is not None:
            break
    if root_joint_idx is None:
        for idx, joint in enumerate(bvh_joints):
            if joint.channels:
                root_joint_idx = idx
                break

    root_motion: List[Tuple[float, float, float, float]] = [(0.0, 0.0, 0.0, 0.0)] * frame_count
    if root_joint_idx is not None:
        rjoint = bvh_joints[root_joint_idx]
        roff = joint_channel_offsets[root_joint_idx]
        rcount = len(rjoint.channels)
        root_samples: List[Tuple[Tuple[float, float, float], float]] = []
        for frame_vals in frames:
            slice_vals = frame_vals[roff : roff + rcount]
            pos_bvh, quat_bvh = _bvh_channels_to_transform(rjoint.channels, slice_vals)
            pos_canon = _quat_rotate_vec(
                q_basis,
                (pos_bvh[0] * resolved_scale, pos_bvh[1] * resolved_scale, pos_bvh[2] * resolved_scale),
            )
            quat_canon = _quat_normalize(_quat_mul(_quat_mul(q_basis, quat_bvh), q_basis_inv))
            root_samples.append((pos_canon, _quat_yaw_rad(quat_canon)))

        root_motion = [(0.0, 0.0, 0.0, 0.0)]
        for (p0, y0), (p1, y1) in zip(root_samples, root_samples[1:]):
            dyaw = math.degrees(math.atan2(math.sin(y1 - y0), math.cos(y1 - y0)))
            root_motion.append((p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2], dyaw))

    used_ids: Set[int] = set()
    tracks: List[BclipBoneTrack] = []

    for idx, (joint, mapped_name) in enumerate(zip(bvh_joints, mapped_names)):
        ch_names = joint.channels
        ch_count = len(ch_names)
        if ch_count == 0:
            continue
        channel_offset = joint_channel_offsets[idx]

        if _is_secondary_physics_bone(mapped_name):
            continue

        canonical_id = RAGE9_BIPED_V1_EXTENDED_BONE_IDS.get(mapped_name)
        if canonical_id is not None and canonical_id in used_ids:
            continue
        if len(tracks) >= MAX_BCLIP_BONES:
            break
        bone_id = resolve_bclip_bone_id(mapped_name, used_ids)

        emit_translation = is_translation_enabled_bone(joint.name, canonical_name=mapped_name) and any(
            c in ch_names for c in ("Xposition", "Yposition", "Zposition")
        )
        translations: Optional[List[Tuple[float, float, float]]] = [] if emit_translation else None
        rotations: List[Tuple[float, float, float, float]] = []

        # Determine rest reference position for rest-relative root/pelvis translations.
        ref_pos_bvh = (0.0, 0.0, 0.0)
        if emit_translation:
            f0_pos, _ = _bvh_channels_to_transform(
                ch_names, frames[0][channel_offset : channel_offset + ch_count]
            )
            off = joint.offset
            off_len = math.sqrt(off[0] ** 2 + off[1] ** 2 + off[2] ** 2)
            f0_len = math.sqrt(f0_pos[0] ** 2 + f0_pos[1] ** 2 + f0_pos[2] ** 2)
            if off_len > 1e-4 and f0_len < 0.25 * off_len:
                ref_pos_bvh = (0.0, 0.0, 0.0)
            elif off_len > 1e-4:
                ref_pos_bvh = off
            else:
                ref_pos_bvh = f0_pos

        prev_quat: Optional[Tuple[float, float, float, float]] = None
        for frame_vals in frames:
            slice_vals = frame_vals[channel_offset : channel_offset + ch_count]
            pos_bvh, quat_bvh = _bvh_channels_to_transform(ch_names, slice_vals)
            if translations is not None:
                delta_bvh = (
                    (pos_bvh[0] - ref_pos_bvh[0]) * resolved_scale,
                    (pos_bvh[1] - ref_pos_bvh[1]) * resolved_scale,
                    (pos_bvh[2] - ref_pos_bvh[2]) * resolved_scale,
                )
                translations.append(_quat_rotate_vec(q_basis, delta_bvh))

            # In BVH, zero-channel rest pose has identity orientation per joint in BVH global axes;
            # conjugating by `q_basis` yields exact Backlot canonical armature-space rest-pose deltas.
            quat_canon = _quat_normalize(_quat_mul(_quat_mul(q_basis, quat_bvh), q_basis_inv))
            if prev_quat is not None and _quat_dot(prev_quat, quat_canon) < 0.0:
                quat_canon = (-quat_canon[0], -quat_canon[1], -quat_canon[2], -quat_canon[3])
            prev_quat = quat_canon
            rotations.append(quat_canon)

        tracks.append(
            BclipBoneTrack(
                bone_id=bone_id,
                translations=translations,
                rotations=rotations,
            )
        )

    # Compute rest pelvis height in meters for proportional runtime pelvis translation scaling.
    bvh_pelvis_mm = 0
    pelvis_idx = next((i for i, mn in enumerate(mapped_names) if mn == "SKEL_Pelvis"), None)
    if pelvis_idx is not None:
        rest_canon_zs = [
            _quat_rotate_vec(q_basis, (p[0] * resolved_scale, p[1] * resolved_scale, p[2] * resolved_scale))[2]
            for p in rest_positions
        ]
        pelvis_z = rest_canon_zs[pelvis_idx]
        floor_z = min(rest_canon_zs) if rest_canon_zs else 0.0
        pelvis_h = pelvis_z - floor_z
        if pelvis_h > 0.10:
            bvh_pelvis_mm = encode_source_pelvis_height_mm(pelvis_h)

    return BclipData(
        clip_name=clip_id,
        fps=fps,
        frame_count=frame_count,
        duration_ms=duration_ms,
        source_pelvis_height_mm=bvh_pelvis_mm,
        tracks=tracks,
        root_motion=root_motion,
    )


def convert_bvh_to_bclip(
    bvh_text: str,
    clip_id: str,
    up_axis: str = "auto",
    unit_scale: Optional[float] = None,
) -> bytes:
    """Parse a BVH clip and serialize it into verified `.bclip` v1 binary bytes."""
    clip = _bvh_to_bclip_data(bvh_text, clip_id, up_axis=up_axis, unit_scale=unit_scale)
    return serialize_bclip(clip)


def convert_bvh_file_to_pack(
    bvh_path: Path,
    out_dir: Path,
    clip_id: Optional[str] = None,
    up_axis: str = "auto",
    unit_scale: Optional[float] = None,
) -> Tuple[Path, Path, Dict[str, Any]]:
    """Convert a `.bvh` file into a verified `.bclip` v1 and starter `manifest.toml` pack."""
    bvh_text = bvh_path.read_text(encoding="utf-8")
    resolved_id = clip_id or re.sub(r"[^a-zA-Z0-9_]+", "_", bvh_path.stem).strip("_") or "bvh_clip"
    clip = _bvh_to_bclip_data(bvh_text, resolved_id, up_axis=up_axis, unit_scale=unit_scale)
    raw_bytes = serialize_bclip(clip)
    info = verify_bclip_bytes(raw_bytes)

    out_dir.mkdir(parents=True, exist_ok=True)
    bclip_rel = f"clips/{resolved_id}_initiator.bclip"
    bclip_path = out_dir / bclip_rel
    bclip_path.parent.mkdir(parents=True, exist_ok=True)
    bclip_path.write_bytes(raw_bytes)

    duration_sec = max(1e-3, clip.duration_ms / 1000.0)
    pack_slug = re.sub(r"[^a-z0-9-]+", "-", resolved_id.lower()).strip("-") or "clip"
    scene_data = SceneExportData(
        pack_id=f"bvh.{pack_slug}",
        pack_name=f"BVH Import ({resolved_id})",
        pack_version="0.1.0",
        scene_id=f"bvh_{resolved_id}".lower(),
        display_name=f"BVH Import: {resolved_id}",
        fps=clip.fps,
        unit_scale=1.0,
        roles=[
            RoleData(
                slot="initiator",
                anim_dict=f"backlot@bvh@{resolved_id}",
                bones=list(RAGE9_BIPED_V1_BONE_IDS.keys()),
                bclip_path=bclip_rel,
            )
        ],
        nodes=[
            NodeData(
                id=resolved_id,
                start_frame=1,
                end_frame=clip.frame_count,
                duration_sec=duration_sec,
                bclips={"initiator": clip},
            )
        ],
    )
    manifest_path, _report_path = write_export_bundle(scene_data, out_dir)
    return bclip_path, manifest_path, info


_BSDF_MAGIC = b"BSDF"
_BSDF_VERSION = 1
_BSDF_MIN_DIM = 4
_BSDF_MAX_DIM = 32
_BSDF_MIN_VOXEL_SIZE_MM = 0.25
_BSDF_MAX_VOXEL_SIZE_MM = 50.0
_BSDF_HEADER_STRUCT = struct.Struct("<4sHHBBBBHHf3f")
_BSDF_TRAILER_STRUCT = struct.Struct("<Q")


def serialize_bsdf(
    dims: Tuple[int, int, int],
    voxel_size_mm: float,
    origin_local: Tuple[float, float, float],
    parent_bone_id: int,
    voxels_i8: Iterable[int],
) -> bytes:
    """Serialize a local signed-distance field into `.bsdf` v1 binary format."""
    if len(dims) != 3:
        raise ValueError(f"BSDF dims must have 3 elements, got {len(dims)}")
    dim_x, dim_y, dim_z = (int(d) for d in dims)
    if not (
        _BSDF_MIN_DIM <= dim_x <= _BSDF_MAX_DIM
        and _BSDF_MIN_DIM <= dim_y <= _BSDF_MAX_DIM
        and _BSDF_MIN_DIM <= dim_z <= _BSDF_MAX_DIM
    ):
        raise ValueError(
            f"BSDF dims must be in [{_BSDF_MIN_DIM}, {_BSDF_MAX_DIM}], got {(dim_x, dim_y, dim_z)}"
        )
    v_mm = float(voxel_size_mm)
    if not math.isfinite(v_mm) or not (_BSDF_MIN_VOXEL_SIZE_MM <= v_mm <= _BSDF_MAX_VOXEL_SIZE_MM):
        raise ValueError(
            f"BSDF voxel_size_mm must be finite and in [{_BSDF_MIN_VOXEL_SIZE_MM}, {_BSDF_MAX_VOXEL_SIZE_MM}], got {voxel_size_mm}"
        )
    if len(origin_local) != 3 or not all(math.isfinite(float(v)) for v in origin_local):
        raise ValueError(f"BSDF origin_local must have 3 finite floats, got {origin_local}")
    ox, oy, oz = (float(v) for v in origin_local)
    bone_id = int(parent_bone_id)
    if not (0 <= bone_id <= 0xFFFF):
        raise ValueError(f"BSDF parent_bone_id must fit in u16, got {parent_bone_id}")

    clamped = [max(-127, min(127, int(v))) for v in voxels_i8]
    expected_count = dim_x * dim_y * dim_z
    if len(clamped) != expected_count:
        raise ValueError(f"BSDF voxel count mismatch: expected {expected_count}, got {len(clamped)}")

    header = _BSDF_HEADER_STRUCT.pack(
        _BSDF_MAGIC,
        _BSDF_VERSION,
        0,
        dim_x,
        dim_y,
        dim_z,
        0,
        bone_id,
        0,
        v_mm,
        ox,
        oy,
        oz,
    )
    payload = struct.pack(f"<{expected_count}b", *clamped)
    body = header + payload
    checksum = _fnv1a_64(body)
    return body + _BSDF_TRAILER_STRUCT.pack(checksum)


def verify_bsdf_bytes(data: bytes) -> Dict[str, Any]:
    """Verify magic, version, bounds, byte length, and FNV-1a-64 trailer of a `.bsdf` v1 buffer."""
    min_len = _BSDF_HEADER_STRUCT.size + _BSDF_TRAILER_STRUCT.size
    if len(data) < min_len:
        raise ValueError(f"bsdf buffer too short: {len(data)} < {min_len}")

    (
        magic,
        version,
        flags,
        dim_x,
        dim_y,
        dim_z,
        reserved_dim,
        parent_bone_id,
        reserved_u16,
        voxel_size_mm,
        ox,
        oy,
        oz,
    ) = _BSDF_HEADER_STRUCT.unpack_from(data, 0)
    if magic != _BSDF_MAGIC:
        raise ValueError(f"Invalid bsdf magic: {magic!r}")
    if version != _BSDF_VERSION:
        raise ValueError(f"Unsupported bsdf version: {version}")
    if not (
        _BSDF_MIN_DIM <= dim_x <= _BSDF_MAX_DIM
        and _BSDF_MIN_DIM <= dim_y <= _BSDF_MAX_DIM
        and _BSDF_MIN_DIM <= dim_z <= _BSDF_MAX_DIM
    ):
        raise ValueError(
            f"Invalid bsdf dims (expected [{_BSDF_MIN_DIM}, {_BSDF_MAX_DIM}]): {(dim_x, dim_y, dim_z)}"
        )
    if not math.isfinite(voxel_size_mm) or not (
        _BSDF_MIN_VOXEL_SIZE_MM <= voxel_size_mm <= _BSDF_MAX_VOXEL_SIZE_MM
    ):
        raise ValueError(
            f"Invalid bsdf voxel_size_mm (expected [{_BSDF_MIN_VOXEL_SIZE_MM}, {_BSDF_MAX_VOXEL_SIZE_MM}]): {voxel_size_mm}"
        )
    if not (math.isfinite(ox) and math.isfinite(oy) and math.isfinite(oz)):
        raise ValueError(f"Non-finite bsdf origin_local: {(ox, oy, oz)}")

    voxel_count = dim_x * dim_y * dim_z
    expected_len = _BSDF_HEADER_STRUCT.size + voxel_count + _BSDF_TRAILER_STRUCT.size
    if len(data) != expected_len:
        raise ValueError(f"bsdf byte length mismatch: expected {expected_len}, got {len(data)}")

    payload_end = len(data) - _BSDF_TRAILER_STRUCT.size
    (stored_checksum,) = _BSDF_TRAILER_STRUCT.unpack_from(data, payload_end)
    computed_checksum = _fnv1a_64(data[:payload_end])
    if stored_checksum != computed_checksum:
        raise ValueError(
            f"bsdf FNV-1a-64 checksum mismatch: stored={stored_checksum:#018x}, computed={computed_checksum:#018x}"
        )

    return {
        "magic": "BSDF",
        "version": version,
        "flags": flags,
        "reserved_dim": reserved_dim,
        "reserved_u16": reserved_u16,
        "dims": (dim_x, dim_y, dim_z),
        "parent_bone_id": parent_bone_id,
        "voxel_size_mm": voxel_size_mm,
        "origin_local": (ox, oy, oz),
        "voxel_count": voxel_count,
        "byte_size": len(data),
        "checksum_fnv1a64": stored_checksum,
    }


def bake_sdf_from_sampler(
    dims: Tuple[int, int, int],
    voxel_size_mm: float,
    origin_local: Tuple[float, float, float],
    parent_bone_id: int,
    sampler_fn: Any,
) -> bytes:
    """Sample `sampler_fn((x, y, z))` in meters at X-fastest grid vertices `origin + (x, y, z) * voxel_m`,
    quantize signed distances in voxel units (`round(dist_m / voxel_m)` clamped to `[-127, 127]`),
    and serialize `.bsdf` v1 matching `crates/backlot-stage/src/local_sdf.rs::LocalSdfGrid::bake_from_fn`.
    """
    dim_x, dim_y, dim_z = (int(d) for d in dims)
    v_mm = float(voxel_size_mm)
    voxel_size_m = v_mm * 0.001
    ox, oy, oz = (float(origin_local[0]), float(origin_local[1]), float(origin_local[2]))
    voxels_i8: List[int] = []
    for z in range(dim_z):
        pz = oz + z * voxel_size_m
        for y in range(dim_y):
            py = oy + y * voxel_size_m
            for x in range(dim_x):
                px = ox + x * voxel_size_m
                dist_m = float(sampler_fn((px, py, pz)))
                if math.isnan(dist_m):
                    q = 0
                elif math.isinf(dist_m):
                    q = 127 if dist_m > 0.0 else -127
                else:
                    q = max(-127, min(127, _round_half_away_from_zero(dist_m / voxel_size_m)))
                voxels_i8.append(q)
    return serialize_bsdf((dim_x, dim_y, dim_z), v_mm, (ox, oy, oz), parent_bone_id, voxels_i8)


VALID_GARMENT_REFIT_MODES = ("natural", "compressed", "squished", "rigid_armor")


def _quantize_mm_5(mm: float) -> int:
    """Round millimeters to nearest 5 mm increment (matching Rust `backlot_bridge::quantize_mm_5`)."""
    if not math.isfinite(mm):
        return 0
    return max(0, int(round(mm / 5.0)) * 5)


def _percentile_sorted(vals: List[float], q: float) -> Optional[float]:
    if not vals:
        return None
    s = sorted(vals)
    idx = _clamp(q, 0.0, 1.0) * (len(s) - 1)
    lo = int(math.floor(idx))
    hi = min(len(s) - 1, lo + 1)
    frac = idx - lo
    return s[lo] + (s[hi] - s[lo]) * frac


def _sanitize_body_id(raw: str) -> str:
    slug = re.sub(r"[^a-z0-9.-]+", "-", str(raw or "").strip().lower())
    slug = re.sub(r"-{2,}", "-", slug).strip(".-")
    if not slug:
        return "custom.blender-body"
    if "." not in slug:
        return f"custom.{slug}"
    return slug


def _detect_aux_side(lower_name: str) -> Optional[str]:
    tokens = [t for t in re.split(r"[^a-z0-9]+", lower_name) if t]
    if any(t in ("l", "left", "lt") for t in tokens):
        return "l"
    if any(t in ("r", "right", "rt") for t in tokens):
        return "r"
    if any(t.startswith("left") or t.endswith("left") for t in tokens):
        return "l"
    if any(t.startswith("right") or t.endswith("right") for t in tokens):
        return "r"
    if lower_name.endswith(("_l", ".l", "l01", "l1")):
        return "l"
    if lower_name.endswith(("_r", ".r", "r01", "r1")):
        return "r"
    return None


def classify_aux_bone_role_pure(bone_name: str) -> Optional[str]:
    """Pure-Python mirror of Rust `backlot_stage::classify_aux_bone_role`."""
    trimmed = str(bone_name or "").strip()
    if not trimmed or trimmed in RAGE9_BIPED_V1_BONE_IDS:
        return None
    lower = trimmed.lower()
    if lower.startswith("facial_"):
        return None

    side = _detect_aux_side(lower)
    if (
        "breast" in lower
        or "pec" in lower
        or "boob" in lower
        or "bust" in lower
        or "mamm" in lower
        or ("chest" in lower and side is not None)
    ):
        if side == "l":
            return "@role:aux.chest_l"
        if side == "r":
            return "@role:aux.chest_r"
        return None

    if (
        "glute" in lower
        or "butt" in lower
        or "rear" in lower
        or "hip_pad" in lower
        or "hippad" in lower
        or ("cheek" in lower and "face" not in lower and "facial" not in lower)
    ):
        if side == "l":
            return "@role:aux.glute_l"
        if side == "r":
            return "@role:aux.glute_r"
        return None

    if "wing" in lower or "pinion" in lower:
        if side == "l":
            return "@role:aux.wing_l"
        if side == "r":
            return "@role:aux.wing_r"
        return None

    if "tail" in lower or "caudal" in lower:
        if "pony" in lower or "pig" in lower or "hair" in lower:
            return "@role:aux.cloth_hair"
        return "@role:aux.tail_chain"

    if any(k in lower for k in ("belly", "abdomen", "stomach", "tummy", "gut", "paunch")):
        return "@role:aux.belly"

    # Orifice / spreader pelvic ring & labia / perineum helper bones (Stage 0 mirror).
    if "sphincter" in lower or "anal_ring" in lower or "analring" in lower:
        return "@role:aux.sphincter_ring"
    if "perineum" in lower or "taint" in lower:
        return "@role:aux.perineum"
    if "pelvis_ring" in lower or "orifice_ring" in lower:
        if "top" in lower or "upper" in lower or "ant" in lower:
            return "@role:aux.pelvis_ring_top"
        if "bot" in lower or "lower" in lower or "post" in lower:
            return "@role:aux.pelvis_ring_bot"
        if side == "l":
            return "@role:aux.pelvis_ring_l"
        if side == "r":
            return "@role:aux.pelvis_ring_r"
        return None
    if "labia" in lower:
        if side == "l":
            return "@role:aux.labia_l"
        if side == "r":
            return "@role:aux.labia_r"

    if any(
        k in lower
        for k in (
            "genital",
            "groin",
            "crotch",
            "pelvis_aux",
            "phall",
            "penis",
            "shaft",
            "scrot",
            "vulva",
            "labia",
        )
    ):
        return "@role:aux.genital_chain"

    if any(
        k in lower
        for k in (
            "hair",
            "braid",
            "bang",
            "ponytail",
            "cloak",
            "cape",
            "coat",
            "skirt",
            "dress",
            "ribbon",
            "scarf",
            "tassel",
            "cloth",
            "pouch",
            "holster",
            "earring",
            "pendant",
            "dangler",
        )
    ):
        return "@role:aux.cloth_hair"

    return None


def measure_mesh_body_profile_pure(
    vertices: Iterable[Tuple[float, float, float]],
    bone_positions: Optional[Dict[str, Tuple[float, float, float]]] = None,
    bone_names: Optional[Iterable[str]] = None,
    body_id: str = "custom.blender-body",
    name: str = "Blender Body",
    version: str = "1.0.0",
    default_refit_mode: str = "natural",
) -> Dict[str, Any]:
    """Measure canonical Z-up meter mesh vertices (`-Y` forward, `+Y` back, `+X` left) along
    `SKEL_*` bones using 95th-percentile anterior/posterior/lateral/limb slices and auto-classify
    `@role:aux.*` bones into a dict matching Rust `backlot_stage::BodyProfileSpec`.
    """
    pts = [
        (float(v[0]), float(v[1]), float(v[2]))
        for v in vertices
        if len(v) >= 3 and all(math.isfinite(float(c)) for c in v[:3])
    ]
    if len(pts) < 8:
        raise ValueError(f"mesh requires at least 8 finite vertices for body calibration (got {len(pts)})")

    z_min = min(p[2] for p in pts)
    z_max = max(p[2] for p in pts)
    height_m = z_max - z_min
    if height_m < 0.40:
        raise ValueError(f"mesh vertical height {height_m:.3f}m is too small (< 0.40m); apply scale first")

    # Normalize floor to z=0 and recenter torso centerline X/Y from spine/pelvis bones or core vertices.
    norm_pts = [(p[0], p[1], p[2] - z_min) for p in pts]
    raw_bones = bone_positions or {}
    all_bone_keys = list(raw_bones.keys())
    canon_bones: Dict[str, Tuple[float, float, float]] = {}
    for bname, bpos in raw_bones.items():
        cname = _remap_bone_name(bname, all_bone_keys)
        if cname not in canon_bones or bname == cname:
            canon_bones[cname] = (float(bpos[0]), float(bpos[1]), float(bpos[2]) - z_min)

    if "SKEL_Pelvis" in canon_bones:
        cx, cy = canon_bones["SKEL_Pelvis"][0], canon_bones["SKEL_Pelvis"][1]
    else:
        xs = sorted(p[0] for p in norm_pts)
        ys = sorted(p[1] for p in norm_pts)
        cx, cy = xs[len(xs) // 2], ys[len(ys) // 2]

    centered = [(p[0] - cx, p[1] - cy, p[2]) for p in norm_pts]

    def _bone_z(cname: str, frac_fallback: float) -> float:
        if cname in canon_bones:
            return _clamp(canon_bones[cname][2], 0.05 * height_m, 0.98 * height_m)
        return frac_fallback * height_m

    pelvis_z = _bone_z("SKEL_Pelvis", 0.52)
    belly_z = _bone_z("SKEL_Spine1", 0.62)
    chest_z = _bone_z("SKEL_Spine3", 0.74)
    shoulder_z = (
        0.5 * (canon_bones["SKEL_L_UpperArm"][2] + canon_bones["SKEL_R_UpperArm"][2])
        if ("SKEL_L_UpperArm" in canon_bones and "SKEL_R_UpperArm" in canon_bones)
        else _bone_z("SKEL_Spine3", 0.82)
    )
    if shoulder_z <= pelvis_z + 0.15:
        shoulder_z = max(pelvis_z + 0.25, 0.82 * height_m)

    def _band_slice(z_center: float, half_band: float, max_abs_x: float) -> Tuple[List[float], List[float], List[float]]:
        ant: List[float] = []
        post: List[float] = []
        lat: List[float] = []
        for x, y, z in centered:
            if abs(z - z_center) <= half_band and abs(x) <= max_abs_x:
                lat.append(abs(x))
                if y <= 0.0:
                    ant.append(-y)
                else:
                    post.append(y)
        return ant, post, lat

    # Restrict torso X band to exclude outstretched T-pose arms.
    torso_max_x = max(0.28, 0.19 * height_m)
    pel_ant_v, pel_post_v, pel_lat_v = _band_slice(pelvis_z, 0.055 * height_m, torso_max_x)
    bel_ant_v, bel_post_v, bel_lat_v = _band_slice(belly_z, 0.055 * height_m, torso_max_x)
    ch_ant_v, ch_post_v, ch_lat_v = _band_slice(chest_z, 0.060 * height_m, torso_max_x)

    def _mm_or(val_m: Optional[float], fallback_mm: float, lo: int, hi: int) -> int:
        raw = (val_m * 1000.0) if (val_m is not None and math.isfinite(val_m)) else fallback_mm
        return max(lo, min(hi, _quantize_mm_5(raw)))

    chest_anterior_mm = _mm_or(_percentile_sorted(ch_ant_v, 0.95), 130.0, 25, 450)
    chest_posterior_mm = _mm_or(_percentile_sorted(ch_post_v, 0.95), 100.0, 25, 350)
    chest_width_mm = _mm_or(
        (2.0 * _percentile_sorted(ch_lat_v, 0.95)) if ch_lat_v else None, 330.0, 140, 720
    )

    belly_anterior_mm = _mm_or(_percentile_sorted(bel_ant_v, 0.95), 120.0, 25, 480)
    belly_posterior_mm = _mm_or(_percentile_sorted(bel_post_v, 0.95), 95.0, 25, 350)
    waist_width_mm = _mm_or(
        (2.0 * _percentile_sorted(bel_lat_v, 0.95)) if bel_lat_v else None, 290.0, 130, 720
    )

    pelvis_anterior_mm = _mm_or(_percentile_sorted(pel_ant_v, 0.95), 110.0, 25, 420)
    pelvis_posterior_mm = _mm_or(_percentile_sorted(pel_post_v, 0.95), 130.0, 25, 420)
    hip_width_mm = _mm_or(
        (2.0 * _percentile_sorted(pel_lat_v, 0.95)) if pel_lat_v else None, 350.0, 140, 720
    )

    # Shoulder width from L/R UpperArm bones or 95th-percentile shoulder slice.
    if "SKEL_L_UpperArm" in canon_bones and "SKEL_R_UpperArm" in canon_bones:
        sh_dist_m = abs(canon_bones["SKEL_L_UpperArm"][0] - canon_bones["SKEL_R_UpperArm"][0])
        shoulder_width_mm = _mm_or(sh_dist_m, 410.0, 220, 760)
    else:
        _, _, sh_lat_v = _band_slice(shoulder_z, 0.045 * height_m, 0.30 * height_m)
        shoulder_width_mm = _mm_or(
            (2.0 * _percentile_sorted(sh_lat_v, 0.95)) if sh_lat_v else None,
            max(float(chest_width_mm), 380.0),
            220,
            760,
        )

    # Arm radius from arm vertices or bone-proportional estimate.
    arm_r_samples: List[float] = []
    for x, y, z in centered:
        if abs(z - shoulder_z) <= 0.10 * height_m and abs(x) > (shoulder_width_mm / 2000.0) + 0.03:
            arm_r_samples.append(math.hypot(y, z - shoulder_z))
    arm_radius_mm = _mm_or(_percentile_sorted(arm_r_samples, 0.95), 45.0, 22, 140)

    # Thigh radius from single-leg cross section around 36% height.
    thigh_z = (
        0.5 * (canon_bones["SKEL_L_Thigh"][2] + canon_bones["SKEL_L_Calf"][2])
        if ("SKEL_L_Thigh" in canon_bones and "SKEL_L_Calf" in canon_bones)
        else 0.36 * height_m
    )
    thigh_pts = [(x, y) for x, y, z in centered if abs(z - thigh_z) <= 0.045 * height_m and x > 0.015]
    if len(thigh_pts) >= 6:
        tx_c = sum(p[0] for p in thigh_pts) / len(thigh_pts)
        ty_c = sum(p[1] for p in thigh_pts) / len(thigh_pts)
        thigh_r_vals = [math.hypot(p[0] - tx_c, p[1] - ty_c) for p in thigh_pts]
        thigh_radius_mm = _mm_or(_percentile_sorted(thigh_r_vals, 0.95), 85.0, 35, 200)
    else:
        thigh_radius_mm = _mm_or(None, max(65.0, hip_width_mm * 0.24), 35, 200)

    # Limb & height lengths from bones when available, else anatomical proportions.
    def _dist3(a: Tuple[float, float, float], b: Tuple[float, float, float]) -> float:
        return math.sqrt((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2)

    upper_leg_m = (
        _dist3(canon_bones["SKEL_L_Thigh"], canon_bones["SKEL_L_Calf"])
        if ("SKEL_L_Thigh" in canon_bones and "SKEL_L_Calf" in canon_bones)
        else 0.268 * height_m
    )
    lower_leg_m = (
        _dist3(canon_bones["SKEL_L_Calf"], canon_bones["SKEL_L_Foot"])
        if ("SKEL_L_Calf" in canon_bones and "SKEL_L_Foot" in canon_bones)
        else 0.262 * height_m
    )
    heel_m = canon_bones["SKEL_L_Foot"][2] if "SKEL_L_Foot" in canon_bones else 0.025
    if "SKEL_L_Hand" in canon_bones and "SKEL_R_Hand" in canon_bones:
        arm_span_m = max(
            abs(canon_bones["SKEL_L_Hand"][0] - canon_bones["SKEL_R_Hand"][0]),
            0.70 * height_m,
        )
    else:
        arm_span_m = 1.005 * height_m

    pelvis_height_mm = _mm_or(pelvis_z, 920.0, 450, 1350)
    shoulder_height_mm = _mm_or(shoulder_z, 1440.0, max(pelvis_height_mm + 150, 750), 2050)

    metrics_mm: Dict[str, int] = {
        "pelvis_height_mm": pelvis_height_mm,
        "shoulder_height_mm": shoulder_height_mm,
        "shoulder_width_mm": shoulder_width_mm,
        "arm_span_mm": _mm_or(arm_span_m, 1750.0, 800, 2400),
        "upper_leg_mm": _mm_or(upper_leg_m, 470.0, 200, 700),
        "lower_leg_mm": _mm_or(lower_leg_m, 460.0, 200, 700),
        "heel_offset_mm": _mm_or(heel_m, 25.0, 0, 180),
        "chest_anterior_mm": chest_anterior_mm,
        "chest_posterior_mm": chest_posterior_mm,
        "chest_width_mm": chest_width_mm,
        "belly_anterior_mm": belly_anterior_mm,
        "belly_posterior_mm": belly_posterior_mm,
        "waist_width_mm": waist_width_mm,
        "pelvis_anterior_mm": pelvis_anterior_mm,
        "pelvis_posterior_mm": pelvis_posterior_mm,
        "hip_width_mm": hip_width_mm,
        "arm_radius_mm": arm_radius_mm,
        "thigh_radius_mm": thigh_radius_mm,
    }

    # Auto-classify auxiliary bones (`@role:aux.*`).
    grouped_aux: Dict[str, List[str]] = {}
    all_candidate_bones: List[str] = []
    if bone_names is not None:
        all_candidate_bones.extend(str(b) for b in bone_names)
    all_candidate_bones.extend(str(b) for b in raw_bones.keys())
    for raw_b in all_candidate_bones:
        role = classify_aux_bone_role_pure(raw_b)
        if role is not None:
            lst = grouped_aux.setdefault(role, [])
            if raw_b not in lst:
                lst.append(raw_b)
    aux_bones: Dict[str, Any] = {}
    for role in sorted(grouped_aux.keys()):
        names = sorted(grouped_aux[role])
        aux_bones[role] = names[0] if len(names) == 1 else names

    refit_mode = str(default_refit_mode or "natural").strip().lower()
    if refit_mode not in VALID_GARMENT_REFIT_MODES:
        refit_mode = "natural"

    clean_version = str(version or "1.0.0").strip()
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?", clean_version):
        clean_version = "1.0.0"

    return {
        "schema_version": 1,
        "body": {
            "id": _sanitize_body_id(body_id),
            "name": str(name or "Blender Body").strip() or "Blender Body",
            "version": clean_version,
            "description": f"Measured in Blender from {len(pts)} mesh vertices ({len(aux_bones)} aux role(s))",
        },
        "metrics_mm": metrics_mm,
        "aux_bones": aux_bones,
        "garment_refit": {"default_mode": refit_mode},
    }


def format_body_profile_toml(profile: Dict[str, Any]) -> str:
    """Serialize a body profile dictionary into lint-clean `body_profile.toml` matching Rust
    `backlot_stage::BodyProfileSpec` (`#[serde(deny_unknown_fields)]`).
    """
    schema_version = int(profile.get("schema_version", 1))
    body = profile.get("body", {})
    metrics = profile.get("metrics_mm", {})
    aux_bones = profile.get("aux_bones", {})
    garment_refit = profile.get("garment_refit", {})
    match_block = profile.get("match", {})

    lines: List[str] = [
        "#:schema ../../schemas/body_profile.schema.json",
        f"schema_version = {schema_version}",
        "",
        "[body]",
        f"id = {_toml_str(str(body.get('id', 'custom.blender-body')))}",
        f"name = {_toml_str(str(body.get('name', 'Blender Body')))}",
        f"version = {_toml_str(str(body.get('version', '1.0.0')))}",
    ]
    if body.get("description"):
        lines.append(f"description = {_toml_str(str(body['description']))}")

    if any(match_block.get(k) for k in ("ped_model_hashes", "base_body_upper_hashes", "base_body_lower_hashes", "skeleton_sig_hashes")):
        lines.extend(["", "[match]"])
        for k in ("ped_model_hashes", "base_body_upper_hashes", "base_body_lower_hashes", "skeleton_sig_hashes"):
            vals = match_block.get(k)
            if vals:
                lines.append(f"{k} = [{', '.join(str(int(v)) for v in vals)}]")

    lines.extend(["", "[metrics_mm]"])
    metric_order = (
        "pelvis_height_mm",
        "shoulder_height_mm",
        "shoulder_width_mm",
        "arm_span_mm",
        "upper_leg_mm",
        "lower_leg_mm",
        "heel_offset_mm",
        "chest_anterior_mm",
        "chest_posterior_mm",
        "chest_width_mm",
        "chest_depth_mm",
        "belly_anterior_mm",
        "belly_posterior_mm",
        "waist_width_mm",
        "belly_depth_mm",
        "pelvis_anterior_mm",
        "pelvis_posterior_mm",
        "hip_width_mm",
        "pelvis_depth_mm",
        "arm_radius_mm",
        "thigh_radius_mm",
        "limb_radius_mm",
    )
    for k in metric_order:
        if k in metrics and metrics[k] is not None:
            lines.append(f"{k} = {int(metrics[k])}")

    if aux_bones:
        lines.extend(["", "[aux_bones]"])
        for role in sorted(aux_bones.keys()):
            val = aux_bones[role]
            if isinstance(val, list):
                rendered = "[" + ", ".join(_toml_str(str(item)) for item in val) + "]"
            else:
                rendered = _toml_str(str(val))
            lines.append(f"{_toml_str(str(role))} = {rendered}")

    default_mode = str(garment_refit.get("default_mode", "natural")).strip().lower()
    if default_mode not in VALID_GARMENT_REFIT_MODES:
        default_mode = "natural"
    lines.extend(["", "[garment_refit]", f"default_mode = {_toml_str(default_mode)}", ""])
    return "\n".join(lines)


def detect_bclip_loop_continuity(
    clip: BclipData,
    pos_tol_m: float = 0.04,
    rot_tol_deg: float = 12.0,
    max_root_travel_m: float = 0.10,
) -> Tuple[bool, float, float]:
    """Check whether frame 0 and frame N-1 of `clip` form a clean in-place loop.

    Returns `(is_looping, max_rot_delta_deg, max_pos_delta_m)`.
    """
    if clip.frame_count < 4 or not clip.tracks:
        return (False, 180.0, 0.0)

    max_rot_deg = 0.0
    max_pos_m = 0.0
    for tr in clip.tracks:
        if tr.rotations and len(tr.rotations) >= 2:
            q0 = _quat_normalize(tr.rotations[0])
            q1 = _quat_normalize(tr.rotations[-1])
            dot = _clamp(abs(_quat_dot(q0, q1)), 0.0, 1.0)
            ang_deg = math.degrees(2.0 * math.acos(dot))
            max_rot_deg = max(max_rot_deg, ang_deg)
        if tr.translations and len(tr.translations) >= 2:
            p0 = tr.translations[0]
            p1 = tr.translations[-1]
            dp = math.sqrt((p1[0] - p0[0]) ** 2 + (p1[1] - p0[1]) ** 2 + (p1[2] - p0[2]) ** 2)
            max_pos_m = max(max_pos_m, dp)

    root_travel_m = 0.0
    if clip.root_motion:
        rx = sum(s[0] for s in clip.root_motion)
        ry = sum(s[1] for s in clip.root_motion)
        root_travel_m = math.hypot(rx, ry)

    is_looping = (
        max_rot_deg <= rot_tol_deg
        and max_pos_m <= pos_tol_m
        and root_travel_m <= max_root_travel_m
    )
    return (is_looping, round(max_rot_deg, 3), round(max_pos_m, 4))


def check_bclip_loop_seam(
    clip: BclipData,
    pos_tol_m: float = 0.04,
    rot_tol_deg: float = 12.0,
    max_root_travel_m: float = 0.10,
) -> Dict[str, Any]:
    """Validate frame-0 vs frame-(N-1) loop-seam continuity for a looping `.bclip`.

    Non-looping clips pass immediately with `checked=False`. Looping clips report the worst
    angular discontinuity (deg), worst positional discontinuity (m), total root travel (m),
    and offending bone IDs so preflight/export can flag seam pops before hitting the engine.
    """
    if not clip.looping:
        return {
            "clip_name": clip.clip_name,
            "checked": False,
            "ok": True,
            "max_rot_delta_deg": 0.0,
            "max_pos_delta_m": 0.0,
            "root_travel_m": 0.0,
            "worst_rot_bone_id": None,
            "worst_pos_bone_id": None,
        }
    if clip.frame_count < 2 or not clip.tracks:
        return {
            "clip_name": clip.clip_name,
            "checked": True,
            "ok": True,
            "max_rot_delta_deg": 0.0,
            "max_pos_delta_m": 0.0,
            "root_travel_m": 0.0,
            "worst_rot_bone_id": None,
            "worst_pos_bone_id": None,
        }

    max_rot_deg = 0.0
    max_pos_m = 0.0
    worst_rot_id: Optional[int] = None
    worst_pos_id: Optional[int] = None
    for tr in clip.tracks:
        if tr.rotations and len(tr.rotations) >= 2:
            q0 = _quat_normalize(tr.rotations[0])
            q1 = _quat_normalize(tr.rotations[-1])
            dot = _clamp(abs(_quat_dot(q0, q1)), 0.0, 1.0)
            ang_deg = math.degrees(2.0 * math.acos(dot))
            if ang_deg > max_rot_deg:
                max_rot_deg = ang_deg
                worst_rot_id = tr.bone_id
        if tr.translations and len(tr.translations) >= 2:
            p0 = tr.translations[0]
            p1 = tr.translations[-1]
            dp = math.sqrt((p1[0] - p0[0]) ** 2 + (p1[1] - p0[1]) ** 2 + (p1[2] - p0[2]) ** 2)
            if dp > max_pos_m:
                max_pos_m = dp
                worst_pos_id = tr.bone_id

    root_travel_m = 0.0
    if clip.root_motion:
        rx = sum(s[0] for s in clip.root_motion)
        ry = sum(s[1] for s in clip.root_motion)
        root_travel_m = math.hypot(rx, ry)

    ok = (
        max_rot_deg <= rot_tol_deg
        and max_pos_m <= pos_tol_m
        and root_travel_m <= max_root_travel_m
    )
    return {
        "clip_name": clip.clip_name,
        "checked": True,
        "ok": ok,
        "max_rot_delta_deg": round(max_rot_deg, 3),
        "max_pos_delta_m": round(max_pos_m, 4),
        "root_travel_m": round(root_travel_m, 4),
        "worst_rot_bone_id": worst_rot_id,
        "worst_pos_bone_id": worst_pos_id,
    }


def detect_bclip_foot_contacts_pure(
    clip: BclipData,
    ang_vel_thresh_deg_s: float = 45.0,
) -> Dict[str, Any]:
    """Detect planted vs swing frames for left/right legs directly from `.bclip` tracks and
    synthesize rising-edge `foot_plant_l` / `foot_plant_r` audio/contact markers.
    """
    n = clip.frame_count
    fps = max(1, clip.fps)
    dt = 1.0 / float(fps)
    tracks_by_id = {t.bone_id: t for t in clip.tracks}

    def _side_ang_speed(bone_ids: Tuple[int, ...]) -> List[float]:
        speeds = [0.0] * n
        active = [tracks_by_id[b] for b in bone_ids if b in tracks_by_id and tracks_by_id[b].rotations]
        if not active or n < 2:
            return speeds
        for f in range(n):
            f_prev = max(0, f - 1)
            f_next = min(n - 1, f + 1)
            span = max(1, f_next - f_prev) * dt
            total_deg_s = 0.0
            for tr in active:
                q0 = _quat_normalize(tr.rotations[f_prev])  # type: ignore[index]
                q1 = _quat_normalize(tr.rotations[f_next])  # type: ignore[index]
                dot = _clamp(abs(_quat_dot(q0, q1)), 0.0, 1.0)
                total_deg_s += math.degrees(2.0 * math.acos(dot)) / span
            speeds[f] = total_deg_s
        return speeds

    left_ids = (
        RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Thigh"],
        RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Calf"],
        RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Foot"],
    )
    right_ids = (
        RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Thigh"],
        RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Calf"],
        RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Foot"],
    )
    left_spd = _side_ang_speed(left_ids)
    right_spd = _side_ang_speed(right_ids)
    left_planted = [f for f, s in enumerate(left_spd) if s <= ang_vel_thresh_deg_s]
    right_planted = [f for f, s in enumerate(right_spd) if s <= ang_vel_thresh_deg_s]

    markers: List[BclipMarker] = []
    for side_name, planted_set in (("foot_plant_l", set(left_planted)), ("foot_plant_r", set(right_planted))):
        for f in range(n):
            if f in planted_set and (f == 0 or (f - 1) not in planted_set):
                time_ms = int(round((f / float(fps)) * 1000.0))
                markers.append(BclipMarker(time_ms=time_ms, kind=2, name=side_name))
    markers.sort(key=lambda m: (m.time_ms, m.name))

    return {
        "left_lock_ratio": round(len(left_planted) / max(1, n), 3),
        "right_lock_ratio": round(len(right_planted) / max(1, n), 3),
        "left_planted_frames": left_planted,
        "right_planted_frames": right_planted,
        "foot_contact_markers": markers,
    }


def build_quick_pack_scene_data(
    clip: BclipData,
    pack_id: str,
    pack_name: str,
    scene_id: str,
    display_name: str,
    bones: Iterable[str],
    role_slot: str = "initiator",
    auto_loop: bool = True,
    auto_foot_markers: bool = True,
) -> Tuple[SceneExportData, Dict[str, Any]]:
    """Build a complete, lint-clean drop-in `SceneExportData` from a single converted `.bclip`
    with automatic loop continuity detection and foot-contact marker generation.
    """
    is_looping, max_rot_deg, max_pos_m = detect_bclip_loop_continuity(clip)
    if auto_loop:
        clip.looping = is_looping

    foot_info = detect_bclip_foot_contacts_pure(clip)
    if auto_foot_markers and foot_info["foot_contact_markers"]:
        existing_keys = {(m.time_ms, m.name) for m in clip.markers}
        for mk in foot_info["foot_contact_markers"]:
            if (mk.time_ms, mk.name) not in existing_keys and len(clip.markers) < 512:
                clip.markers.append(mk)
                existing_keys.add((mk.time_ms, mk.name))
        clip.markers.sort(key=lambda m: (m.time_ms, m.name))

    clean_pack_id = _sanitize_body_id(pack_id)
    clean_scene_id = re.sub(r"[^a-z0-9_]+", "_", str(scene_id or "quick_clip").lower()).strip("_") or "quick_clip"
    clean_node_id = re.sub(r"[^a-z0-9_]+", "_", str(clip.clip_name or clean_scene_id).lower()).strip("_") or "main_clip"
    duration_sec = max(0.05, clip.duration_ms / 1000.0)
    bclip_rel = f"clips/{clean_node_id}_{role_slot}.bclip"

    # Compute root-motion summary metrics from per-frame deltas.
    rm_metrics = RootMotionMetrics(bone="SKEL_ROOT")
    if clip.root_motion:
        dx = sum(s[0] for s in clip.root_motion)
        dy = sum(s[1] for s in clip.root_motion)
        dz = sum(s[2] for s in clip.root_motion)
        dyaw = sum(s[3] for s in clip.root_motion)
        dt = 1.0 / max(1.0, float(clip.fps))
        total_h = sum(math.hypot(s[0], s[1]) for s in clip.root_motion)
        peak_s = max((math.hypot(s[0], s[1]) / dt for s in clip.root_motion), default=0.0)
        rm_metrics = RootMotionMetrics(
            bone="SKEL_ROOT",
            displacement_m=[dx, dy, dz],
            horizontal_distance_m=total_h,
            avg_speed_mps=total_h / duration_sec,
            peak_speed_mps=peak_s,
            yaw_delta_deg=dyaw,
        )

    scene_data = SceneExportData(
        pack_id=clean_pack_id,
        pack_name=str(pack_name or clean_scene_id).strip() or clean_scene_id,
        pack_version="0.1.0",
        scene_id=clean_scene_id,
        display_name=str(display_name or clean_scene_id).strip() or clean_scene_id,
        fps=clip.fps,
        unit_scale=1.0,
        roles=[
            RoleData(
                slot=role_slot,
                anim_dict=f"backlot@quickpack@{clean_scene_id}",
                bones=list(bones) if bones else list(RAGE9_BIPED_V1_BONE_IDS.keys()),
                bclip_path=bclip_rel,
            )
        ],
        nodes=[
            NodeData(
                id=clean_node_id,
                start_frame=1,
                end_frame=max(1, clip.frame_count),
                duration_sec=duration_sec,
                looping=clip.looping,
                root_motion={role_slot: rm_metrics},
                bclips={role_slot: clip},
            )
        ],
    )
    meta = {
        "looping": clip.looping,
        "loop_max_rot_deg": max_rot_deg,
        "loop_max_pos_m": max_pos_m,
        "left_lock_ratio": foot_info["left_lock_ratio"],
        "right_lock_ratio": foot_info["right_lock_ratio"],
        "foot_markers_added": len(foot_info["foot_contact_markers"]),
        "bclip_rel_path": bclip_rel,
    }
    return scene_data, meta


def quick_pack_from_bvh_file(
    bvh_path: Path,
    out_dir: Path,
    pack_id: Optional[str] = None,
    clip_name: Optional[str] = None,
    up_axis: str = "auto",
    unit_scale: Optional[float] = None,
) -> Dict[str, Any]:
    """Pure-Python 1-click drop-in Quick-Pack from any Mixamo/Rokoko/Cascadeur `.bvh` file."""
    bvh_text = bvh_path.read_text(encoding="utf-8")
    resolved_id = (
        re.sub(r"[^a-zA-Z0-9_]+", "_", str(clip_name or bvh_path.stem)).strip("_").lower()
        or "quick_clip"
    )
    clip = _bvh_to_bclip_data(bvh_text, resolved_id, up_axis=up_axis, unit_scale=unit_scale)
    slug = re.sub(r"[^a-z0-9-]+", "-", resolved_id).strip("-") or "clip"
    resolved_pack_id = pack_id or f"quickpack.{slug}"
    scene_data, meta = build_quick_pack_scene_data(
        clip=clip,
        pack_id=resolved_pack_id,
        pack_name=f"Quick Pack ({resolved_id})",
        scene_id=resolved_id,
        display_name=resolved_id.replace("_", " ").title(),
        bones=list(RAGE9_BIPED_V1_BONE_IDS.keys()),
    )
    manifest_path, report_path = write_export_bundle(scene_data, out_dir)
    bclip_path = out_dir / meta["bclip_rel_path"]
    bclip_info = verify_bclip_bytes(bclip_path.read_bytes())
    return {
        "manifest_path": manifest_path,
        "report_path": report_path,
        "bclip_path": bclip_path,
        "bclip_info": bclip_info,
        **meta,
    }


def run_preflight_checks_pure(scene_info: Dict[str, Any]) -> Dict[str, Any]:
    """Run actionable pre-export preflight checks without requiring `bpy`.

    `scene_info` schema:
      - `unit_scale`: float (meters per Blender unit, expected 1.0)
      - `fps`: int (expected 24, 30, or 60)
      - `armatures`: List[{`name`, `role`, `scale`: (sx, sy, sz), `rotation_deg`: (rx, ry, rz),
                           `bones`: List[str], `foot_min_z`: Optional[float]}]
      - `sockets`: List[{`name`, `parent_bone`, `kind`, `rotation_deg`, `entry_radius_m`,
                         `min_depth_m`, `max_depth_m`, `sdf_path`}]
      - `bsdf_files`: Optional[Dict[str, bytes]] (path -> raw `.bsdf` bytes for headless checks)
      - `base_dir`: Optional[str|Path] (resolve on-disk `sdf_path` files when `bsdf_files` not supplied)
    """
    issues: List[Dict[str, str]] = []

    def _add(code: str, severity: str, target: str, message: str, hint: str) -> None:
        issues.append(
            {
                "code": code,
                "severity": severity,
                "target": target,
                "message": message,
                "hint": hint,
            }
        )

    unit_scale = float(scene_info.get("unit_scale", 1.0))
    if not math.isfinite(unit_scale) or abs(unit_scale - 1.0) > 1e-4:
        _add(
            "PF001",
            "error",
            "scene.unit_settings",
            f"Scene unit scale is {unit_scale:.4f}m (expected 1.0m)",
            "Set Scene Properties -> Units -> Unit Scale to 1.0 (Metric / Meters).",
        )

    fps = int(scene_info.get("fps", 30))
    if fps not in (24, 30, 60):
        _add(
            "PF002",
            "warning",
            "scene.render.fps",
            f"Non-standard render FPS ({fps}); recommended 30 or 60 FPS",
            "Set Output Properties -> Frame Rate to 30 or 60 fps for crisp `.bclip` timing.",
        )

    armatures = list(scene_info.get("armatures", []))
    if not armatures:
        _add(
            "PF003",
            "error",
            "scene.armatures",
            "No armature tagged with `backlot_role` found in scene",
            "Select your character armature and click 'Setup Actor Role' (or Quick-Pack).",
        )

    all_arm_canonical_bones: Set[str] = set()
    for arm in armatures:
        arm_name = str(arm.get("name", "Armature"))
        role = str(arm.get("role", "initiator"))
        scale = tuple(float(v) for v in arm.get("scale", (1.0, 1.0, 1.0)))
        rot_deg = tuple(float(v) for v in arm.get("rotation_deg", (0.0, 0.0, 0.0)))
        bones = list(arm.get("bones", []))

        if any(s <= 0.0 for s in scale):
            _add(
                "PF010",
                "error",
                f"armature:{arm_name}",
                f"Armature `{arm_name}` has negative or zero scale {scale}",
                "Press Ctrl+A -> Apply Scale and flip inverted bone rolls before exporting.",
            )
        elif any(abs(s - 1.0) > 1e-3 for s in scale):
            _add(
                "PF011",
                "warning",
                f"armature:{arm_name}",
                f"Armature `{arm_name}` has unapplied scale ({scale[0]:.3f}, {scale[1]:.3f}, {scale[2]:.3f})",
                "Exporter folds scale automatically, or run Ctrl+A -> Apply Scale (cleanest for viewport & sockets).",
            )

        if abs(rot_deg[0]) > 1.0 or abs(rot_deg[1]) > 1.0:
            _add(
                "PF012",
                "warning",
                f"armature:{arm_name}",
                f"Armature `{arm_name}` has non-zero X/Y rotation ({rot_deg[0]:.1f}°, {rot_deg[1]:.1f}°)",
                "Apply Rotation (Ctrl+A) or keep Z-up (-Y forward); Mixamo +90°X is folded automatically on export.",
            )

        mapped_set = _canonical_bone_set(bones)
        all_arm_canonical_bones.update(mapped_set)
        missing = _missing_required_biped_bones(bones)
        if missing:
            _add(
                "PF013",
                "error",
                f"armature:{arm_name}",
                f"Missing required rage9_biped_v1 bone(s): {', '.join(missing[:6])}",
                "Rename bones to `SKEL_*` (or Mixamo/BVH standard names) so IK and `.bclip` tracks bind cleanly.",
            )

        raw_mapped = {_remap_bone_name(b, bones) for b in bones}
        if "SKEL_ROOT" not in raw_mapped and "SKEL_Pelvis" in raw_mapped:
            _add(
                "PF014",
                "warning",
                f"armature:{arm_name}",
                f"Armature `{arm_name}` omits `SKEL_ROOT` (only Pelvis/Hips found)",
                "Exporter synthesizes identity root motion; add `SKEL_ROOT` at ground origin for explicit locomotion.",
            )

        foot_z = arm.get("foot_min_z")
        if foot_z is not None and math.isfinite(float(foot_z)):
            fz = float(foot_z)
            if fz > 0.08:
                _add(
                    "PF015",
                    "warning",
                    f"armature:{arm_name}",
                    f"Role `{role}` feet sit {fz * 1000.0:.0f} mm above floor (Z=0)",
                    "Lower character so foot soles rest at Z = 0.0 m so Level-0 auto `foot_lock` engages cleanly.",
                )
            elif fz < -0.04:
                _add(
                    "PF016",
                    "error",
                    f"armature:{arm_name}",
                    f"Role `{role}` feet sink {abs(fz) * 1000.0:.0f} mm below floor (Z=0)",
                    "Raise character root so feet are >= 0.0 m (ground plane) to prevent foot penetration.",
                )

    bsdf_files = scene_info.get("bsdf_files") or {}
    base_dir = Path(scene_info["base_dir"]) if scene_info.get("base_dir") else None

    for sock in scene_info.get("sockets", []):
        sname = str(sock.get("name", "socket"))
        pbone = str(sock.get("parent_bone", "")).strip()
        kind = str(sock.get("kind", "point")).strip().lower()
        if not pbone:
            _add(
                "PF020",
                "error",
                f"socket:{sname}",
                f"Socket `{sname}` has no parent bone assigned",
                "Parent `SOCKET_*` Empty to a bone or set custom property `backlot_parent_bone`.",
            )
        elif all_arm_canonical_bones and _remap_bone_name(pbone) not in all_arm_canonical_bones:
            _add(
                "PF021",
                "error",
                f"socket:{sname}",
                f"Socket `{sname}` parent bone `{pbone}` not found on any role armature",
                "Parent socket to a valid `SKEL_*` bone (e.g., `SKEL_Pelvis`, `SKEL_Spine3`, `SKEL_Head`).",
            )

        srot = sock.get("rotation_deg", (0.0, 0.0, 0.0))
        if any(not math.isfinite(float(v)) for v in srot):
            _add(
                "PF022",
                "error",
                f"socket:{sname}",
                f"Socket `{sname}` has non-finite rotation {srot}",
                "Reset socket Empty rotation (Alt+R) and orient +Y inward along contact normal.",
            )

        if kind == "corridor":
            er = sock.get("entry_radius_m")
            min_d = sock.get("min_depth_m")
            max_d = sock.get("max_depth_m")
            if er is not None and float(er) <= 0.0:
                _add(
                    "PF023",
                    "error",
                    f"socket:{sname}",
                    f"Corridor socket `{sname}` has entry_radius_m={er} <= 0",
                    "Set `entry_radius_m` to a positive radius in meters (e.g., 0.035).",
                )
            if min_d is not None and max_d is not None and float(max_d) <= float(min_d):
                _add(
                    "PF024",
                    "error",
                    f"socket:{sname}",
                    f"Corridor socket `{sname}` has max_depth_m ({max_d}) <= min_depth_m ({min_d})",
                    "Ensure `max_depth_m > min_depth_m` (e.g., 0.0 .. 0.18 m).",
                )

        sdf_path = sock.get("sdf_path")
        if sdf_path:
            sdf_key = str(sdf_path).strip()
            raw_bsdf: Optional[bytes] = bsdf_files.get(sdf_key)
            if raw_bsdf is None and base_dir is not None:
                cand = base_dir / sdf_key
                if cand.is_file():
                    raw_bsdf = cand.read_bytes()
            if raw_bsdf is None:
                _add(
                    "PF030",
                    "error",
                    f"socket:{sname}",
                    f"Referenced `.bsdf` file `{sdf_key}` not found",
                    "Run 'Bake Local SDF' or place the `.bsdf` file inside the pack's `sdfs/` folder.",
                )
            else:
                try:
                    verify_bsdf_bytes(raw_bsdf)
                except Exception as exc:
                    _add(
                        "PF031",
                        "error",
                        f"socket:{sname}",
                        f"Invalid `.bsdf` `{sdf_key}`: {exc}",
                        "Re-bake the socket SDF (`Bake Local SDF`) with dims 4..32 and voxel size 0.25..50 mm.",
                    )

    # Also validate any standalone `.bsdf` entries provided in `bsdf_files`.
    checked_sdfs = {str(s.get("sdf_path", "")).strip() for s in scene_info.get("sockets", []) if s.get("sdf_path")}
    for sdf_key, raw_bsdf in bsdf_files.items():
        if sdf_key in checked_sdfs:
            continue
        try:
            verify_bsdf_bytes(raw_bsdf)
        except Exception as exc:
            _add(
                "PF031",
                "error",
                f"bsdf:{sdf_key}",
                f"Invalid `.bsdf` `{sdf_key}`: {exc}",
                "Re-bake `.bsdf` using `Bake Local SDF` (dims 4..32, voxel_size_mm 0.25..50).",
            )

    # Automatic loop-seam discontinuity check for looping `.bclip` tracks.
    loop_seam_reports: List[Dict[str, Any]] = []
    for clip_entry in scene_info.get("clips") or []:
        if isinstance(clip_entry, BclipData):
            seam = check_bclip_loop_seam(clip_entry)
            loop_seam_reports.append(seam)
            if seam["checked"] and not seam["ok"]:
                _add(
                    "PF040",
                    "warning",
                    f"clip:{seam['clip_name']}",
                    f"Looping clip `{seam['clip_name']}` has loop-seam discontinuity "
                    f"(rot={seam['max_rot_delta_deg']:.2f} deg, pos={seam['max_pos_delta_m'] * 1000.0:.1f} mm, "
                    f"root_travel={seam['root_travel_m'] * 1000.0:.1f} mm)",
                    "Match frame 0 and final frame poses (or unmark `:loop` on the node marker) to prevent loop pops.",
                )

    # Automatic calibration parity validation (`< 1 mm` / `< 0.5 deg`) when `rig_calibration.json` is attached.
    calib_parity_report: Optional[Dict[str, Any]] = None
    calib = scene_info.get("calibration")
    calib_export_data = scene_info.get("calibration_export_data")
    if isinstance(calib, dict) and calib_export_data is not None:
        try:
            calib_parity_report = validate_export_against_calibration(calib_export_data, calib)
            if not calib_parity_report["ok"]:
                summary = "; ".join(calib_parity_report["errors"][:3])
                _add(
                    "PF041",
                    "error",
                    "calibration:parity",
                    f"Calibration parity exceeded tolerance (< 1 mm / < 0.5 deg): "
                    f"max_pos={calib_parity_report['max_pos_err_mm']:.2f} mm, "
                    f"max_rot={calib_parity_report['max_rot_err_deg']:.2f} deg ({summary})",
                    "Rebuild rig from live `rig_calibration.json` (Pull Live Calibration) and avoid editing deform bone rest matrices.",
                )
        except Exception as exc:
            _add(
                "PF041",
                "error",
                "calibration:parity",
                f"Calibration parity check failed: {exc}",
                "Verify `rig_calibration.json` schema_version=1 and matching bone hierarchy.",
            )

    error_count = sum(1 for i in issues if i["severity"] == "error")
    warning_count = sum(1 for i in issues if i["severity"] == "warning")
    return {
        "ok": error_count == 0,
        "error_count": error_count,
        "warning_count": warning_count,
        "issues": issues,
        "loop_seam_reports": loop_seam_reports,
        "calibration_parity": calib_parity_report,
    }


def _parse_kv_params(raw: str) -> Dict[str, Any]:
    out: Dict[str, Any] = {}
    for pair in raw.split(","):
        pair = pair.strip()
        if "=" not in pair:
            continue
        k, v = pair.split("=", 1)
        k, v = k.strip(), v.strip()
        if v.lower() in ("true", "false"):
            out[k] = v.lower() == "true"
        elif re.fullmatch(r"-?\d+", v):
            out[k] = int(v)
        elif re.fullmatch(r"-?\d+\.\d+", v):
            out[k] = float(v)
        else:
            out[k] = v
    return out


def _parse_csv_list(raw: Any, default: List[str]) -> List[str]:
    if raw is None:
        return list(default)
    if isinstance(raw, str):
        items = [part.strip() for part in raw.split(",") if part.strip()]
        return items if items else list(default)
    if isinstance(raw, (list, tuple)):
        items = [str(part).strip() for part in raw if str(part).strip()]
        return items if items else list(default)
    return list(default)


def _sanitize_role_slot(role: str) -> str:
    cleaned = re.sub(r"[^a-z0-9_]+", "_", str(role).strip().lower()).strip("_")
    if not cleaned:
        raise ValueError("Role slot must not be empty")
    return cleaned


def build_node_marker_name(node_id: str, posture_in: str, posture_out: str, looping: bool) -> str:
    """Build a canonical Backlot node timeline marker name (`node:<id>:<in>-><out>[:loop]`)."""
    clean_id = re.sub(r"[^a-zA-Z0-9_-]+", "_", str(node_id).strip()).strip("_")
    if not clean_id:
        raise ValueError("node_id must not be empty")
    p_in = str(posture_in).strip().lower()
    p_out = str(posture_out).strip().lower()
    if p_in not in VALID_POSTURES:
        raise ValueError(f"Invalid posture_in '{posture_in}'; expected one of {sorted(VALID_POSTURES)}")
    if p_out not in VALID_POSTURES:
        raise ValueError(f"Invalid posture_out '{posture_out}'; expected one of {sorted(VALID_POSTURES)}")
    suffix = ":loop" if looping else ""
    return f"node:{clean_id}:{p_in}->{p_out}{suffix}"


def build_window_marker_names(kind: str, role: str, input_action: str = "") -> Tuple[str, str]:
    """Build matching `(start, end)` Backlot action window marker names."""
    clean_kind = str(kind).strip().lower()
    if clean_kind not in VALID_WINDOWS:
        raise ValueError(f"Invalid window kind '{kind}'; expected one of {sorted(VALID_WINDOWS)}")
    clean_role = _sanitize_role_slot(role)
    clean_action = re.sub(r"[:\s]+", "_", str(input_action).strip()).strip("_")
    start_name = (
        f"win:{clean_kind}:{clean_role}:start:{clean_action}"
        if clean_action
        else f"win:{clean_kind}:{clean_role}:start"
    )
    end_name = f"win:{clean_kind}:{clean_role}:end"
    return start_name, end_name


def build_keyframe_marker_name(
    kind: str,
    role: str,
    params_csv: str = "",
    garment_slot: Optional[str] = None,
    garment_state: Optional[str] = None,
) -> str:
    """Build a canonical Backlot event keyframe marker name (`kf:<kind>:<role>:<...>`)."""
    clean_kind = str(kind).strip().lower()
    if clean_kind not in VALID_KEYFRAMES:
        raise ValueError(f"Invalid keyframe kind '{kind}'; expected one of {sorted(VALID_KEYFRAMES)}")
    clean_role = _sanitize_role_slot(role)
    if clean_kind == "garment_state":
        clean_slot = str(garment_slot or "").strip().lower()
        clean_state = str(garment_state or "").strip().lower()
        if clean_slot not in VALID_GARMENT_SLOTS:
            raise ValueError(
                f"Invalid garment_slot '{garment_slot}'; expected one of {sorted(VALID_GARMENT_SLOTS)}"
            )
        if clean_state not in VALID_GARMENT_STATES:
            raise ValueError(
                f"Invalid garment_state '{garment_state}'; expected one of {sorted(VALID_GARMENT_STATES)}"
            )
        return f"kf:garment_state:{clean_role}:{clean_slot}:{clean_state}"
    clean_params = str(params_csv).strip()
    return f"kf:{clean_kind}:{clean_role}:{clean_params}"


def parse_keyframe_marker(raw: str, time_sec: float = 0.0) -> Optional[KeyframeData]:
    """Parse `kf:<kind>:<role>:<k=v,...>` or `kf:garment_state:<role>:<slot>:<state>`."""
    text = str(raw).strip()
    if not text.startswith("kf:"):
        return None
    parts = text.split(":", 3)
    if len(parts) != 4:
        return None
    _, kind_raw, role_raw, tail = parts
    kind = kind_raw.strip().lower()
    role = role_raw.strip()
    if kind not in VALID_KEYFRAMES or not role:
        return None
    if kind == "garment_state":
        tail_parts = tail.split(":")
        if len(tail_parts) != 2:
            return None
        slot = tail_parts[0].strip().lower()
        state = tail_parts[1].strip().lower()
        if slot not in VALID_GARMENT_SLOTS or state not in VALID_GARMENT_STATES:
            return None
        return KeyframeData(
            time_sec=time_sec,
            kind=kind,
            role=role,
            garment_slot=slot,
            garment_state=state,
        )
    return KeyframeData(
        time_sec=time_sec,
        kind=kind,
        role=role,
        params=_parse_kv_params(tail),
    )


def build_ik_pin_name(source_role: str, limb: str, target_role: str, target_bone: str) -> str:
    """Build a canonical `IKPIN_<src>_<limb>_to_<dst>_<bone>` Empty object name."""
    src = _sanitize_role_slot(source_role)
    clean_limb = str(limb).strip().lower()
    if clean_limb not in VALID_LIMBS:
        raise ValueError(f"Invalid limb '{limb}'; expected one of {sorted(VALID_LIMBS)}")
    dst = _sanitize_role_slot(target_role)
    bone = str(target_bone).strip()
    if not bone or any(ch.isspace() for ch in bone):
        raise ValueError(f"Invalid target_bone '{target_bone}'")
    return f"IKPIN_{src}_{clean_limb}_to_{dst}_{bone}"


def _sanitize_socket_name(socket_name: str) -> str:
    raw = str(socket_name).strip()
    if raw.startswith("SOCKET_"):
        raw = raw[len("SOCKET_") :]
    cleaned = re.sub(r"[^a-z0-9_]+", "_", raw.lower()).strip("_")
    if not cleaned:
        raise ValueError("Socket name must not be empty")
    return cleaned


def build_socket_empty_name(socket_name: str) -> str:
    """Build a canonical `SOCKET_<socket_name>` Empty object name."""
    return f"SOCKET_{_sanitize_socket_name(socket_name)}"


def parse_socket_empty_name(obj_name: str) -> Optional[str]:
    """Parse a `SOCKET_<socket_name>` Empty object name into its canonical socket name."""
    text = str(obj_name).strip()
    if not text.startswith("SOCKET_"):
        return None
    suffix = text[len("SOCKET_") :]
    if not suffix or not re.fullmatch(r"[A-Za-z0-9_]+", suffix):
        return None
    return suffix.lower()


def _validate_anchor_bone_or_socket(raw: str, label: str = "bone/socket") -> str:
    text = str(raw).strip()
    if not text or any(ch.isspace() for ch in text) or "," in text or "->" in text:
        raise ValueError(f"Invalid {label} '{raw}'")
    colon_count = text.count(":")
    if colon_count > 1:
        raise ValueError(f"Invalid {label} '{raw}'; at most one ':' namespace separator is allowed")
    if colon_count == 1:
        ns, sock = text.split(":", 1)
        if not ns or not sock:
            raise ValueError(f"Invalid namespaced socket '{raw}'")
    return text


def _parse_offset_csv(raw: str) -> Optional[List[float]]:
    coords = [c.strip() for c in raw.split(",")]
    if len(coords) != 3:
        return None
    try:
        parsed = [float(c) for c in coords]
    except ValueError:
        return None
    if not all(math.isfinite(v) for v in parsed):
        return None
    return parsed


def build_contact_anchor_marker_name(
    kind: str,
    source_role: str,
    target_role: str,
    offset_local: Optional[Tuple[float, float, float]] = None,
    source_bone: Optional[str] = None,
    target_bone: Optional[str] = None,
) -> str:
    """Build a canonical contact-anchor marker name.

    Supports preset anchors (`anchor:<kind>:<src>-><dst>[:ox,oy,oz]`) and generic
    `bone_to_bone` anchors (`anchor:bone_to_bone:<src>:<src_bone>-><dst>:<dst_bone>[:ox,oy,oz]`),
    where `<src_bone>` / `<dst_bone>` may be any bone name or local/namespaced socket name.
    """
    clean_kind = str(kind).strip().lower()
    if clean_kind not in VALID_CONTACT_ANCHORS:
        raise ValueError(
            f"Invalid contact_anchor kind '{kind}'; expected one of {sorted(VALID_CONTACT_ANCHORS)}"
        )
    src = _sanitize_role_slot(source_role)
    dst = _sanitize_role_slot(target_role)
    if clean_kind in ("bone_to_bone", "corridor_align"):
        if source_bone is None or target_bone is None:
            raise ValueError(f"{clean_kind} contact anchor requires both source_bone and target_bone")
        clean_src_bone = _validate_anchor_bone_or_socket(source_bone, "source_bone")
        clean_dst_bone = _validate_anchor_bone_or_socket(target_bone, "target_bone")
        base = f"anchor:{clean_kind}:{src}:{clean_src_bone}->{dst}:{clean_dst_bone}"
    else:
        base = f"anchor:{clean_kind}:{src}->{dst}"
    if offset_local is not None:
        if len(offset_local) != 3 or not all(math.isfinite(float(v)) for v in offset_local):
            raise ValueError("offset_local must be 3 finite floats")
        ox, oy, oz = (float(v) for v in offset_local)
        return f"{base}:{ox:.4f},{oy:.4f},{oz:.4f}"
    return base


def parse_contact_anchor_marker(raw: str, default_source_role: Optional[str] = None) -> Optional[ContactAnchorData]:
    """Parse preset (`anchor:<kind>:<src>-><dst>[:ox,oy,oz]`) or generic
    `bone_to_bone` (`anchor:bone_to_bone:<src>:<src_bone>-><dst>:<dst_bone>[:ox,oy,oz]`)
    markers (including namespaced sockets such as `my_framework:mouth_center`) into ContactAnchorData.
    """
    text = str(raw).strip()
    if not text:
        return None
    if text.startswith("anchor:"):
        text = text[len("anchor:") :]
    kind_raw, sep, rest = text.partition(":")
    if not sep:
        return None
    kind = kind_raw.strip().lower()
    if kind not in VALID_CONTACT_ANCHORS:
        return None

    if kind in ("bone_to_bone", "corridor_align"):
        if "->" not in rest:
            return None
        lhs, rhs = rest.split("->", 1)
        lhs = lhs.strip()
        rhs = rhs.strip()
        if ":" in lhs:
            src_raw, src_bone_raw = lhs.split(":", 1)
        elif default_source_role is not None:
            src_raw, src_bone_raw = default_source_role, lhs
        else:
            return None

        if ":" not in rhs:
            return None
        dst_raw, dst_tail = rhs.split(":", 1)

        offset = [0.0, 0.0, 0.0]
        dst_bone_raw = dst_tail
        if ":" in dst_tail:
            maybe_bone, maybe_offset = dst_tail.rsplit(":", 1)
            if "," in maybe_offset:
                parsed_offset = _parse_offset_csv(maybe_offset)
                if parsed_offset is None:
                    return None
                offset = parsed_offset
                dst_bone_raw = maybe_bone

        try:
            src = _sanitize_role_slot(src_raw)
            dst = _sanitize_role_slot(dst_raw)
            src_bone = _validate_anchor_bone_or_socket(src_bone_raw, "source_bone")
            dst_bone = _validate_anchor_bone_or_socket(dst_bone_raw, "target_bone")
        except ValueError:
            return None

        return ContactAnchorData(
            source_role=src,
            target_role=dst,
            kind=kind,
            offset_local=offset,
            source_bone=src_bone,
            target_bone=dst_bone,
        )

    parts = rest.split(":")
    if not parts:
        return None
    roles_part = parts[0].strip()
    if "->" in roles_part:
        src_raw, dst_raw = roles_part.split("->", 1)
    elif default_source_role is not None:
        src_raw, dst_raw = default_source_role, roles_part
    else:
        return None

    try:
        src = _sanitize_role_slot(src_raw)
        dst = _sanitize_role_slot(dst_raw)
    except ValueError:
        return None

    offset = [0.0, 0.0, 0.0]
    if len(parts) >= 2 and parts[1].strip():
        parsed_offset = _parse_offset_csv(parts[1])
        if parsed_offset is None:
            return None
        offset = parsed_offset

    return ContactAnchorData(source_role=src, target_role=dst, kind=kind, offset_local=offset)


def _normalize_role_bone_positions(
    role_bone_positions_by_frame: Any,
) -> Dict[str, Dict[str, List[Tuple[float, float, float]]]]:
    """Normalize per-frame role/bone position samples into `{role: {bone: [(x,y,z), ...]}}`."""
    normalized: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {}
    if isinstance(role_bone_positions_by_frame, (list, tuple)):
        for frame_entry in role_bone_positions_by_frame:
            if not isinstance(frame_entry, dict):
                continue
            for role, bones in frame_entry.items():
                if not isinstance(bones, dict):
                    continue
                role_map = normalized.setdefault(str(role), {})
                for bone, pos in bones.items():
                    if isinstance(pos, (list, tuple)) and len(pos) == 3:
                        role_map.setdefault(str(bone), []).append((float(pos[0]), float(pos[1]), float(pos[2])))
        return normalized

    if isinstance(role_bone_positions_by_frame, dict):
        for role, val in role_bone_positions_by_frame.items():
            role_key = str(role)
            if isinstance(val, dict):
                role_map: Dict[str, List[Tuple[float, float, float]]] = {}
                for bone, samples in val.items():
                    if isinstance(samples, (list, tuple)):
                        if len(samples) == 3 and all(isinstance(c, (int, float)) for c in samples):
                            role_map[str(bone)] = [(float(samples[0]), float(samples[1]), float(samples[2]))]
                        else:
                            pts = [
                                (float(p[0]), float(p[1]), float(p[2]))
                                for p in samples
                                if isinstance(p, (list, tuple)) and len(p) == 3
                            ]
                            if pts:
                                role_map[str(bone)] = pts
                normalized[role_key] = role_map
            elif isinstance(val, (list, tuple)):
                role_map = {}
                for frame_bones in val:
                    if not isinstance(frame_bones, dict):
                        continue
                    for bone, pos in frame_bones.items():
                        if isinstance(pos, (list, tuple)) and len(pos) == 3:
                            role_map.setdefault(str(bone), []).append((float(pos[0]), float(pos[1]), float(pos[2])))
                normalized[role_key] = role_map
    return normalized


def detect_closest_contact_anchor_bones(
    role_bone_positions_by_frame: Any,
    threshold_m: float = 0.22,
) -> Optional[ContactAnchorData]:
    """Scan non-limb anchor bones (`SKEL_Head`, `SKEL_Spine3`, `SKEL_Spine1`, `SKEL_Pelvis`)
    between two roles and suggest a `bone_to_bone` ContactAnchorData when a pair stays within
    `threshold_m` across all sampled frames of a node.
    """
    if not math.isfinite(float(threshold_m)) or float(threshold_m) <= 0.0:
        return None
    by_role = _normalize_role_bone_positions(role_bone_positions_by_frame)
    role_names = list(by_role.keys())
    if len(role_names) < 2:
        return None

    best_score: Optional[Tuple[float, float]] = None
    best_match: Optional[Tuple[str, str, str, str]] = None

    for i in range(len(role_names)):
        for j in range(i + 1, len(role_names)):
            src_role = role_names[i]
            dst_role = role_names[j]
            src_bones = by_role[src_role]
            dst_bones = by_role[dst_role]
            for src_bone in CONTACT_ANCHOR_CANDIDATE_BONES:
                pts_a = src_bones.get(src_bone)
                if not pts_a:
                    continue
                for dst_bone in CONTACT_ANCHOR_CANDIDATE_BONES:
                    pts_b = dst_bones.get(dst_bone)
                    if not pts_b:
                        continue
                    n = min(len(pts_a), len(pts_b))
                    if n == 0:
                        continue
                    max_dist = 0.0
                    total_dist = 0.0
                    valid = True
                    for k in range(n):
                        ax, ay, az = pts_a[k]
                        bx, by, bz = pts_b[k]
                        d = math.sqrt((ax - bx) ** 2 + (ay - by) ** 2 + (az - bz) ** 2)
                        if not math.isfinite(d) or d > threshold_m:
                            valid = False
                            break
                        if d > max_dist:
                            max_dist = d
                        total_dist += d
                    if not valid:
                        continue
                    mean_dist = total_dist / float(n)
                    score = (mean_dist, max_dist)
                    if best_score is None or score < best_score:
                        best_score = score
                        best_match = (src_role, src_bone, dst_role, dst_bone)

    if best_match is None:
        return None
    src_role, src_bone, dst_role, dst_bone = best_match
    return ContactAnchorData(
        source_role=src_role,
        target_role=dst_role,
        kind="bone_to_bone",
        offset_local=[0.0, 0.0, 0.0],
        source_bone=src_bone,
        target_bone=dst_bone,
    )


def load_studio_nudges_json(path: Path) -> List[Dict[str, Any]]:
    """Read & validate `.backlot_studio_nudges.json` written by `AlignmentNudgeStore::save_atomic`."""
    nudge_path = Path(path)
    if not nudge_path.exists():
        return []
    if not nudge_path.is_file():
        raise ValueError(f"Nudge store path is not a file: {nudge_path}")
    size = nudge_path.stat().st_size
    if size > MAX_NUDGE_BYTES:
        raise ValueError(f"Nudge store exceeds maximum size of {MAX_NUDGE_BYTES} bytes ({size})")

    try:
        raw_obj = json.loads(nudge_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as exc:
        raise ValueError(f"Invalid JSON in {nudge_path}: {exc}") from exc

    if not isinstance(raw_obj, dict):
        raise ValueError("Nudge store root must be a JSON object")

    version = raw_obj.get("version")
    if isinstance(version, bool) or version != 1:
        raise ValueError(f"Unsupported nudge store version: {version!r} (expected 1)")

    entries = raw_obj.get("entries")
    if not isinstance(entries, list):
        raise ValueError("Nudge store 'entries' must be a JSON list")

    def _require_u64(container: Dict[str, Any], key: str, idx: int) -> int:
        val = container.get(key)
        if isinstance(val, bool) or not isinstance(val, int) or val < 0:
            raise ValueError(f"Nudge entry {idx} key '{key}' must be a non-negative integer")
        return int(val)

    def _read_finite_float(container: Dict[str, Any], key: str, lo: float, hi: float, idx: int) -> float:
        val = container.get(key, 0.0)
        if isinstance(val, bool) or not isinstance(val, (int, float)):
            raise ValueError(f"Nudge entry {idx} value '{key}' must be numeric")
        fval = float(val)
        if not math.isfinite(fval):
            return 0.0
        return _clamp(fval, lo, hi)

    parsed: List[Dict[str, Any]] = []
    for idx, item in enumerate(entries):
        if not isinstance(item, (list, tuple)) or len(item) != 2:
            raise ValueError(f"Nudge entry {idx} must be a [key, nudge] pair")
        key_obj, nudge_obj = item
        if not isinstance(key_obj, dict) or not isinstance(nudge_obj, dict):
            raise ValueError(f"Nudge entry {idx} key and nudge must be JSON objects")

        scene_hash = _require_u64(key_obj, "scene_hash", idx)
        skel_a = _require_u64(key_obj, "skel_a", idx)
        skel_b = _require_u64(key_obj, "skel_b", idx)

        dx_m = _read_finite_float(nudge_obj, "dx_m", -0.35, 0.35, idx)
        dy_m = _read_finite_float(nudge_obj, "dy_m", -0.35, 0.35, idx)
        dz_m = _read_finite_float(nudge_obj, "dz_m", -0.35, 0.35, idx)
        yaw_rad = _read_finite_float(nudge_obj, "yaw_rad", -math.pi, math.pi, idx)

        parsed.append(
            {
                "scene_hash": scene_hash,
                "skel_a": skel_a,
                "skel_b": skel_b,
                "dx_m": dx_m,
                "dy_m": dy_m,
                "dz_m": dz_m,
                "yaw_rad": yaw_rad,
                "yaw_deg": round(math.degrees(yaw_rad), 2),
            }
        )
    return parsed


def discover_backlot_cli(explicit: Optional[str] = None) -> Optional[str]:
    """Locate `backlot-cli` via explicit path, env var, PATH, or repo-relative target dirs."""
    candidates: List[Path] = []
    if explicit:
        candidates.append(Path(explicit).expanduser())
    env_cli = os.environ.get("BACKLOT_CLI")
    if env_cli:
        candidates.append(Path(env_cli).expanduser())

    exe_name = "backlot-cli.exe" if sys.platform.startswith("win") else "backlot-cli"
    which_hit = shutil.which(exe_name) or shutil.which("backlot-cli")
    if which_hit:
        candidates.append(Path(which_hit))

    repo_root = Path(__file__).resolve().parents[2]
    candidates.extend([
        repo_root / "target" / "release" / exe_name,
        repo_root / "target" / "debug" / exe_name,
    ])

    for cand in candidates:
        if cand.is_file() and os.access(cand, os.X_OK):
            return str(cand)
    return None


def validate_scene_export(data: SceneExportData) -> List[str]:
    """Validate Blender rig & timing invariants before emitting manifest.toml."""
    errors: List[str] = []
    if abs(data.unit_scale - 1.0) > 1e-4:
        errors.append(f"Blender unit_scale must be 1.0 (meters), found {data.unit_scale}")
    if data.fps not in (24, 30, 60):
        errors.append(f"Unsupported FPS {data.fps}; expected 24, 30, or 60")
    if data.move_speed not in VALID_MOVE_SPEEDS:
        errors.append(f"Unsupported move_speed '{data.move_speed}'; expected one of {sorted(VALID_MOVE_SPEEDS)}")
    if not data.roles:
        errors.append("No armatures tagged with custom property `backlot_role`")
    if not data.nodes:
        errors.append("No timeline nodes defined (add `node:<id>:standing->standing` markers)")

    role_slots = {r.slot for r in data.roles}
    for role in data.roles:
        if role.bones:
            missing = _missing_required_biped_bones(role.bones)
            if missing:
                errors.append(
                    f"Role '{role.slot}' missing canonical rage9_biped_v1 bones: {', '.join(missing[:5])}"
                )
    seen_sockets: Set[str] = set()
    for sock in data.sockets:
        if not sock.name or not re.fullmatch(r"[a-z0-9_]+", sock.name):
            errors.append(f"Socket '{sock.name}' has invalid name (expected [a-z0-9_]+)")
        elif sock.name in seen_sockets:
            errors.append(f"Duplicate socket name '{sock.name}'")
        else:
            seen_sockets.add(sock.name)
        if not sock.parent_bone or any(ch.isspace() for ch in sock.parent_bone):
            errors.append(f"Socket '{sock.name}' has invalid parent_bone '{sock.parent_bone}'")
        if len(sock.offset_local) != 3 or not all(math.isfinite(float(v)) for v in sock.offset_local):
            errors.append(f"Socket '{sock.name}' offset_local must contain 3 finite floats")
        if len(sock.rotation_deg) != 3 or not all(math.isfinite(float(v)) for v in sock.rotation_deg):
            errors.append(f"Socket '{sock.name}' rotation_deg must contain 3 finite floats")
        if sock.proxy_part is not None and sock.proxy_part not in VALID_PROXY_PARTS:
            errors.append(
                f"Socket '{sock.name}' has invalid proxy_part '{sock.proxy_part}'; expected one of {sorted(VALID_PROXY_PARTS)}"
            )
        if sock.kind not in VALID_SOCKET_KINDS:
            errors.append(
                f"Socket '{sock.name}' has invalid kind '{sock.kind}'; expected one of {sorted(VALID_SOCKET_KINDS)}"
            )
        for fname in (
            "entry_radius_m",
            "min_depth_m",
            "max_depth_m",
            "max_bend_per_joint_deg",
            "compliance",
            "max_squish_mm",
        ):
            fval = getattr(sock, fname)
            if fval is not None and not math.isfinite(float(fval)):
                errors.append(f"Socket '{sock.name}' {fname} must be a finite float")
        if sock.curve_bend_deg is not None:
            if len(sock.curve_bend_deg) != 2 or not all(
                math.isfinite(float(v)) for v in sock.curve_bend_deg
            ):
                errors.append(f"Socket '{sock.name}' curve_bend_deg must contain 2 finite floats")
        if sock.entry_radius_m is not None and float(sock.entry_radius_m) <= 0.0:
            errors.append(f"Socket '{sock.name}' entry_radius_m must be > 0")
        if (
            sock.min_depth_m is not None
            and sock.max_depth_m is not None
            and float(sock.min_depth_m) > float(sock.max_depth_m)
        ):
            errors.append(f"Socket '{sock.name}' min_depth_m cannot exceed max_depth_m")
        if sock.chain_bones is not None:
            for b in sock.chain_bones:
                if not b or any(ch.isspace() for ch in b):
                    errors.append(f"Socket '{sock.name}' chain_bones contains invalid bone '{b}'")
        if sock.segment_radii_m is not None:
            if not all(math.isfinite(float(v)) and float(v) > 0.0 for v in sock.segment_radii_m):
                errors.append(f"Socket '{sock.name}' segment_radii_m values must be finite floats > 0")
        if sock.patch_radii_m is not None:
            if len(sock.patch_radii_m) != 3 or not all(
                math.isfinite(float(v)) and float(v) > 0.0 for v in sock.patch_radii_m
            ):
                errors.append(f"Socket '{sock.name}' patch_radii_m must contain 3 finite floats > 0")
        if sock.sdf_path is not None and not str(sock.sdf_path).strip():
            errors.append(f"Socket '{sock.name}' sdf_path cannot be empty")
        if sock.anchor_landmark is not None and not _LANDMARK_ID_RE.match(str(sock.anchor_landmark)):
            errors.append(
                f"Socket '{sock.name}' has invalid anchor_landmark '{sock.anchor_landmark}' "
                "(expected dotted lowercase id such as 'face.mouth_center')"
            )
        if sock.grasp_archetype is not None and sock.grasp_archetype not in VALID_GRASP_ARCHETYPES:
            errors.append(
                f"Socket '{sock.name}' has invalid grasp_archetype '{sock.grasp_archetype}'; "
                f"expected one of {sorted(VALID_GRASP_ARCHETYPES)}"
            )

    for node in data.nodes:
        if node.duration_sec <= 0.0:
            errors.append(f"Node '{node.id}' has non-positive duration {node.duration_sec}")
        if node.posture_in not in VALID_POSTURES or node.posture_out not in VALID_POSTURES:
            errors.append(
                f"Node '{node.id}' has invalid posture ({node.posture_in} -> {node.posture_out})"
            )
        if node.contact_anchor is not None:
            ca = node.contact_anchor
            if ca.kind not in VALID_CONTACT_ANCHORS:
                errors.append(
                    f"Node '{node.id}' has invalid contact_anchor kind '{ca.kind}'; expected one of {sorted(VALID_CONTACT_ANCHORS)}"
                )
            if ca.source_role not in role_slots:
                errors.append(
                    f"Node '{node.id}' contact_anchor references unknown source_role '{ca.source_role}'"
                )
            if ca.target_role not in role_slots:
                errors.append(
                    f"Node '{node.id}' contact_anchor references unknown target_role '{ca.target_role}'"
                )
            if ca.kind in ("bone_to_bone", "corridor_align"):
                if not ca.source_bone or not ca.target_bone:
                    errors.append(
                        f"Node '{node.id}' {ca.kind} contact_anchor requires source_bone and target_bone"
                    )
                else:
                    for lbl, bval in (("source_bone", ca.source_bone), ("target_bone", ca.target_bone)):
                        try:
                            _validate_anchor_bone_or_socket(bval, lbl)
                        except ValueError as exc:
                            errors.append(f"Node '{node.id}' contact_anchor: {exc}")
            if len(ca.offset_local) != 3 or not all(math.isfinite(float(v)) for v in ca.offset_local):
                errors.append(
                    f"Node '{node.id}' contact_anchor offset_local must contain 3 finite floats"
                )
        for win in node.windows:
            if win.kind not in VALID_WINDOWS:
                errors.append(f"Node '{node.id}' has invalid window kind '{win.kind}'")
            if win.role not in role_slots:
                errors.append(f"Node '{node.id}' window references unknown role '{win.role}'")
            if win.start_sec < 0.0 or win.start_sec >= win.end_sec or win.end_sec > node.duration_sec + 1e-4:
                errors.append(
                    f"Node '{node.id}' window [{win.start_sec:.3f}, {win.end_sec:.3f}] invalid for duration {node.duration_sec:.3f}"
                )
        for pin in node.ik_pins:
            prev_t = -1.0
            for t, w in pin.weight_curve:
                if t < prev_t - 1e-5 or t < -1e-5 or t > node.duration_sec + 1e-4 or not (0.0 <= w <= 1.0):
                    errors.append(
                        f"Node '{node.id}' IK pin '{pin.source_role}.{pin.limb}' has invalid weight_curve point [{t:.3f}, {w:.3f}]"
                    )
                    break
                prev_t = t
        for kf in node.keyframes:
            if kf.kind not in VALID_KEYFRAMES:
                errors.append(f"Node '{node.id}' has invalid keyframe kind '{kf.kind}'")
            if kf.role not in role_slots:
                errors.append(f"Node '{node.id}' keyframe references unknown role '{kf.role}'")
            if kf.time_sec < -1e-5 or kf.time_sec > node.duration_sec + 1e-4:
                errors.append(
                    f"Node '{node.id}' keyframe time_sec {kf.time_sec:.3f} invalid for duration {node.duration_sec:.3f}"
                )
            if kf.kind == "garment_state":
                if kf.garment_slot not in VALID_GARMENT_SLOTS:
                    errors.append(
                        f"Node '{node.id}' garment_state keyframe has invalid garment_slot '{kf.garment_slot}'; "
                        f"expected one of {sorted(VALID_GARMENT_SLOTS)}"
                    )
                if kf.garment_state not in VALID_GARMENT_STATES:
                    errors.append(
                        f"Node '{node.id}' garment_state keyframe has invalid garment_state '{kf.garment_state}'; "
                        f"expected one of {sorted(VALID_GARMENT_STATES)}"
                    )
    return errors


def render_manifest_toml(data: SceneExportData) -> str:
    """Serialize a validated SceneExportData into a schema-v1 Backlot manifest.toml."""
    lines: List[str] = [
        "schema_version = 1",
        "",
        "[pack]",
        f"id = {_toml_str(data.pack_id)}",
        f"name = {_toml_str(data.pack_name)}",
        f"version = {_toml_str(data.pack_version)}",
        'authors = ["Blender Export"]',
        'min_framework_version = "0.1.0"',
        'tags = ["blender_export"]',
        "",
        "[blender]",
        'coordinate_space = "z_up_rh"',
        'forward_axis = "-Y"',
        f"unit_scale = {data.unit_scale:.1f}",
        f"fps = {data.fps}",
        'rig_profile = "rage9_biped_v1"',
        'root_motion_bone = "SKEL_ROOT"',
        "",
        "[assets]",
        'clips_dir = "clips"',
        "",
        "[bone_masks.full_body_locomotion]",
        'mode = "override"',
        'bones = ["SKEL_ROOT"]',
        "include_children = true",
        "preserve_cloth_hair = true",
        "",
        "[bone_masks.upper_body_additive]",
        'mode = "additive"',
        'bones = ["SKEL_Spine1", "SKEL_Spine2", "SKEL_Spine3", "SKEL_L_UpperArm", "SKEL_R_UpperArm"]',
        "preserve_cloth_hair = true",
        "",
    ]

    for sock in data.sockets:
        off = ", ".join(f"{float(v):.4f}" for v in sock.offset_local)
        lines.extend([
            f"[sockets.{sock.name}]",
            f"parent_bone = {_toml_str(sock.parent_bone)}",
            f"offset_local = [{off}]",
        ])
        if any(abs(float(v)) > 1e-4 for v in sock.rotation_deg):
            rot = ", ".join(f"{float(v):.2f}" for v in sock.rotation_deg)
            lines.append(f"rotation_deg = [{rot}]")
        if sock.proxy_part:
            lines.append(f"proxy_part = {_toml_str(sock.proxy_part)}")
        if sock.kind != "point":
            lines.append(f"kind = {_toml_str(sock.kind)}")
        if sock.entry_radius_m is not None:
            lines.append(f"entry_radius_m = {float(sock.entry_radius_m):.4f}")
        if sock.entry_radius_x_m is not None:
            lines.append(f"entry_radius_x_m = {float(sock.entry_radius_x_m):.4f}")
        if sock.entry_radius_z_m is not None:
            lines.append(f"entry_radius_z_m = {float(sock.entry_radius_z_m):.4f}")
        if sock.funnel_depth_m is not None:
            lines.append(f"funnel_depth_m = {float(sock.funnel_depth_m):.4f}")
        if sock.funnel_flare_ratio is not None:
            lines.append(f"funnel_flare_ratio = {float(sock.funnel_flare_ratio):.4f}")
        if sock.keep_out_normal_local is not None:
            ko_str = ", ".join(f"{float(v):.4f}" for v in sock.keep_out_normal_local)
            lines.append(f"keep_out_normal_local = [{ko_str}]")
        if sock.keep_out_clearance_m is not None:
            lines.append(f"keep_out_clearance_m = {float(sock.keep_out_clearance_m):.4f}")
        if sock.entry_yield_threshold is not None:
            lines.append(f"entry_yield_threshold = {float(sock.entry_yield_threshold):.4f}")
        if sock.min_depth_m is not None:
            lines.append(f"min_depth_m = {float(sock.min_depth_m):.4f}")
        if sock.max_depth_m is not None:
            lines.append(f"max_depth_m = {float(sock.max_depth_m):.4f}")
        if sock.curve_bend_deg is not None:
            bend_str = ", ".join(f"{float(v):.2f}" for v in sock.curve_bend_deg)
            lines.append(f"curve_bend_deg = [{bend_str}]")
        if sock.chain_bones is not None:
            lines.append(f"chain_bones = {_toml_val(list(sock.chain_bones))}")
        if sock.segment_radii_m is not None:
            radii_str = ", ".join(f"{float(v):.4f}" for v in sock.segment_radii_m)
            lines.append(f"segment_radii_m = [{radii_str}]")
        if sock.max_bend_per_joint_deg is not None:
            lines.append(f"max_bend_per_joint_deg = {float(sock.max_bend_per_joint_deg):.2f}")
        if sock.patch_radii_m is not None:
            pr_str = ", ".join(f"{float(v):.4f}" for v in sock.patch_radii_m)
            lines.append(f"patch_radii_m = [{pr_str}]")
        if sock.compliance is not None:
            lines.append(f"compliance = {float(sock.compliance):.4f}")
        if sock.max_squish_mm is not None:
            lines.append(f"max_squish_mm = {float(sock.max_squish_mm):.2f}")
        if sock.sdf_path:
            lines.append(f"sdf_path = {_toml_str(sock.sdf_path)}")
        if sock.anchor_landmark:
            lines.append(f"anchor_landmark = {_toml_str(sock.anchor_landmark)}")
        if sock.grasp_archetype:
            lines.append(f"grasp_archetype = {_toml_str(sock.grasp_archetype)}")
        if sock.contact_archetype:
            lines.append(f"contact_archetype = {_toml_str(sock.contact_archetype)}")
        if sock.soft_tissue_profile:
            lines.append(f"soft_tissue_profile = {_toml_str(sock.soft_tissue_profile)}")
        lines.append("")

    lines.extend([
        "[[scenes]]",
        f"id = {_toml_str(data.scene_id)}",
        f"display_name = {_toml_str(data.display_name)}",
        f"entry_node = {_toml_str(data.nodes[0].id)}",
        "priority = 55",
        f"visibility_tags = {_toml_val(data.visibility_tags)}",
        'wanted_escalation = "none"',
        f"allowed_anchors = {_toml_val(data.allowed_anchors)}",
        "",
        "[scenes.approach]",
    ])
    if data.capture_radius_m is not None:
        lines.append(f"capture_radius_m = {data.capture_radius_m:.3f}")
    lines.extend([
        f"move_speed = {_toml_str(data.move_speed)}",
        f"max_slope_deg = {data.max_slope_deg:.1f}",
        "",
    ])

    for role in data.roles:
        lines.extend([
            "[[scenes.roles]]",
            f"slot = {_toml_str(role.slot)}",
            "required = true",
            'skeleton_tags = ["humanoid_biped"]',
            'archetype_tags = ["any"]',
            f"allow_pelvis_compensation = {'true' if role.allow_pelvis_compensation else 'false'}",
            f"max_knee_flex_deg = {role.max_knee_flex_deg:.1f}",
            "",
        ])

    for node in data.nodes:
        lines.extend([
            "[[scenes.nodes]]",
            f"id = {_toml_str(node.id)}",
            f"duration_sec = {node.duration_sec:.3f}",
            f"looping = {'true' if node.looping else 'false'}",
            f"posture_in = {_toml_str(node.posture_in)}",
            f"posture_out = {_toml_str(node.posture_out)}",
            "",
        ])
        if node.contact_anchor is not None:
            ca = node.contact_anchor
            ca_off = ", ".join(f"{float(v):.4f}" for v in ca.offset_local)
            lines.extend([
                "  [scenes.nodes.contact_anchor]",
                f"  source_role = {_toml_str(ca.source_role)}",
                f"  target_role = {_toml_str(ca.target_role)}",
                f"  kind = {_toml_str(ca.kind)}",
            ])
            if ca.source_bone:
                lines.append(f"  source_bone = {_toml_str(ca.source_bone)}")
            if ca.target_bone:
                lines.append(f"  target_bone = {_toml_str(ca.target_bone)}")
            lines.extend([
                f"  offset_local = [{ca_off}]",
                "",
            ])
        for role in data.roles:
            clip_name = f"{node.id}_{role.slot}"
            bclip_rel = role.bclip_path or f"clips/{clip_name}.bclip"
            lines.extend([
                "  [[scenes.nodes.clips]]",
                f"  role = {_toml_str(role.slot)}",
                f"  anim_dict = {_toml_str(role.anim_dict)}",
                f"  anim_clip = {_toml_str(clip_name)}",
                f"  bclip_path = {_toml_str(bclip_rel)}",
                f"  bone_mask = {_toml_str(role.bone_mask)}",
                "  blend_in_sec = 0.20",
                "  blend_out_sec = 0.20",
                "  rate = 1.0",
                "",
            ])
        for pin in node.ik_pins:
            pole = POLE_HINT_FOR_LIMB.get(pin.limb, "SKEL_R_Forearm")
            curve = ", ".join(f"[{t:.3f}, {w:.3f}]" for t, w in pin.weight_curve)
            off = ", ".join(f"{v:.4f}" for v in pin.offset_local)
            lines.extend([
                "  [[scenes.nodes.ik_pins]]",
                f"  source_role = {_toml_str(pin.source_role)}",
                f"  limb = {_toml_str(pin.limb)}",
                '  target_kind = "role_bone"',
                f"  target_role = {_toml_str(pin.target_role)}",
                f"  target_bone = {_toml_str(pin.target_bone)}",
                f"  offset_local = [{off}]",
                f"  pole_hint_bone = {_toml_str(pole)}",
                f"  weight_curve = [{curve}]",
                "",
            ])
        for win in node.windows:
            lines.extend([
                "  [[scenes.nodes.windows]]",
                f"  kind = {_toml_str(win.kind)}",
                f"  role = {_toml_str(win.role)}",
                f"  start_sec = {win.start_sec:.3f}",
                f"  end_sec = {win.end_sec:.3f}",
            ])
            if win.input_action:
                lines.append(f"  input_action = {_toml_str(win.input_action)}")
            lines.append("")
        for kf in node.keyframes:
            lines.extend([
                "  [[scenes.nodes.keyframes]]",
                f"  time_sec = {kf.time_sec:.3f}",
                f"  kind = {_toml_str(kf.kind)}",
                f"  role = {_toml_str(kf.role)}",
            ])
            if kf.kind == "garment_state":
                if kf.garment_slot:
                    lines.append(f"  garment_slot = {_toml_str(kf.garment_slot)}")
                if kf.garment_state:
                    lines.append(f"  garment_state = {_toml_str(kf.garment_state)}")
                if kf.params:
                    param_str = ", ".join(f"{k} = {_toml_val(v)}" for k, v in kf.params.items())
                    lines.append(f"  params = {{ {param_str} }}")
            else:
                param_str = ", ".join(f"{k} = {_toml_val(v)}" for k, v in kf.params.items())
                lines.append(f"  params = {{ {param_str} }}")
            lines.append("")

    # Auto-connect sequential nodes with `on_complete` transitions.
    for i in range(len(data.nodes) - 1):
        lines.extend([
            "[[scenes.edges]]",
            f"from = {_toml_str(data.nodes[i].id)}",
            f"to = {_toml_str(data.nodes[i + 1].id)}",
            'trigger = "on_complete"',
            "crossfade_sec = 0.20",
            "",
        ])

    return "\n".join(lines).rstrip() + "\n"


def write_export_bundle(
    data: SceneExportData,
    out_dir: Path,
    calibration: Optional[Dict[str, Any]] = None,
    calibration_export_data: Optional[Dict[str, Any]] = None,
) -> Tuple[Path, Path]:
    errors = validate_scene_export(data)
    if errors:
        raise ValueError("Blender export validation failed:\n  - " + "\n  - ".join(errors))
    out_dir.mkdir(parents=True, exist_ok=True)
    written_bclips: List[str] = []
    loop_seam_checks: List[Dict[str, Any]] = []
    pelvis_heights_mm: Dict[str, Optional[int]] = {}
    all_tracks: List[BclipBoneTrack] = []
    for node in data.nodes:
        for role_slot, bclip in node.bclips.items():
            bclip_rel = f"clips/{node.id}_{role_slot}.bclip"
            write_bclip(bclip, out_dir / bclip_rel)
            written_bclips.append(bclip_rel)
            pelvis_heights_mm[bclip_rel] = decode_source_pelvis_height_mm(bclip.source_pelvis_height_mm)
            all_tracks.extend(bclip.tracks)
            if bclip.looping:
                loop_seam_checks.append(check_bclip_loop_seam(bclip))

    calib_parity: Optional[Dict[str, Any]] = None
    if isinstance(calibration, dict):
        payload: Dict[str, Any] = dict(calibration_export_data or {})
        payload.setdefault("sockets", list(data.sockets))
        payload.setdefault("tracks", all_tracks)
        calib_parity = validate_export_against_calibration(payload, calibration)

    manifest_path = out_dir / "manifest.toml"
    report_path = out_dir / "rig_export_report.json"
    manifest_path.write_text(render_manifest_toml(data), encoding="utf-8")
    report = {
        "pack_id": data.pack_id,
        "scene_id": data.scene_id,
        "fps": data.fps,
        "unit_scale": data.unit_scale,
        "roles": [r.slot for r in data.roles],
        "sockets": [s.name for s in data.sockets],
        "bclips": written_bclips,
        "source_pelvis_height_mm": pelvis_heights_mm,
        "loop_seam_checks": loop_seam_checks,
        "calibration_parity": calib_parity,
        "nodes": [
            {
                "id": n.id,
                "start_frame": n.start_frame,
                "end_frame": n.end_frame,
                "duration_sec": round(n.duration_sec, 4),
                "posture": f"{n.posture_in} -> {n.posture_out}",
                "contact_anchor": n.contact_anchor.kind if n.contact_anchor is not None else None,
                "ik_pin_count": len(n.ik_pins),
                "window_count": len(n.windows),
                "keyframe_count": len(n.keyframes),
                "root_motion": {
                    role_slot: {
                        "bone": rm.bone,
                        "displacement_m": [round(v, 4) for v in rm.displacement_m],
                        "horizontal_distance_m": round(rm.horizontal_distance_m, 4),
                        "avg_speed_mps": round(rm.avg_speed_mps, 4),
                        "peak_speed_mps": round(rm.peak_speed_mps, 4),
                        "yaw_delta_deg": round(rm.yaw_delta_deg, 2),
                    }
                    for role_slot, rm in n.root_motion.items()
                },
            }
            for n in data.nodes
        ],
    }
    if data.paired_take is not None:
        report["paired_take"] = data.paired_take
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return manifest_path, report_path


def _truncate_utf8(text: str, max_bytes: int = 128) -> str:
    raw = text.encode("utf-8")
    if len(raw) <= max_bytes:
        return text
    return raw[:max_bytes].decode("utf-8", errors="ignore")


def _collect_bclip_markers(node: NodeData, role_slot: str) -> List[BclipMarker]:
    markers: List[BclipMarker] = []
    for win in node.windows:
        if win.role != role_slot:
            continue
        kind = 2 if win.kind == "hit" else (3 if win.kind == "parry" else 0)
        label = f"{win.kind}:{win.input_action}" if win.input_action else win.kind
        markers.append(
            BclipMarker(
                time_ms=max(0, int(round(win.start_sec * 1000.0))),
                kind=kind,
                name=_truncate_utf8(label),
            )
        )
    for kf in node.keyframes:
        if kf.role != role_slot:
            continue
        kind = 1 if kf.kind == "audio_cue" else (4 if kf.kind == "prop_attach" else 0)
        label = str(kf.params.get("cue") or kf.params.get("prop") or kf.kind)
        markers.append(
            BclipMarker(
                time_ms=max(0, int(round(kf.time_sec * 1000.0))),
                kind=kind,
                name=_truncate_utf8(label),
            )
        )
    markers.sort(key=lambda m: m.time_ms)
    return markers


def _euler_xyz_to_quat(rx: float, ry: float, rz: float) -> Tuple[float, float, float, float]:
    cx, sx = math.cos(rx * 0.5), math.sin(rx * 0.5)
    cy, sy = math.cos(ry * 0.5), math.sin(ry * 0.5)
    cz, sz = math.cos(rz * 0.5), math.sin(rz * 0.5)
    qx = sx * cy * cz - cx * sy * sz
    qy = cx * sy * cz + sx * cy * sz
    qz = cx * cy * sz - sx * sy * cz
    qw = cx * cy * cz + sx * sy * sz
    return (qx, qy, qz, qw)


def _build_demo_bclip(node: NodeData, role_slot: str, fps: int) -> BclipData:
    """Build a deterministic demo clip in `z_up_rh` (`-Y` forward, `+Z` up, `Left = +X`, `Right = -X`).

    Only root/pelvis tracks carry local translations; all rotational chain bones
    (spine, head, arms, hands) export clean rotations only so height-delta retargeting
    never bakes fixed rig bone lengths into target skeletons.
    """
    frame_count = max(1, node.end_frame - node.start_frame + 1)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))
    is_initiator = role_slot == "initiator"
    sign = 1.0 if is_initiator else -1.0

    pelvis_t: List[Tuple[float, float, float]] = []
    pelvis_r: List[Tuple[float, float, float, float]] = []
    spine3_r: List[Tuple[float, float, float, float]] = []
    head_r: List[Tuple[float, float, float, float]] = []
    l_upper_arm_r: List[Tuple[float, float, float, float]] = []
    l_forearm_r: List[Tuple[float, float, float, float]] = []
    lhand_r: List[Tuple[float, float, float, float]] = []
    r_upper_arm_r: List[Tuple[float, float, float, float]] = []
    r_forearm_r: List[Tuple[float, float, float, float]] = []
    rhand_r: List[Tuple[float, float, float, float]] = []

    rm_metrics = node.root_motion.get(role_slot, RootMotionMetrics())
    root_motion_frames: List[Tuple[float, float, float, float]] = []
    prev_disp = (0.0, 0.0, 0.0, 0.0)

    denom = float(max(1, frame_count - 1))
    for i in range(frame_count):
        u = i / denom
        # Looping hold nodes stay at steady hold (`ease = 1.0`) with periodic `wave` so frame[0] == frame[N-1].
        ease = 1.0 if node.looping else (0.5 - 0.5 * math.cos(math.pi * u))
        wave = math.sin(2.0 * math.pi * u)

        # z_up_rh with -Y forward, +Z up, Left = +X, Right = -X:
        # SKEL_Pelvis translation is exported as a rest-relative delta (`0.0` = standing pelvis height)
        # so 5'0"/6'5" peds preserve their own rest height instead of baking 5'10".
        pelvis_t.append((0.0, -0.02 * sign * ease, 0.015 * wave))
        pelvis_r.append(_euler_xyz_to_quat(0.06 * sign * ease, 0.02 * wave, 0.04 * sign * ease))
        spine3_r.append(_euler_xyz_to_quat(0.14 * sign * ease, 0.0, -0.08 * sign * ease))
        head_r.append(_euler_xyz_to_quat(-0.08 * sign * ease, 0.03 * wave, 0.05 * sign * ease))

        # Arms/hands are rotation-only with mirrored Y/Z signs for Left (+X) vs Right (-X).
        # Negative rx raises a hanging (-Z) arm forward toward -Y.
        l_upper_arm_r.append(
            _euler_xyz_to_quat((-0.45 if is_initiator else -0.20) * ease, -0.12 * ease, -0.10 * ease)
        )
        l_forearm_r.append(
            _euler_xyz_to_quat((-0.35 if is_initiator else -0.25) * ease, 0.0, -0.05 * wave)
        )
        lhand_r.append(_euler_xyz_to_quat(-0.20 * ease, 0.15 * sign, -0.10 * wave))

        r_upper_arm_r.append(
            _euler_xyz_to_quat((-0.65 if is_initiator else -0.18) * ease, 0.12 * ease, 0.12 * ease)
        )
        r_forearm_r.append(
            _euler_xyz_to_quat((-0.40 if is_initiator else -0.22) * ease, 0.0, 0.05 * wave)
        )
        rhand_r.append(_euler_xyz_to_quat(-0.25 * ease, -0.20 * sign, 0.10 * wave))

        cur_x = rm_metrics.displacement_m[0] * ease
        cur_y = rm_metrics.displacement_m[1] * ease
        cur_z = rm_metrics.displacement_m[2] * ease
        cur_yaw = rm_metrics.yaw_delta_deg * ease
        if i == 0:
            root_motion_frames.append((0.0, 0.0, 0.0, 0.0))
        else:
            root_motion_frames.append((
                cur_x - prev_disp[0],
                cur_y - prev_disp[1],
                cur_z - prev_disp[2],
                cur_yaw - prev_disp[3],
            ))
        prev_disp = (cur_x, cur_y, cur_z, cur_yaw)

    tracks = [
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_Pelvis"], translations=pelvis_t, rotations=pelvis_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_Spine3"], rotations=spine3_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_Head"], rotations=head_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_UpperArm"], rotations=l_upper_arm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Forearm"], rotations=l_forearm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_L_Hand"], rotations=lhand_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_UpperArm"], rotations=r_upper_arm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Forearm"], rotations=r_forearm_r),
        BclipBoneTrack(bone_id=RAGE9_BIPED_V1_BONE_IDS["SKEL_R_Hand"], rotations=rhand_r),
    ]

    return BclipData(
        clip_name=f"{node.id}_{role_slot}",
        fps=fps,
        frame_count=frame_count,
        duration_ms=duration_ms,
        looping=node.looping,
        additive=False,
        tracks=tracks,
        root_motion=root_motion_frames,
        markers=_collect_bclip_markers(node, role_slot),
    )


def build_demo_scene() -> SceneExportData:
    """Deterministic sample scene mirroring a multi-node Blender timeline export."""
    scene_data = SceneExportData(
        pack_id="studio.blender-demo",
        pack_name="Blender Exported Demo Pack",
        pack_version="0.1.0",
        scene_id="blender_wall_pin_demo",
        display_name="Blender Wall Pin Takedown (Exported)",
        fps=30,
        unit_scale=1.0,
        roles=[
            RoleData(
                slot="initiator",
                anim_dict="studio@blender@demo",
                allow_pelvis_compensation=True,
                max_knee_flex_deg=48.0,
                bones=list(REQUIRED_BIPED_BONES),
            ),
            RoleData(
                slot="target",
                anim_dict="studio@blender@demo",
                allow_pelvis_compensation=True,
                max_knee_flex_deg=35.0,
                bones=list(REQUIRED_BIPED_BONES),
            ),
        ],
        nodes=[
            NodeData(
                id="pin_enter",
                start_frame=1,
                end_frame=31,
                duration_sec=1.0,
                looping=False,
                posture_in="standing",
                posture_out="wall",
                ik_pins=[
                    IkPinData(
                        source_role="initiator",
                        limb="right_hand",
                        target_role="target",
                        target_bone="SKEL_Spine3",
                        offset_local=[0.02, 0.12, 0.05],
                        weight_curve=[[0.0, 0.0], [0.45, 1.0], [1.0, 1.0]],
                    )
                ],
                windows=[
                    WindowData(
                        kind="parry",
                        role="target",
                        start_sec=0.3,
                        end_sec=0.8,
                        input_action="melee_counter",
                    )
                ],
                keyframes=[
                    KeyframeData(
                        time_sec=0.25,
                        kind="audio_cue",
                        role="target",
                        params={"cue": "impact_wall_heavy", "volume": 0.9},
                    )
                ],
                root_motion={
                    "initiator": RootMotionMetrics(
                        displacement_m=[0.0, -0.35, 0.0],
                        horizontal_distance_m=0.35,
                        avg_speed_mps=0.35,
                        peak_speed_mps=0.55,
                        yaw_delta_deg=0.0,
                    ),
                    "target": RootMotionMetrics(),
                },
            ),
            NodeData(
                id="pin_hold",
                start_frame=31,
                end_frame=91,
                duration_sec=2.0,
                looping=True,
                posture_in="wall",
                posture_out="wall",
                ik_pins=[
                    IkPinData(
                        source_role="initiator",
                        limb="right_hand",
                        target_role="target",
                        target_bone="SKEL_Spine3",
                        offset_local=[0.02, 0.12, 0.05],
                        weight_curve=[[0.0, 1.0], [2.0, 1.0]],
                    )
                ],
                root_motion={
                    "initiator": RootMotionMetrics(),
                    "target": RootMotionMetrics(),
                },
            ),
        ],
        capture_radius_m=None,  # Auto-derived dynamically from SkeletonMetrics
        move_speed="walk",
        max_slope_deg=15.0,
        visibility_tags=["public_disturbance"],
        allowed_anchors=["wall", "open_ground"],
    )
    for node in scene_data.nodes:
        for role in scene_data.roles:
            node.bclips[role.slot] = _build_demo_bclip(node, role.slot, scene_data.fps)
    return scene_data


def run_backlot_lint(manifest_path: Path, backlot_cli: Optional[str] = None) -> Tuple[bool, str]:
    """Run `backlot-cli lint <manifest> --format json` if available via config, PATH, or target/."""
    cli_bin = discover_backlot_cli(backlot_cli)
    if not cli_bin:
        return True, "backlot-cli not found (set path in Add-on Preferences or build target/debug/backlot-cli)"
    cmd = [cli_bin, "lint", str(manifest_path), "--format", "json"]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        return proc.returncode == 0, (proc.stdout or proc.stderr).strip()
    except OSError as exc:
        return False, f"failed to execute {cli_bin}: {exc}"


# ---------------------------------------------------------------------------
# Blender 4.x / 5.x Integration (loaded only when running inside Blender's `bpy`)
# ---------------------------------------------------------------------------
try:
    import bpy  # type: ignore
except ImportError:
    bpy = None

HAS_BPY = bpy is not None


def _iter_action_fcurves(obj: Any) -> Iterable[Any]:
    """Yield F-Curves for an object across both Blender 4.x legacy and 5.x layered Actions."""
    anim = getattr(obj, "animation_data", None)
    action = getattr(anim, "action", None) if anim is not None else None
    if action is None:
        return

    # Blender 5.x / 4.4+ slotted & layered Action API
    layers = getattr(action, "layers", None)
    if layers is not None and len(layers) > 0:
        slot = getattr(anim, "action_slot", None)
        yielded = False
        for layer in layers:
            for strip in getattr(layer, "strips", []):
                cbag = None
                if slot is not None and hasattr(strip, "channelbag"):
                    try:
                        cbag = strip.channelbag(slot)
                    except Exception:
                        cbag = None
                if cbag is not None:
                    for fc in getattr(cbag, "fcurves", []):
                        yielded = True
                        yield fc
                else:
                    for bag in getattr(strip, "channelbags", []):
                        for fc in getattr(bag, "fcurves", []):
                            yielded = True
                            yield fc
        if yielded:
            return

    # Legacy Blender 4.x Action.fcurves API
    for fc in getattr(action, "fcurves", []):
        yield fc


def _find_weight_fcurve(obj: Any) -> Optional[Any]:
    for fc in _iter_action_fcurves(obj):
        dp = getattr(fc, "data_path", "")
        if dp in ('["backlot_weight"]', "['backlot_weight']", "backlot_weight"):
            return fc
    return None


def _simplify_weight_curve(points: List[List[float]], eps: float = 1e-3) -> List[List[float]]:
    """Remove redundant interior points that lie linearly between neighbors."""
    if len(points) <= 2:
        return points
    out: List[List[float]] = [points[0]]
    for i in range(1, len(points) - 1):
        t0, w0 = out[-1]
        t1, w1 = points[i]
        t2, w2 = points[i + 1]
        if abs(t1 - t0) < 1e-5:
            out[-1] = [t1, w1]
            continue
        if abs(t2 - t0) > 1e-5:
            interp = w0 + (w2 - w0) * ((t1 - t0) / (t2 - t0))
            if abs(w1 - interp) <= eps:
                continue
        out.append([t1, w1])
    out.append(points[-1])
    return out


def _sample_ik_weight_curve(obj: Any, start_frame: int, end_frame: int, fps: int, duration_sec: float) -> List[List[float]]:
    """Sample an IKPIN_* object's `backlot_weight` F-Curve over [start_frame, end_frame]."""
    fc = _find_weight_fcurve(obj)
    if fc is None:
        w_const = _clamp(float(obj.get("backlot_weight", 1.0)), 0.0, 1.0)
        return [[0.0, w_const], [duration_sec, w_const]]

    sample_frames = {float(start_frame), float(end_frame)}
    key_frames: List[float] = []
    for kp in getattr(fc, "keyframe_points", []):
        fx = float(kp.co[0])
        if start_frame <= fx <= end_frame:
            sample_frames.add(fx)
            key_frames.append(fx)

    # Also evaluate intermediate frames when curve segments are non-linear (e.g. Bezier ease).
    ordered_keys = sorted(sample_frames)
    for a, b in zip(ordered_keys, ordered_keys[1:]):
        if b - a >= 4.0:
            mid = 0.5 * (a + b)
            wa = float(fc.evaluate(a))
            wb = float(fc.evaluate(b))
            wm = float(fc.evaluate(mid))
            if abs(wm - 0.5 * (wa + wb)) > 0.02:
                step = max(1.0, (b - a) / 6.0)
                cur = a + step
                while cur < b - 0.25:
                    sample_frames.add(cur)
                    cur += step

    raw_points: List[List[float]] = []
    for f in sorted(sample_frames):
        t_sec = _clamp((f - start_frame) / float(fps), 0.0, duration_sec)
        w = _clamp(float(fc.evaluate(f)), 0.0, 1.0)
        raw_points.append([round(t_sec, 4), round(w, 4)])

    # Ensure strictly non-decreasing timestamps and compact output
    cleaned = _simplify_weight_curve(raw_points)
    if len(cleaned) == 1:
        cleaned.append([round(duration_sec, 4), cleaned[0][1]])
    return cleaned


def _mat_decompose_quat_scale_xyzw(
    mat: Any,
) -> Tuple[Tuple[float, float, float, float], Tuple[float, float, float]]:
    """Extract unit rotation quaternion `(qx, qy, qz, qw)` and 3D scale `(sx, sy, sz)` from a Blender Matrix."""
    if hasattr(mat, "decompose"):
        _loc, rot_q, scale_v = mat.decompose()
        qn = rot_q.normalized()
        return (
            (float(qn.x), float(qn.y), float(qn.z), float(qn.w)),
            (float(scale_v.x), float(scale_v.y), float(scale_v.z)),
        )
    qn = mat.to_quaternion().normalized()
    return (float(qn.x), float(qn.y), float(qn.z), float(qn.w)), (1.0, 1.0, 1.0)


def _quat_obj_to_xyzw(q: Any) -> Tuple[float, float, float, float]:
    qn = q.normalized()
    return (float(qn.x), float(qn.y), float(qn.z), float(qn.w))


def _make_blender_quat(q_xyzw: Tuple[float, float, float, float]) -> Any:
    if HAS_BPY:
        from mathutils import Quaternion  # type: ignore

        return Quaternion((q_xyzw[3], q_xyzw[0], q_xyzw[1], q_xyzw[2]))
    return q_xyzw


def _find_pose_bone_canonical(arm_eval: Any, bone_name: str) -> Optional[Any]:
    """Look up a pose bone by exact name, or fall back to Mixamo/BVH canonical remapping."""
    pose_bones = getattr(arm_eval, "pose", None)
    if pose_bones is None:
        return None
    direct = pose_bones.bones.get(bone_name)
    if direct is not None:
        return direct
    data_bones = getattr(getattr(arm_eval, "data", None), "bones", None)
    all_names = [b.name for b in data_bones] if data_bones is not None else [b.name for b in pose_bones.bones]
    target_canon = _remap_bone_name(bone_name, all_names)
    for pb in pose_bones.bones:
        if _remap_bone_name(pb.name, all_names) == target_canon:
            return pb
    return None


def _assign_action_with_slot(obj: Any, action: Any) -> None:
    """Assign `action` to `obj` and safely bind a Blender 5.x/4.4+ `action_slot` when supported."""
    if obj.animation_data is None:
        obj.animation_data_create()
    anim = obj.animation_data
    anim.action = action
    if action is None or not hasattr(anim, "action_slot"):
        return

    chosen_slot = None
    suitable = getattr(anim, "action_suitable_slots", None)
    if suitable:
        chosen_slot = suitable[0]
    if chosen_slot is None:
        slots = getattr(action, "slots", None)
        if slots is not None:
            for slot in slots:
                if getattr(slot, "target_id_type", "OBJECT") == "OBJECT":
                    chosen_slot = slot
                    break
            if chosen_slot is None and hasattr(slots, "new"):
                slot_name = str(getattr(obj, "name", "Object") or "Object")
                try:
                    chosen_slot = slots.new(id_type="OBJECT", name=slot_name)
                except TypeError:
                    try:
                        chosen_slot = slots.new("OBJECT", slot_name)
                    except Exception:
                        chosen_slot = None
    if chosen_slot is not None:
        try:
            anim.action_slot = chosen_slot
        except Exception:
            pass


def _extract_root_motion_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
    fps: int,
    root_bone_name: str = "SKEL_ROOT",
) -> Dict[str, RootMotionMetrics]:
    """Sample SKEL_ROOT world-space translation & gimbal-lock-free canonical yaw across [start_frame, end_frame]."""
    if not armatures_by_role or node.end_frame <= node.start_frame:
        return {}

    dt = 1.0 / float(fps)
    samples: Dict[str, List[Tuple[Tuple[float, float, float], float]]] = {
        slot: [] for slot in armatures_by_role
    }

    orig_frame = scene.frame_current
    try:
        for frame in range(node.start_frame, node.end_frame + 1):
            scene.frame_set(frame)
            depsgraph = bpy.context.evaluated_depsgraph_get() if bpy is not None and getattr(bpy, "context", None) else None
            if depsgraph is not None:
                depsgraph.update()
            for slot, arm_obj in armatures_by_role.items():
                arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                pbone = _find_pose_bone_canonical(arm_eval, root_bone_name)
                if pbone is not None:
                    mat = arm_eval.matrix_world @ pbone.matrix
                else:
                    mat = arm_eval.matrix_world
                pos = mat.to_translation()
                arm_q, _arm_scale = _mat_decompose_quat_scale_xyzw(arm_eval.matrix_world)
                root_rest_mat = (
                    getattr(getattr(pbone, "bone", None), "matrix_local", None)
                    if pbone is not None
                    else None
                )
                if pbone is not None and root_rest_mat is not None:
                    yaw_rad = extract_root_yaw_rad(
                        arm_q,
                        _quat_obj_to_xyzw(pbone.matrix.to_quaternion()),
                        _quat_obj_to_xyzw(root_rest_mat.to_quaternion()),
                    )
                else:
                    yaw_rad = extract_root_yaw_rad(arm_q)
                samples[slot].append(((float(pos.x), float(pos.y), float(pos.z)), float(yaw_rad)))
    finally:
        scene.frame_set(orig_frame)

    results: Dict[str, RootMotionMetrics] = {}
    for slot, pts in samples.items():
        if len(pts) < 2:
            results[slot] = RootMotionMetrics(bone=root_bone_name)
            continue
        p0, yaw0 = pts[0]
        p1, yaw1 = pts[-1]
        disp = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]]
        total_horiz = 0.0
        peak_speed = 0.0
        for (a, _), (b, _) in zip(pts, pts[1:]):
            step_horiz = math.hypot(b[0] - a[0], b[1] - a[1])
            total_horiz += step_horiz
            peak_speed = max(peak_speed, step_horiz / dt)
        avg_speed = total_horiz / max(node.duration_sec, 1e-6)
        yaw_delta = math.degrees(math.atan2(math.sin(yaw1 - yaw0), math.cos(yaw1 - yaw0)))
        results[slot] = RootMotionMetrics(
            bone=root_bone_name,
            displacement_m=disp,
            horizontal_distance_m=total_horiz,
            avg_speed_mps=avg_speed,
            peak_speed_mps=peak_speed,
            yaw_delta_deg=yaw_delta,
        )
    return results


def _collect_keyed_pose_bones(arm_obj: Any) -> Set[str]:
    """Return pose bone names that have at least one keyed transform F-Curve on `arm_obj`."""
    keyed: Set[str] = set()
    for fc in _iter_action_fcurves(arm_obj):
        kps = getattr(fc, "keyframe_points", None)
        if not kps or len(kps) == 0:
            continue
        dp = getattr(fc, "data_path", "")
        m = _POSE_BONE_FPATH_RE.match(dp)
        if not m:
            continue
        raw_name = m.group(1) if m.group(1) is not None else m.group(2)
        if raw_name is None:
            continue
        bone_name = raw_name.replace('\\"', '"').replace("\\'", "'").replace("\\\\", "\\")
        keyed.add(bone_name)
    return keyed


def _select_bclip_bones_for_armature(arm_obj: Any) -> List[Tuple[str, int]]:
    """Select canonical rage9_biped_v1 bones (including Mixamo/BVH remapped names) plus explicitly keyed
    non-canonical bones (capped at MAX_BCLIP_BONES). Returns `(actual_blender_bone_name, bone_id)`.
    """
    data_bones = arm_obj.data.bones
    pose_bones = getattr(getattr(arm_obj, "pose", None), "bones", None)
    include_physics = bool(arm_obj.get("backlot_export_physics_bones", False))
    keyed_bones = _collect_keyed_pose_bones(arm_obj)

    all_raw_names = [db.name for db in data_bones]
    canon_to_raw: Dict[str, str] = {}
    for raw_name in all_raw_names:
        mapped = _remap_bone_name(raw_name, all_raw_names)
        if mapped in RAGE9_BIPED_V1_BONE_IDS:
            # Prefer exact canonical name if both exact and aliased exist.
            if mapped not in canon_to_raw or raw_name == mapped:
                canon_to_raw[mapped] = raw_name

    selected: List[Tuple[str, int]] = []
    used_ids: Set[int] = set()
    seen_raw_names: Set[str] = set()

    # 1. Keep all present canonical rage9_biped_v1 bones with their exact u16 IDs.
    for canon_name in RAGE9_BIPED_V1_BONE_IDS:
        raw_name = canon_to_raw.get(canon_name)
        if raw_name is not None:
            bone_id = resolve_bclip_bone_id(canon_name, used_ids)
            selected.append((raw_name, bone_id))
            seen_raw_names.add(raw_name)

    # 2. Include additional explicitly keyed pose bones (fingers, toes, face, props, etc.),
    #    skipping non-deforming CTRL_*/MCH_* control rig bones and PH_/MH_/CLOTH_/HAIR_ physics bones
    #    unless explicitly opted in.
    extra_candidates: List[str] = []
    for dbone in data_bones:
        bname = dbone.name
        if bname in seen_raw_names:
            continue
        pbone = pose_bones.get(bname) if pose_bones is not None else None
        if _is_control_rig_bone(bname, dbone, pbone):
            continue
        explicit_opt_in = bool(
            (hasattr(dbone, "get") and dbone.get("backlot_export", False))
            or (pbone is not None and hasattr(pbone, "get") and pbone.get("backlot_export", False))
        )
        if _is_secondary_physics_bone(bname) and not (include_physics or explicit_opt_in):
            continue
        if bname in keyed_bones or explicit_opt_in:
            extra_candidates.append(bname)

    for bname in sorted(extra_candidates):
        if len(selected) >= MAX_BCLIP_BONES:
            break
        bone_id = resolve_bclip_bone_id(bname, used_ids)
        selected.append((bname, bone_id))
        seen_raw_names.add(bname)

    return selected


def _resolve_armature_calibration(arm_obj: Any, scene: Any = None) -> Optional[Dict[str, Any]]:
    """Resolve an attached `rig_calibration.json` dict from `arm_obj` or `scene` custom properties."""
    sources = [arm_obj]
    if scene is not None:
        sources.append(scene)
    for src in sources:
        if src is None or not hasattr(src, "get"):
            continue
        raw_json = src.get("backlot_calibration_json", None)
        if isinstance(raw_json, dict) and raw_json.get("bones"):
            try:
                return validate_rig_calibration_dict(raw_json)
            except Exception:
                pass
        elif isinstance(raw_json, str) and raw_json.strip().startswith("{"):
            try:
                return validate_rig_calibration_dict(json.loads(raw_json))
            except Exception:
                pass
        raw_path = src.get("backlot_calibration_path", None)
        if isinstance(raw_path, str) and raw_path.strip():
            p = Path(raw_path.strip())
            if p.is_file():
                try:
                    return load_rig_calibration(p)
                except Exception:
                    pass
    return None


def _resolve_armature_extra_translation_bones(arm_obj: Any, scene: Any = None) -> Set[str]:
    """Resolve any extra translation-enabled bones from an attached `body_profile.toml` or custom property."""
    extra: Set[str] = set()
    sources = [arm_obj]
    if scene is not None:
        sources.append(scene)
    for src in sources:
        if src is None or not hasattr(src, "get"):
            continue
        bp_path = src.get("backlot_body_profile_path", None)
        if bp_path:
            extra.update(extract_translation_enabled_bones_from_body_profile(str(bp_path)))
        bp_toml = src.get("backlot_body_profile_toml", None)
        if bp_toml:
            extra.update(extract_translation_enabled_bones_from_body_profile(str(bp_toml)))
        raw_list = src.get("backlot_translation_bones", None)
        if isinstance(raw_list, str):
            extra.update(s.strip() for s in raw_list.split(",") if s.strip())
        elif isinstance(raw_list, (list, tuple)):
            extra.update(str(s).strip() for s in raw_list if str(s).strip())
    return extra


def _bone_wants_translation_export(
    arm_obj: Any,
    raw_name: str,
    canon_name: str,
    root_bone_name: str = "SKEL_ROOT",
    extra_translation_bones: Optional[Set[str]] = None,
) -> bool:
    """Determine whether `raw_name` on `arm_obj` should export local translations into `.bclip`."""
    data_bones = getattr(getattr(arm_obj, "data", None), "bones", None)
    pose_bones = getattr(getattr(arm_obj, "pose", None), "bones", None)
    dbone = data_bones.get(raw_name) if data_bones is not None and hasattr(data_bones, "get") else None
    pbone = pose_bones.get(raw_name) if pose_bones is not None and hasattr(pose_bones, "get") else None

    explicit_enable: Optional[bool] = None
    for src in (pbone, dbone):
        if src is not None and hasattr(src, "get"):
            flag = src.get("backlot_export_translation", None)
            if flag is not None:
                explicit_enable = bool(flag)
                break

    bone_role: Optional[str] = None
    for src in (pbone, dbone):
        if src is not None and hasattr(src, "get"):
            r = src.get("backlot_aux_role", None) or src.get("backlot_semantic_role", None)
            if isinstance(r, str) and r.strip():
                bone_role = r.strip()
                break

    return is_translation_enabled_bone(
        bone_name=raw_name,
        canonical_name=canon_name,
        root_bone_name=root_bone_name,
        extra_translation_bones=extra_translation_bones,
        bone_role=bone_role,
        explicit_enable=explicit_enable,
    )


def _compute_armature_pelvis_height_mm(
    arm_eval: Any,
    arm_q: Tuple[float, float, float, float],
    arm_scale: Tuple[float, float, float],
    rest_to_upright_q: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
    calibration: Optional[Dict[str, Any]] = None,
) -> int:
    """Measure the armature's rest pelvis height in millimeters (`300..=2000`, `0` if unavailable)."""
    arm_data = getattr(arm_eval, "data", None)
    data_bones = getattr(arm_data, "bones", None) if arm_data is not None else None
    if data_bones:
        _q_twist, q_basis, (sx, sy, sz) = extract_armature_basis_transform(arm_q, arm_scale)
        all_names = [db.name for db in data_bones]
        pelvis_z: Optional[float] = None
        root_z: Optional[float] = None
        for db in data_bones:
            cname = _remap_bone_name(db.name, all_names)
            if cname not in ("SKEL_Pelvis", "SKEL_ROOT"):
                continue
            mat_local = getattr(db, "matrix_local", None)
            if mat_local is None:
                continue
            loc = mat_local.to_translation()
            scaled = (float(loc.x) * sx, float(loc.y) * sy, float(loc.z) * sz)
            pos_u = _quat_rotate_vec(q_basis, scaled)
            if rest_to_upright_q != (0.0, 0.0, 0.0, 1.0):
                pos_u = _quat_rotate_vec(rest_to_upright_q, pos_u)
            if cname == "SKEL_Pelvis" and (pelvis_z is None or db.name == "SKEL_Pelvis"):
                pelvis_z = pos_u[2]
            elif cname == "SKEL_ROOT" and (root_z is None or db.name == "SKEL_ROOT"):
                root_z = pos_u[2]
        if pelvis_z is not None:
            height_m = pelvis_z - (root_z if root_z is not None else 0.0)
            if height_m > 0.05:
                return encode_source_pelvis_height_mm(height_m)

    if isinstance(calibration, dict):
        metrics = calibration.get("skeleton_metrics")
        if isinstance(metrics, dict) and metrics.get("pelvis_height_mm"):
            try:
                mm = int(round(float(metrics["pelvis_height_mm"])))
                if mm > 0:
                    return max(MIN_PELVIS_HEIGHT_MM, min(MAX_PELVIS_HEIGHT_MM, mm))
            except (TypeError, ValueError):
                pass
        for b in calibration.get("bones", []):
            if str(b.get("name", "")) == "SKEL_Pelvis":
                pos = b.get("rest_obj_pos")
                if isinstance(pos, (list, tuple)) and len(pos) == 3:
                    return encode_source_pelvis_height_mm(float(pos[2]))
    return 0


def _collect_blender_calibration_export_data(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    sockets: Optional[List[SocketData]] = None,
    clips: Optional[List[BclipData]] = None,
    calibration: Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    """Snapshot rest bone positions, LANDMARK_* empties, sockets, and `.bclip` tracks from Blender
    into the dict format consumed by `validate_export_against_calibration()`.

    Custom body-mod helper bones (`AUX_*`) and custom landmarks not present in `calibration` are
    skipped from parity error checks so third-party custom anatomy layers validate cleanly alongside
    the calibrated 62-bone core rig.
    """
    calib_bone_names: Optional[Set[str]] = (
        {str(b["name"]) for b in calibration.get("bones", [])}
        if isinstance(calibration, dict) and calibration.get("bones")
        else None
    )
    calib_landmark_keys: Optional[Set[str]] = (
        {str(lm["id"]).lower().replace(".", "_") for lm in calibration.get("landmarks", [])}
        if isinstance(calibration, dict) and calibration.get("landmarks")
        else None
    )

    bones_map: Dict[str, Dict[str, Any]] = {}
    for arm_obj in armatures_by_role.values():
        arm_data = getattr(arm_obj, "data", None)
        data_bones = getattr(arm_data, "bones", None) if arm_data is not None else None
        if not data_bones:
            continue
        for db in data_bones:
            if _is_control_rig_bone(db.name, db):
                continue
            if calib_bone_names is not None and db.name not in calib_bone_names:
                continue
            if calib_bone_names is None and db.name not in RAGE9_BIPED_V1_EXTENDED_BONE_IDS:
                continue
            mat_local = getattr(db, "matrix_local", None)
            if mat_local is None:
                continue
            loc = mat_local.to_translation()
            bones_map[db.name] = {
                "position": (float(loc.x), float(loc.y), float(loc.z)),
            }
        break

    landmarks_map: Dict[str, Tuple[float, float, float]] = {}
    for obj in getattr(scene, "objects", ()):
        if getattr(obj, "type", None) != "EMPTY":
            continue
        lm_id = obj.get("backlot_landmark_id", None) if hasattr(obj, "get") else None
        if not lm_id and str(getattr(obj, "name", "")).startswith("LANDMARK_"):
            lm_id = str(obj.name)
        if lm_id:
            norm_k = str(lm_id).strip()
            if norm_k.startswith("LANDMARK_"):
                norm_k = norm_k[len("LANDMARK_") :]
            norm_k = norm_k.lower().replace(".", "_")
            if calib_landmark_keys is not None and norm_k not in calib_landmark_keys:
                continue
            pos = obj.matrix_world.to_translation()
            landmarks_map[str(lm_id)] = (float(pos.x), float(pos.y), float(pos.z))

    tracks: List[BclipBoneTrack] = []
    for clip in clips or []:
        tracks.extend(clip.tracks)

    return {
        "bones": bones_map,
        "landmarks": landmarks_map,
        "sockets": list(sockets or []),
        "tracks": tracks,
    }


def _compute_armature_upright_and_tpose_corrections(
    arm_eval: Any,
    arm_q: Tuple[float, float, float, float],
    arm_scale: Tuple[float, float, float],
    rig_profile: Optional[Union[str, Dict[str, Any]]] = None,
    calibration: Optional[Dict[str, Any]] = None,
    scene: Any = None,
) -> Tuple[Tuple[float, float, float, float], Dict[str, Tuple[float, float, float, float]]]:
    """Compute `(rest_to_upright_q, r_tpose_by_bone)` for an armature's rest skeleton.

    When `calibration` is provided or attached to `arm_eval`/`scene`, uses the exact swing+roll
    `retarget_obj_rot * inv(rest_obj_rot)` bijection via `compute_source_tpose_rest_corrections`.
    Otherwise falls back to geometric upright + swing-based T-pose alignment.
    """
    identity = (0.0, 0.0, 0.0, 1.0)
    resolved_calib = calibration if calibration is not None else _resolve_armature_calibration(arm_eval, scene=scene)
    eff_profile_spec = rig_profile
    if eff_profile_spec is None and hasattr(arm_eval, "get"):
        prop_val = arm_eval.get("backlot_rig_profile", None)
        if isinstance(prop_val, str):
            prop_val = prop_val.strip() or None
        if prop_val is not None:
            eff_profile_spec = prop_val
    profile = resolve_retarget_rig_profile(eff_profile_spec)

    arm_data = getattr(arm_eval, "data", None)
    data_bones = getattr(arm_data, "bones", None) if arm_data is not None else None
    if not data_bones:
        return identity, {}

    _q_twist_z, q_basis, (sx, sy, sz) = extract_armature_basis_transform(arm_q, arm_scale)
    all_raw_names = [db.name for db in data_bones]
    raw_limbs = profile.get("limbs", {})
    profile_bone_names: Set[str] = set(raw_limbs.keys()) | set(profile.get("world_level_bones") or ())
    for spec in raw_limbs.values():
        if len(spec) >= 2:
            profile_bone_names.add(spec[0])
    upright_landmarks = profile.get("upright_landmarks")
    if upright_landmarks:
        profile_bone_names.update(upright_landmarks)

    canon_map: Dict[str, str] = {}
    raw_by_canon: Dict[str, str] = {}
    parent_map: Dict[str, Optional[str]] = {}
    pos_basis: Dict[str, Tuple[float, float, float]] = {}

    pose_bones = getattr(getattr(arm_eval, "pose", None), "bones", None)

    for db in data_bones:
        bname = db.name
        cname = bname if bname in profile_bone_names else _remap_bone_name(bname, all_raw_names)
        canon_map[bname] = cname
        if cname not in raw_by_canon or bname == cname:
            raw_by_canon[cname] = bname

        db_parent = getattr(db, "parent", None)
        if db_parent is not None:
            parent_map[bname] = db_parent.name
        elif pose_bones is not None:
            pb = pose_bones.get(bname)
            pb_parent = getattr(pb, "parent", None) if pb is not None else None
            parent_map[bname] = pb_parent.name if pb_parent is not None else None
        else:
            parent_map[bname] = None

        mat_local = getattr(db, "matrix_local", None)
        if mat_local is not None:
            loc = mat_local.to_translation()
            scaled = (float(loc.x) * sx, float(loc.y) * sy, float(loc.z) * sz)
            pos_basis[bname] = _quat_rotate_vec(q_basis, scaled)

    rest_to_upright_q = identity
    if resolved_calib is None and upright_landmarks is not None and len(upright_landmarks) == 4:
        pelvis_raw = raw_by_canon.get(upright_landmarks[0])
        head_raw = raw_by_canon.get(upright_landmarks[1])
        l_sh_raw = raw_by_canon.get(upright_landmarks[2])
        r_sh_raw = raw_by_canon.get(upright_landmarks[3])
        if (
            pelvis_raw in pos_basis
            and head_raw in pos_basis
            and l_sh_raw in pos_basis
            and r_sh_raw in pos_basis
        ):
            rest_to_upright_q = compute_rest_to_upright_quat(
                pos_basis[pelvis_raw],
                pos_basis[head_raw],
                pos_basis[l_sh_raw],
                pos_basis[r_sh_raw],
            )

    if rest_to_upright_q != identity:
        pos_upright = {
            bname: _quat_rotate_vec(rest_to_upright_q, pos)
            for bname, pos in pos_basis.items()
        }
    else:
        pos_upright = pos_basis

    r_tpose = compute_source_tpose_rest_corrections(
        rest_positions_upright=pos_upright,
        parent_map=parent_map,
        canonical_name_map=canon_map,
        rig_profile=profile,
        calibration=resolved_calib,
    )
    return rest_to_upright_q, r_tpose


def _sample_pose_bone_canonical_delta(
    pbone: Any,
    wants_trans: bool,
    arm_q: Tuple[float, float, float, float],
    arm_scale: Tuple[float, float, float],
    rest_to_upright_q: Tuple[float, float, float, float] = (0.0, 0.0, 0.0, 1.0),
    r_tpose_by_bone: Optional[Dict[str, Tuple[float, float, float, float]]] = None,
    calibration: Optional[Dict[str, Any]] = None,
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float, float]]:
    """Sample a Blender pose bone's canonical `z_up_rh` translation and T-pose-normalized local delta quaternion.

    When `calibration` is provided and `r_tpose_by_bone` is omitted, derives exact swing+roll
    `retarget_obj_rot * inv(rest_obj_rot)` rest corrections directly from `calibration`.
    """
    identity = (0.0, 0.0, 0.0, 1.0)
    if r_tpose_by_bone is None and calibration is not None:
        r_tpose_by_bone = compute_calibrated_tpose_rest_corrections(calibration)
    local_mat = (
        pbone.parent.matrix.inverted() @ pbone.matrix
        if pbone.parent is not None
        else pbone.matrix
    )
    rest_bone = getattr(pbone, "bone", None)
    rest_mat = getattr(rest_bone, "matrix_local", None) if rest_bone is not None else None
    parent_rest = (
        getattr(getattr(pbone.parent, "bone", None), "matrix_local", None)
        if pbone.parent is not None
        else None
    )
    if rest_mat is not None:
        rest_local_mat = (
            parent_rest.inverted() @ rest_mat
            if parent_rest is not None
            else rest_mat
        )
        p_rest_q = (
            _quat_obj_to_xyzw(parent_rest.to_quaternion())
            if parent_rest is not None
            else identity
        )
        if wants_trans:
            loc_delta_local = local_mat.to_translation() - rest_local_mat.to_translation()
            loc_arm = _quat_rotate_vec(
                p_rest_q,
                (float(loc_delta_local.x), float(loc_delta_local.y), float(loc_delta_local.z)),
            )
        else:
            loc_arm = (0.0, 0.0, 0.0)
        # Compute armature-space rest-pose delta quaternion (`IDENTITY` at rest),
        # then fold unapplied armature world basis/scale into canonical Z-up meters.
        local_q = _quat_obj_to_xyzw(local_mat.to_quaternion())
        rest_local_q = _quat_obj_to_xyzw(rest_local_mat.to_quaternion())
        delta_local_q = _quat_normalize(_quat_mul(local_q, _quat_conj(rest_local_q)))
        quat_arm = _quat_normalize(
            _quat_mul(_quat_mul(p_rest_q, delta_local_q), _quat_conj(p_rest_q))
        )
    else:
        if wants_trans:
            loc = local_mat.to_translation()
            loc_arm = (float(loc.x), float(loc.y), float(loc.z))
        else:
            loc_arm = (0.0, 0.0, 0.0)
        quat_arm = _quat_obj_to_xyzw(local_mat.to_quaternion())

    loc_canon, quat_canon = armature_bone_delta_to_canonical(
        loc_arm, quat_arm, arm_q, arm_scale
    )
    if rest_to_upright_q != identity:
        if wants_trans:
            loc_canon = _quat_rotate_vec(rest_to_upright_q, loc_canon)
        quat_canon = _quat_normalize(
            _quat_mul(_quat_mul(rest_to_upright_q, quat_canon), _quat_conj(rest_to_upright_q))
        )
    if rest_mat is not None and r_tpose_by_bone:
        bone_r_tpose = r_tpose_by_bone.get(pbone.name, identity)
        parent_r_tpose = (
            r_tpose_by_bone.get(pbone.parent.name, identity)
            if pbone.parent is not None
            else identity
        )
        quat_canon = apply_tpose_rest_correction_to_local_delta(
            quat_canon, bone_r_tpose, parent_r_tpose
        )
    return loc_canon, quat_canon


def _extract_bclips_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
    fps: int,
    root_bone_name: str = "SKEL_ROOT",
    rig_profile: Optional[Union[str, Dict[str, Any]]] = None,
) -> Dict[str, BclipData]:
    """Sample local canonical + keyed extra bone transforms, SKEL_ROOT deltas, and markers into BclipData.

    Factors `arm_eval.matrix_world` rotation and scale cleanly into both rotations and root/pelvis
    translations so unapplied Mixamo FBX imports (`scale = 0.01`, `rot_x = +90°`) export exact
    Z-up meters, and normalizes A-pose / bent-elbow / splayed-leg source rest skeletons to
    Backlot's Canonical T-Pose Reference. Only root/pelvis bones (`SKEL_ROOT`, `SKEL_Pelvis`) emit
    local translation tracks; all rotational chain bones emit rotations only so height-delta
    retargeting preserves each RAGE ped's native rest bone lengths.
    """
    if not armatures_by_role:
        return {}

    frames = list(range(node.start_frame, max(node.start_frame, node.end_frame) + 1))
    frame_count = len(frames)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))
    translation_bones = set(TRANSLATION_ENABLED_BONES)
    translation_bones.add(root_bone_name)

    selected_bones: Dict[str, List[Tuple[str, int]]] = {}
    bone_canonical_names: Dict[str, Dict[str, str]] = {}
    trans_samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {}
    rot_samples: Dict[str, Dict[str, List[Tuple[float, float, float, float]]]] = {}
    prev_rots: Dict[str, Dict[str, Tuple[float, float, float, float]]] = {}
    root_world: Dict[str, List[Tuple[Tuple[float, float, float], float]]] = {}
    arm_tpose_cache: Dict[
        str, Tuple[Tuple[float, float, float, float], Dict[str, Tuple[float, float, float, float]]]
    ] = {}
    arm_pelvis_mm: Dict[str, int] = {}
    arm_calib_cache: Dict[str, Optional[Dict[str, Any]]] = {}

    for slot, arm_obj in armatures_by_role.items():
        all_raw_names = [db.name for db in arm_obj.data.bones]
        bones_with_ids = _select_bclip_bones_for_armature(arm_obj)
        selected_bones[slot] = bones_with_ids
        cmap = {raw_b: _remap_bone_name(raw_b, all_raw_names) for raw_b, _ in bones_with_ids}
        bone_canonical_names[slot] = cmap
        extra_trans = _resolve_armature_extra_translation_bones(arm_obj, scene=scene)
        arm_calib_cache[slot] = _resolve_armature_calibration(arm_obj, scene=scene)
        trans_samples[slot] = {
            raw_b: []
            for raw_b, _ in bones_with_ids
            if _bone_wants_translation_export(
                arm_obj,
                raw_b,
                cmap[raw_b],
                root_bone_name=root_bone_name,
                extra_translation_bones=extra_trans,
            )
        }
        rot_samples[slot] = {raw_b: [] for raw_b, _ in bones_with_ids}
        prev_rots[slot] = {}
        root_world[slot] = []

    orig_frame = scene.frame_current
    try:
        for frame in frames:
            scene.frame_set(frame)
            depsgraph = (
                bpy.context.evaluated_depsgraph_get()
                if bpy is not None and getattr(bpy, "context", None)
                else None
            )
            if depsgraph is not None:
                depsgraph.update()
            for slot, arm_obj in armatures_by_role.items():
                arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                pose_bones = getattr(arm_eval, "pose", None)
                arm_q, arm_scale = _mat_decompose_quat_scale_xyzw(arm_eval.matrix_world)
                if slot not in arm_tpose_cache:
                    arm_tpose_cache[slot] = _compute_armature_upright_and_tpose_corrections(
                        arm_eval,
                        arm_q,
                        arm_scale,
                        rig_profile=rig_profile,
                        calibration=arm_calib_cache.get(slot),
                        scene=scene,
                    )
                    arm_pelvis_mm[slot] = _compute_armature_pelvis_height_mm(
                        arm_eval,
                        arm_q,
                        arm_scale,
                        rest_to_upright_q=arm_tpose_cache[slot][0],
                        calibration=arm_calib_cache.get(slot),
                    )
                rest_to_upright_q, r_tpose_by_bone = arm_tpose_cache[slot]

                root_pbone = _find_pose_bone_canonical(arm_eval, root_bone_name)
                root_mat = (arm_eval.matrix_world @ root_pbone.matrix) if root_pbone is not None else arm_eval.matrix_world
                rpos = root_mat.to_translation()
                root_rest_mat = (
                    getattr(getattr(root_pbone, "bone", None), "matrix_local", None)
                    if root_pbone is not None
                    else None
                )
                if root_pbone is not None and root_rest_mat is not None:
                    ryaw = extract_root_yaw_rad(
                        arm_q,
                        _quat_obj_to_xyzw(root_pbone.matrix.to_quaternion()),
                        _quat_obj_to_xyzw(root_rest_mat.to_quaternion()),
                    )
                else:
                    ryaw = extract_root_yaw_rad(arm_q)
                root_world[slot].append(((float(rpos.x), float(rpos.y), float(rpos.z)), float(ryaw)))

                for bone_name, _bone_id in selected_bones[slot]:
                    pbone = pose_bones.bones.get(bone_name) if pose_bones is not None else None
                    wants_trans = bone_name in trans_samples[slot]
                    if pbone is not None:
                        loc_canon, quat_canon = _sample_pose_bone_canonical_delta(
                            pbone=pbone,
                            wants_trans=wants_trans,
                            arm_q=arm_q,
                            arm_scale=arm_scale,
                            rest_to_upright_q=rest_to_upright_q,
                            r_tpose_by_bone=r_tpose_by_bone,
                        )
                        prev_q = prev_rots[slot].get(bone_name)
                        if prev_q is not None and _quat_dot(prev_q, quat_canon) < 0.0:
                            quat_canon = (-quat_canon[0], -quat_canon[1], -quat_canon[2], -quat_canon[3])
                        prev_rots[slot][bone_name] = quat_canon
                        if wants_trans:
                            trans_samples[slot][bone_name].append(loc_canon)
                        rot_samples[slot][bone_name].append(quat_canon)
                    else:
                        if wants_trans:
                            trans_samples[slot][bone_name].append((0.0, 0.0, 0.0))
                        rot_samples[slot][bone_name].append((0.0, 0.0, 0.0, 1.0))
    finally:
        scene.frame_set(orig_frame)

    clips: Dict[str, BclipData] = {}
    for slot in armatures_by_role:
        tracks = [
            BclipBoneTrack(
                bone_id=bone_id,
                translations=trans_samples[slot].get(bone_name),
                rotations=rot_samples[slot][bone_name],
            )
            for bone_name, bone_id in selected_bones[slot]
        ]

        pts = root_world[slot]
        root_deltas: List[Tuple[float, float, float, float]] = [(0.0, 0.0, 0.0, 0.0)]
        for (p0, y0), (p1, y1) in zip(pts, pts[1:]):
            dyaw = math.degrees(math.atan2(math.sin(y1 - y0), math.cos(y1 - y0)))
            root_deltas.append((p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2], dyaw))

        clips[slot] = BclipData(
            clip_name=f"{node.id}_{slot}",
            fps=fps,
            frame_count=frame_count,
            duration_ms=duration_ms,
            looping=node.looping,
            additive=False,
            tpose_reference=True,
            source_pelvis_height_mm=arm_pelvis_mm.get(slot, 0),
            tracks=tracks,
            root_motion=root_deltas,
            markers=_collect_bclip_markers(node, slot),
        )
    return clips


def _extract_windows_from_markers(markers: List[Any], nodes: List[NodeData], fps: int) -> None:
    """Pair `win:<kind>:<role>:start[:input_action]` and `win:<kind>:<role>:end` markers into nodes."""
    # Map (kind, role) -> (start_frame, input_action)
    open_windows: Dict[Tuple[str, str], Tuple[int, Optional[str]]] = {}

    for m in markers:
        if not m.name.startswith("win:"):
            continue
        parts = m.name.split(":")
        if len(parts) < 4:
            continue
        kind, role, phase = parts[1].strip(), parts[2].strip(), parts[3].strip().lower()
        if kind not in VALID_WINDOWS:
            continue
        input_action = parts[4].strip() if len(parts) >= 5 and parts[4].strip() else None

        key = (kind, role)
        if phase == "start":
            open_windows[key] = (m.frame, input_action)
        elif phase == "end" and key in open_windows:
            start_frame, start_action = open_windows.pop(key)
            end_frame = m.frame
            if end_frame <= start_frame:
                continue
            for node in nodes:
                if node.start_frame <= start_frame < node.end_frame:
                    clamped_end = min(end_frame, node.end_frame)
                    start_sec = _clamp((start_frame - node.start_frame) / float(fps), 0.0, node.duration_sec)
                    end_sec = _clamp((clamped_end - node.start_frame) / float(fps), 0.0, node.duration_sec)
                    if end_sec > start_sec:
                        node.windows.append(
                            WindowData(
                                kind=kind,
                                role=role,
                                start_sec=round(start_sec, 4),
                                end_sec=round(end_sec, 4),
                                input_action=start_action or input_action,
                            )
                        )
                    break


def _canonical_bone_world_rotation_xyzw(
    arm_eval: Any,
    bone_name: str,
    fallback_root_bone: str = "SKEL_ROOT",
) -> Tuple[float, float, float, float]:
    """Return `bone_name`'s posed canonical Z-up world orientation as `(qx, qy, qz, qw)`."""
    arm_q, _arm_scale = _mat_decompose_quat_scale_xyzw(arm_eval.matrix_world)
    pbone = _find_pose_bone_canonical(arm_eval, bone_name)
    if pbone is None and fallback_root_bone and fallback_root_bone != bone_name:
        pbone = _find_pose_bone_canonical(arm_eval, fallback_root_bone)
    rest_mat = getattr(getattr(pbone, "bone", None), "matrix_local", None) if pbone is not None else None
    if pbone is not None and rest_mat is not None:
        return canonical_bone_world_rotation(
            arm_q,
            _quat_obj_to_xyzw(pbone.matrix.to_quaternion()),
            _quat_obj_to_xyzw(rest_mat.to_quaternion()),
        )
    return canonical_bone_world_rotation(arm_q)


def _canonical_bone_world_rotation(
    arm_eval: Any,
    bone_name: str,
    fallback_root_bone: str = "SKEL_ROOT",
) -> Any:
    """Return `bone_name`'s posed canonical (z_up_rh, -Y forward) world rotation Quaternion."""
    return _make_blender_quat(
        _canonical_bone_world_rotation_xyzw(arm_eval, bone_name, fallback_root_bone=fallback_root_bone)
    )


def _canonical_root_rotation(arm_eval: Any, root_bone_name: str = "SKEL_ROOT") -> Any:
    """Return the target armature's canonical (z_up_rh, -Y forward) root-aligned rotation quaternion."""
    return _canonical_bone_world_rotation(arm_eval, root_bone_name, fallback_root_bone=root_bone_name)


def _compute_ik_pin_offset_local(
    scene: Any,
    pin_obj: Any,
    dst_arm: Optional[Any],
    dst_bone: str,
    sample_frame: int,
    root_bone_name: str = "SKEL_ROOT",
) -> List[float]:
    """Compute IK pin offset in target armature's canonical character-root-aligned frame relative to `dst_bone`."""
    if dst_arm is None:
        return [float(pin_obj.location.x), float(pin_obj.location.y), float(pin_obj.location.z)]

    orig_frame = scene.frame_current
    try:
        scene.frame_set(sample_frame)
        depsgraph = (
            bpy.context.evaluated_depsgraph_get()
            if bpy is not None and getattr(bpy, "context", None)
            else None
        )
        if depsgraph is not None:
            depsgraph.update()

        pin_eval = pin_obj.evaluated_get(depsgraph) if depsgraph is not None else pin_obj
        arm_eval = dst_arm.evaluated_get(depsgraph) if depsgraph is not None else dst_arm

        pin_world_pos = pin_eval.matrix_world.to_translation()
        dst_pbone = _find_pose_bone_canonical(arm_eval, dst_bone)
        if dst_pbone is not None:
            bone_world_pos = (arm_eval.matrix_world @ dst_pbone.matrix).to_translation()
        else:
            bone_world_pos = arm_eval.matrix_world.to_translation()

        canonical_rot_xyzw = _canonical_bone_world_rotation_xyzw(
            arm_eval, root_bone_name, fallback_root_bone=root_bone_name
        )
        delta_world = (
            float(pin_world_pos.x - bone_world_pos.x),
            float(pin_world_pos.y - bone_world_pos.y),
            float(pin_world_pos.z - bone_world_pos.z),
        )
        offset_local = _quat_rotate_vec(_quat_conj(canonical_rot_xyzw), delta_world)
        return [float(offset_local[0]), float(offset_local[1]), float(offset_local[2])]
    finally:
        scene.frame_set(orig_frame)


def _compute_socket_transform_local(
    scene: Any,
    sock_obj: Any,
    parent_arm: Optional[Any],
    parent_bone: str,
    sample_frame: int,
    root_bone_name: str = "SKEL_ROOT",
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float]]:
    """Compute a `SOCKET_*` Empty's `(offset_local, rotation_deg)` relative to `parent_bone`'s
    posed canonical orientation so tilted heads/chests on frame 1 never skew exported socket offsets.
    """
    if parent_arm is None:
        loc = sock_obj.location
        rot_e = getattr(sock_obj, "rotation_euler", None)
        rot_deg = (
            (math.degrees(float(rot_e.x)), math.degrees(float(rot_e.y)), math.degrees(float(rot_e.z)))
            if rot_e is not None
            else (0.0, 0.0, 0.0)
        )
        return ((float(loc.x), float(loc.y), float(loc.z)), rot_deg)

    orig_frame = scene.frame_current
    try:
        scene.frame_set(sample_frame)
        depsgraph = (
            bpy.context.evaluated_depsgraph_get()
            if bpy is not None and getattr(bpy, "context", None)
            else None
        )
        if depsgraph is not None:
            depsgraph.update()

        sock_eval = sock_obj.evaluated_get(depsgraph) if depsgraph is not None else sock_obj
        arm_eval = parent_arm.evaluated_get(depsgraph) if depsgraph is not None else parent_arm

        sock_world_pos = sock_eval.matrix_world.to_translation()
        sock_world_q, _sock_scale = _mat_decompose_quat_scale_xyzw(sock_eval.matrix_world)

        parent_pbone = _find_pose_bone_canonical(arm_eval, parent_bone)
        if parent_pbone is not None:
            bone_world_pos = (arm_eval.matrix_world @ parent_pbone.matrix).to_translation()
        else:
            bone_world_pos = arm_eval.matrix_world.to_translation()

        bone_canon_rot_xyzw = _canonical_bone_world_rotation_xyzw(
            arm_eval, parent_bone, fallback_root_bone=root_bone_name
        )
        return compute_socket_local_transform_pure(
            (float(sock_world_pos.x), float(sock_world_pos.y), float(sock_world_pos.z)),
            sock_world_q,
            (float(bone_world_pos.x), float(bone_world_pos.y), float(bone_world_pos.z)),
            bone_canon_rot_xyzw,
        )
    finally:
        scene.frame_set(orig_frame)


def _sample_contact_anchor_bones_for_node(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
) -> Dict[str, Dict[str, List[Tuple[float, float, float]]]]:
    """Sample world-space positions of non-limb contact-anchor candidate bones across a node."""
    samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {
        slot: {} for slot in armatures_by_role
    }
    if len(armatures_by_role) < 2:
        return samples

    frames = list(range(node.start_frame, max(node.start_frame, node.end_frame) + 1))
    orig_frame = scene.frame_current
    try:
        for frame in frames:
            scene.frame_set(frame)
            depsgraph = (
                bpy.context.evaluated_depsgraph_get()
                if bpy is not None and getattr(bpy, "context", None)
                else None
            )
            if depsgraph is not None:
                depsgraph.update()
            for slot, arm_obj in armatures_by_role.items():
                arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                pose_bones = getattr(arm_eval, "pose", None)
                if pose_bones is None:
                    continue
                for bone_name in CONTACT_ANCHOR_CANDIDATE_BONES:
                    pbone = _find_pose_bone_canonical(arm_eval, bone_name)
                    if pbone is None:
                        continue
                    pos = (arm_eval.matrix_world @ pbone.matrix).to_translation()
                    samples[slot].setdefault(bone_name, []).append(
                        (float(pos.x), float(pos.y), float(pos.z))
                    )
    finally:
        scene.frame_set(orig_frame)
    return samples


def _eval_ik_pin_offset_from_evaluated(
    pin_eval: Any,
    arm_eval: Optional[Any],
    dst_bone: str,
    root_bone_name: str = "SKEL_ROOT",
) -> List[float]:
    if arm_eval is None:
        return [float(pin_eval.location.x), float(pin_eval.location.y), float(pin_eval.location.z)]
    pin_world_pos = pin_eval.matrix_world.to_translation()
    dst_pbone = _find_pose_bone_canonical(arm_eval, dst_bone)
    if dst_pbone is not None:
        bone_world_pos = (arm_eval.matrix_world @ dst_pbone.matrix).to_translation()
    else:
        bone_world_pos = arm_eval.matrix_world.to_translation()
    canonical_rot_xyzw = _canonical_bone_world_rotation_xyzw(
        arm_eval, root_bone_name, fallback_root_bone=root_bone_name
    )
    delta_world = (
        float(pin_world_pos.x - bone_world_pos.x),
        float(pin_world_pos.y - bone_world_pos.y),
        float(pin_world_pos.z - bone_world_pos.z),
    )
    offset_local = _quat_rotate_vec(_quat_conj(canonical_rot_xyzw), delta_world)
    return [float(offset_local[0]), float(offset_local[1]), float(offset_local[2])]


def _eval_socket_transform_from_evaluated(
    sock_eval: Any,
    arm_eval: Optional[Any],
    parent_bone: str,
    root_bone_name: str = "SKEL_ROOT",
) -> Tuple[Tuple[float, float, float], Tuple[float, float, float]]:
    if arm_eval is None:
        loc = sock_eval.location
        rot_e = getattr(sock_eval, "rotation_euler", None)
        rot_deg = (
            (math.degrees(float(rot_e.x)), math.degrees(float(rot_e.y)), math.degrees(float(rot_e.z)))
            if rot_e is not None
            else (0.0, 0.0, 0.0)
        )
        return ((float(loc.x), float(loc.y), float(loc.z)), rot_deg)
    sock_world_pos = sock_eval.matrix_world.to_translation()
    sock_world_q, _sock_scale = _mat_decompose_quat_scale_xyzw(sock_eval.matrix_world)
    parent_pbone = _find_pose_bone_canonical(arm_eval, parent_bone)
    if parent_pbone is not None:
        bone_world_pos = (arm_eval.matrix_world @ parent_pbone.matrix).to_translation()
    else:
        bone_world_pos = arm_eval.matrix_world.to_translation()
    bone_canon_rot_xyzw = _canonical_bone_world_rotation_xyzw(
        arm_eval, parent_bone, fallback_root_bone=root_bone_name
    )
    return compute_socket_local_transform_pure(
        (float(sock_world_pos.x), float(sock_world_pos.y), float(sock_world_pos.z)),
        sock_world_q,
        (float(bone_world_pos.x), float(bone_world_pos.y), float(bone_world_pos.z)),
        bone_canon_rot_xyzw,
    )


def _extract_node_frame_data_single_pass(
    scene: Any,
    armatures_by_role: Dict[str, Any],
    node: NodeData,
    fps: int,
    root_bone_name: str = "SKEL_ROOT",
    collect_contact_anchors: bool = False,
    ik_pin_requests: Optional[List[Tuple[int, Any, Optional[str], Optional[Any], str, Any]]] = None,
    socket_requests: Optional[List[Tuple[int, Any, Optional[str], Optional[Any], str]]] = None,
    rig_profile: Optional[Union[str, Dict[str, Any]]] = None,
) -> Tuple[
    Dict[str, RootMotionMetrics],
    Dict[str, BclipData],
    Dict[str, Dict[str, List[Tuple[float, float, float]]]],
    Dict[int, List[float]],
    Dict[int, Tuple[Tuple[float, float, float], Tuple[float, float, float]]],
]:
    """Evaluate a node's frame range in a SINGLE `scene.frame_set` + `depsgraph.update()` pass,
    extracting root-motion metrics, `.bclip` tracks, optional auto contact-anchor samples,
    IK pin offsets, and socket local transforms without redundant depsgraph re-evaluations.
    """
    frames = list(range(node.start_frame, max(node.start_frame, node.end_frame) + 1))
    frame_count = len(frames)
    duration_ms = max(1, int(round(node.duration_sec * 1000.0)))
    dt = 1.0 / float(max(1, fps))
    translation_bones = set(TRANSLATION_ENABLED_BONES)
    translation_bones.add(root_bone_name)

    selected_bones: Dict[str, List[Tuple[str, int]]] = {}
    trans_samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {}
    rot_samples: Dict[str, Dict[str, List[Tuple[float, float, float, float]]]] = {}
    prev_rots: Dict[str, Dict[str, Tuple[float, float, float, float]]] = {}
    root_world: Dict[str, List[Tuple[Tuple[float, float, float], float]]] = {}
    arm_tpose_cache: Dict[
        str, Tuple[Tuple[float, float, float, float], Dict[str, Tuple[float, float, float, float]]]
    ] = {}
    arm_pelvis_mm: Dict[str, int] = {}
    arm_calib_cache: Dict[str, Optional[Dict[str, Any]]] = {}
    contact_samples: Dict[str, Dict[str, List[Tuple[float, float, float]]]] = {
        slot: {} for slot in armatures_by_role
    }

    for slot, arm_obj in armatures_by_role.items():
        all_raw_names = [db.name for db in arm_obj.data.bones]
        bones_with_ids = _select_bclip_bones_for_armature(arm_obj)
        selected_bones[slot] = bones_with_ids
        cmap = {raw_b: _remap_bone_name(raw_b, all_raw_names) for raw_b, _ in bones_with_ids}
        extra_trans = _resolve_armature_extra_translation_bones(arm_obj, scene=scene)
        arm_calib_cache[slot] = _resolve_armature_calibration(arm_obj, scene=scene)
        trans_samples[slot] = {
            raw_b: []
            for raw_b, _ in bones_with_ids
            if _bone_wants_translation_export(
                arm_obj,
                raw_b,
                cmap[raw_b],
                root_bone_name=root_bone_name,
                extra_translation_bones=extra_trans,
            )
        }
        rot_samples[slot] = {raw_b: [] for raw_b, _ in bones_with_ids}
        prev_rots[slot] = {}
        root_world[slot] = []

    pin_by_frame: Dict[int, List[Tuple[int, Any, Optional[str], Optional[Any], str]]] = {}
    if ik_pin_requests:
        for req_idx, (sf, pin_obj, dst_role, dst_arm, dst_bone, _meta) in enumerate(ik_pin_requests):
            pin_by_frame.setdefault(sf, []).append((req_idx, pin_obj, dst_role, dst_arm, dst_bone))

    sock_by_frame: Dict[int, List[Tuple[int, Any, Optional[str], Optional[Any], str]]] = {}
    if socket_requests:
        for req_idx, (sf, sock_obj, role_hint, parent_arm, parent_bone) in enumerate(socket_requests):
            sock_by_frame.setdefault(sf, []).append((req_idx, sock_obj, role_hint, parent_arm, parent_bone))

    pin_results: Dict[int, List[float]] = {}
    sock_results: Dict[int, Tuple[Tuple[float, float, float], Tuple[float, float, float]]] = {}

    if armatures_by_role or pin_by_frame or sock_by_frame:
        orig_frame = scene.frame_current
        try:
            for frame in frames:
                scene.frame_set(frame)
                depsgraph = (
                    bpy.context.evaluated_depsgraph_get()
                    if bpy is not None and getattr(bpy, "context", None)
                    else None
                )
                if depsgraph is not None:
                    depsgraph.update()

                eval_arms: Dict[str, Any] = {}
                for slot, arm_obj in armatures_by_role.items():
                    arm_eval = arm_obj.evaluated_get(depsgraph) if depsgraph is not None else arm_obj
                    eval_arms[slot] = arm_eval
                    pose_bones = getattr(arm_eval, "pose", None)
                    arm_q, arm_scale = _mat_decompose_quat_scale_xyzw(arm_eval.matrix_world)
                    if slot not in arm_tpose_cache:
                        arm_tpose_cache[slot] = _compute_armature_upright_and_tpose_corrections(
                            arm_eval,
                            arm_q,
                            arm_scale,
                            rig_profile=rig_profile,
                            calibration=arm_calib_cache.get(slot),
                            scene=scene,
                        )
                        arm_pelvis_mm[slot] = _compute_armature_pelvis_height_mm(
                            arm_eval,
                            arm_q,
                            arm_scale,
                            rest_to_upright_q=arm_tpose_cache[slot][0],
                            calibration=arm_calib_cache.get(slot),
                        )
                    rest_to_upright_q, r_tpose_by_bone = arm_tpose_cache[slot]

                    root_pbone = _find_pose_bone_canonical(arm_eval, root_bone_name)
                    root_mat = (
                        (arm_eval.matrix_world @ root_pbone.matrix)
                        if root_pbone is not None
                        else arm_eval.matrix_world
                    )
                    rpos = root_mat.to_translation()
                    root_rest_mat = (
                        getattr(getattr(root_pbone, "bone", None), "matrix_local", None)
                        if root_pbone is not None
                        else None
                    )
                    if root_pbone is not None and root_rest_mat is not None:
                        ryaw = extract_root_yaw_rad(
                            arm_q,
                            _quat_obj_to_xyzw(root_pbone.matrix.to_quaternion()),
                            _quat_obj_to_xyzw(root_rest_mat.to_quaternion()),
                        )
                    else:
                        ryaw = extract_root_yaw_rad(arm_q)
                    root_world[slot].append(((float(rpos.x), float(rpos.y), float(rpos.z)), float(ryaw)))

                    if collect_contact_anchors and pose_bones is not None:
                        for cbone in CONTACT_ANCHOR_CANDIDATE_BONES:
                            cpb = _find_pose_bone_canonical(arm_eval, cbone)
                            if cpb is not None:
                                cpos = (arm_eval.matrix_world @ cpb.matrix).to_translation()
                                contact_samples[slot].setdefault(cbone, []).append(
                                    (float(cpos.x), float(cpos.y), float(cpos.z))
                                )

                    for bone_name, _bone_id in selected_bones[slot]:
                        pbone = pose_bones.bones.get(bone_name) if pose_bones is not None else None
                        wants_trans = bone_name in trans_samples[slot]
                        if pbone is not None:
                            loc_canon, quat_canon = _sample_pose_bone_canonical_delta(
                                pbone=pbone,
                                wants_trans=wants_trans,
                                arm_q=arm_q,
                                arm_scale=arm_scale,
                                rest_to_upright_q=rest_to_upright_q,
                                r_tpose_by_bone=r_tpose_by_bone,
                            )
                            prev_q = prev_rots[slot].get(bone_name)
                            if prev_q is not None and _quat_dot(prev_q, quat_canon) < 0.0:
                                quat_canon = (-quat_canon[0], -quat_canon[1], -quat_canon[2], -quat_canon[3])
                            prev_rots[slot][bone_name] = quat_canon
                            if wants_trans:
                                trans_samples[slot][bone_name].append(loc_canon)
                            rot_samples[slot][bone_name].append(quat_canon)
                        else:
                            if wants_trans:
                                trans_samples[slot][bone_name].append((0.0, 0.0, 0.0))
                            rot_samples[slot][bone_name].append((0.0, 0.0, 0.0, 1.0))

                for req_idx, pin_obj, dst_role, dst_arm, dst_bone in pin_by_frame.get(frame, ()):
                    pin_eval = pin_obj.evaluated_get(depsgraph) if depsgraph is not None else pin_obj
                    arm_eval = (
                        eval_arms.get(dst_role)
                        if (dst_role is not None and dst_role in eval_arms)
                        else (dst_arm.evaluated_get(depsgraph) if (dst_arm is not None and depsgraph is not None) else dst_arm)
                    )
                    pin_results[req_idx] = _eval_ik_pin_offset_from_evaluated(
                        pin_eval, arm_eval, dst_bone, root_bone_name=root_bone_name
                    )

                for req_idx, sock_obj, role_hint, parent_arm, parent_bone in sock_by_frame.get(frame, ()):
                    sock_eval = sock_obj.evaluated_get(depsgraph) if depsgraph is not None else sock_obj
                    arm_eval = (
                        eval_arms.get(role_hint)
                        if (role_hint is not None and role_hint in eval_arms)
                        else (parent_arm.evaluated_get(depsgraph) if (parent_arm is not None and depsgraph is not None) else parent_arm)
                    )
                    sock_results[req_idx] = _eval_socket_transform_from_evaluated(
                        sock_eval, arm_eval, parent_bone, root_bone_name=root_bone_name
                    )
        finally:
            scene.frame_set(orig_frame)

    root_metrics: Dict[str, RootMotionMetrics] = {}
    clips: Dict[str, BclipData] = {}
    for slot in armatures_by_role:
        pts = root_world[slot]
        if len(pts) < 2 or node.end_frame <= node.start_frame:
            root_metrics[slot] = RootMotionMetrics(bone=root_bone_name)
        else:
            p0, yaw0 = pts[0]
            p1, yaw1 = pts[-1]
            disp = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]]
            total_horiz = 0.0
            peak_speed = 0.0
            for (a, _), (b, _) in zip(pts, pts[1:]):
                step_horiz = math.hypot(b[0] - a[0], b[1] - a[1])
                total_horiz += step_horiz
                peak_speed = max(peak_speed, step_horiz / dt)
            avg_speed = total_horiz / max(node.duration_sec, 1e-6)
            yaw_delta = math.degrees(math.atan2(math.sin(yaw1 - yaw0), math.cos(yaw1 - yaw0)))
            root_metrics[slot] = RootMotionMetrics(
                bone=root_bone_name,
                displacement_m=disp,
                horizontal_distance_m=total_horiz,
                avg_speed_mps=avg_speed,
                peak_speed_mps=peak_speed,
                yaw_delta_deg=yaw_delta,
            )

        if pts:
            origin, yaw = pts[0]
            root_metrics[slot].start_world = (*origin, math.degrees(yaw))

        tracks = [
            BclipBoneTrack(
                bone_id=bone_id,
                translations=trans_samples[slot].get(bone_name),
                rotations=rot_samples[slot][bone_name],
            )
            for bone_name, bone_id in selected_bones[slot]
        ]
        root_deltas: List[Tuple[float, float, float, float]] = [(0.0, 0.0, 0.0, 0.0)]
        for (p0, y0), (p1, y1) in zip(pts, pts[1:]):
            dyaw = math.degrees(math.atan2(math.sin(y1 - y0), math.cos(y1 - y0)))
            root_deltas.append((p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2], dyaw))
        clips[slot] = BclipData(
            clip_name=f"{node.id}_{slot}",
            fps=fps,
            frame_count=frame_count,
            duration_ms=duration_ms,
            looping=node.looping,
            additive=False,
            tpose_reference=True,
            source_pelvis_height_mm=arm_pelvis_mm.get(slot, 0),
            tracks=tracks,
            root_motion=root_deltas,
            markers=_collect_bclip_markers(node, slot),
        )

    return root_metrics, clips, contact_samples, pin_results, sock_results


def _select_paired_take(
    arms: Iterable[Any], initiator: str, target: str, take: str
) -> Tuple[Dict[str, Any], int, int]:
    """Resolve both GLB armatures by exact object name and bind the imported NLA slots."""
    arms = list(arms)
    if not initiator or not target or initiator == target or not take:
        candidates = {
            arm.name: sorted(track.name for track in arm.animation_data.nla_tracks) if arm.animation_data else []
            for arm in sorted(arms, key=lambda arm: arm.name)
        }
        raise ValueError(f"Specify two distinct armatures and one shared GLB take. Available tracks by armature: {candidates}")
    selected = {}
    bindings = {}
    ranges = []
    for role, name in (("initiator", initiator), ("target", target)):
        matches = [arm for arm in arms if arm.name == name]
        if len(matches) != 1:
            raise ValueError(f"Expected one armature '{name}', found {sorted(a.name for a in arms)}")
        obj = selected[role] = matches[0]
        # Animated parent empties can contribute to the world root transform.
        while obj is not None and obj.name not in bindings:
            anim = obj.animation_data
            tracks = list(anim.nla_tracks) if anim else []
            if tracks or obj is selected[role] or (anim and anim.action):
                matching = [track for track in tracks if track.name == take]
                if len(matching) != 1 or len(matching[0].strips) != 1:
                    raise ValueError(f"Expected one take '{take}' on '{obj.name}', found {sorted(t.name for t in tracks)}")
                strip = matching[0].strips[0]
                if strip.action is None:
                    raise ValueError(f"Missing action for take '{take}' on '{obj.name}'")
                bindings[obj.name] = (obj, strip)
                ranges.append(tuple(strip.action.frame_range))
            obj = obj.parent

    for obj, strip in bindings.values():
        anim = obj.animation_data
        anim.action = None
        # Reset channels that the previously active take keyed but this take omits.
        if hasattr(obj, "gltf2_animation_rest"):
            obj.matrix_basis = obj.gltf2_animation_rest
        if getattr(obj, "pose", None):
            for bone in obj.pose.bones:
                bone.matrix_basis = bone.matrix_basis.Identity(4)
        anim.action = strip.action
        if hasattr(strip, "action_slot"):
            anim.action_slot = strip.action_slot
    return selected, math.floor(min(r[0] for r in ranges)), math.ceil(max(r[1] for r in ranges))


def _paired_quick_pack(
    scene: Any, arms: Iterable[Any], initiator: str, target: str, take: str, stem: str, pack_id: str
) -> SceneExportData:
    selected, start, end = _select_paired_take(arms, initiator, target, take)
    fps = int(scene.render.fps)
    if end <= start or fps <= 0:
        raise ValueError("Paired take requires a positive duration and sample rate")
    slug = re.sub(r"[^a-z0-9_]+", "_", stem.lower()).strip("_") or "paired_clip"
    node = NodeData(id=slug, start_frame=start, end_frame=end, duration_sec=(end - start) / fps)
    node.root_motion, node.bclips, _, _, _ = _extract_node_frame_data_single_pass(
        scene=scene, armatures_by_role=selected, node=node, fps=fps
    )
    # Bclip root motion is differential. Keep initial spacing separate so the first
    # sample stays zero and replay never turns static staging into a velocity spike.
    origin = node.root_motion["initiator"].start_world
    roles = []
    roots = {}
    for role, arm in selected.items():
        root = node.root_motion[role].start_world
        if not root or not origin or not all(math.isfinite(x) for x in root):
            raise ValueError(f"Missing or invalid initial root for {role}")
        roots[role] = {
            "armature": arm.name,
            "offset_world_m": [root[i] - origin[i] for i in range(3)],
            "yaw_world_deg": root[3],
        }
        names = [bone.name for bone in arm.data.bones]
        roles.append(RoleData(
            slot=role, anim_dict=f"backlot@quickpack@{slug}",
            bones=[_remap_bone_name(name, names) for name in names],
        ))
    return SceneExportData(
        pack_id=_sanitize_body_id(pack_id or f"quickpack.{slug.replace('_', '-')}"),
        pack_name=f"Quick Pack ({stem})", pack_version="0.1.0", scene_id=slug, display_name=stem,
        fps=fps, unit_scale=float(scene.unit_settings.scale_length), roles=roles, nodes=[node],
        paired_take={"take": take, "origin": "initiator", "initial_roots": roots},
    )


def extract_from_blender_scene(scene: Any) -> SceneExportData:
    """Extract Backlot roles, sockets, timeline markers, IKPIN_* curves, and SKEL_ROOT motion from Blender
    using a unified single-pass frame evaluator per node.
    """
    fps = int(scene.render.fps)
    unit_scale = float(scene.unit_settings.scale_length)

    roles: List[RoleData] = []
    armatures_by_role: Dict[str, Any] = {}
    role_by_arm_id: Dict[int, str] = {}
    for obj in scene.objects:
        if obj.type == "ARMATURE" and "backlot_role" in obj:
            slot = str(obj["backlot_role"])
            roles.append(
                RoleData(
                    slot=slot,
                    anim_dict=str(obj.get("backlot_anim_dict", f"custom@{scene.name.lower()}")),
                    bone_mask=str(obj.get("backlot_bone_mask", "full_body_locomotion")),
                    allow_pelvis_compensation=bool(obj.get("backlot_allow_pelvis_comp", True)),
                    max_knee_flex_deg=float(obj.get("backlot_max_knee_flex_deg", 48.0)),
                    bones=[b.name for b in obj.data.bones],
                )
            )
            armatures_by_role[slot] = obj
            role_by_arm_id[id(obj)] = slot

    # Parse `node:<id>:<posture_in>-><posture_out>[:loop]` timeline markers.
    markers = sorted(scene.timeline_markers, key=lambda m: m.frame)
    node_markers = [m for m in markers if m.name.startswith("node:")]
    nodes: List[NodeData] = []
    if not node_markers:
        dur = max(1, scene.frame_end - scene.frame_start) / float(fps)
        nodes.append(
            NodeData(
                id="main_loop",
                start_frame=scene.frame_start,
                end_frame=scene.frame_end,
                duration_sec=dur,
                looping=True,
            )
        )
    else:
        for idx, m in enumerate(node_markers):
            parts = m.name.split(":")
            nid = parts[1]
            p_in, p_out = "standing", "standing"
            if len(parts) >= 3 and "->" in parts[2]:
                p_in, p_out = [p.strip() for p in parts[2].split("->", 1)]
            looping = any(p == "loop" for p in parts[3:])
            end_f = node_markers[idx + 1].frame if idx + 1 < len(node_markers) else scene.frame_end
            dur = max(1, end_f - m.frame) / float(fps)
            nodes.append(
                NodeData(
                    id=nid,
                    start_frame=m.frame,
                    end_frame=end_f,
                    duration_sec=dur,
                    looping=looping,
                    posture_in=p_in,
                    posture_out=p_out,
                )
            )

    # Parse `win:<hit|parry|branch_input>:<role>:<start|end>[:input_action]` markers.
    _extract_windows_from_markers(markers, nodes, fps)

    # Parse `kf:<kind>:<role>:<k=v,...>` and `kf:garment_state:<role>:<slot>:<state>` markers into matching nodes.
    for m in markers:
        if m.name.startswith("kf:"):
            for node in nodes:
                if node.start_frame <= m.frame <= node.end_frame:
                    parsed_kf = parse_keyframe_marker(
                        m.name,
                        time_sec=(m.frame - node.start_frame) / float(fps),
                    )
                    if parsed_kf is not None:
                        node.keyframes.append(parsed_kf)
                    break

    # Parse `anchor:<kind>:...` markers (presets and `bone_to_bone`) into matching nodes.
    for m in markers:
        if m.name.startswith("anchor:"):
            parsed_anchor = parse_contact_anchor_marker(m.name)
            if parsed_anchor is not None:
                for node in nodes:
                    if node.start_frame <= m.frame <= node.end_frame:
                        node.contact_anchor = parsed_anchor
                        break

    # Optional scene/armature custom property fallback for `contact_anchor`.
    fallback_anchor: Optional[ContactAnchorData] = None
    scene_anchor_raw = scene.get("backlot_contact_anchor", None)
    if scene_anchor_raw is not None:
        fallback_anchor = parse_contact_anchor_marker(str(scene_anchor_raw))
    if fallback_anchor is None:
        for slot, arm_obj in armatures_by_role.items():
            arm_anchor_raw = arm_obj.get("backlot_contact_anchor", None)
            if arm_anchor_raw is not None:
                fallback_anchor = parse_contact_anchor_marker(str(arm_anchor_raw), default_source_role=slot)
                if fallback_anchor is not None:
                    break
    if fallback_anchor is not None:
        for node in nodes:
            if node.contact_anchor is None:
                node.contact_anchor = ContactAnchorData(
                    source_role=fallback_anchor.source_role,
                    target_role=fallback_anchor.target_role,
                    kind=fallback_anchor.kind,
                    offset_local=list(fallback_anchor.offset_local),
                    source_bone=fallback_anchor.source_bone,
                    target_bone=fallback_anchor.target_bone,
                )

    # Prepare socket extraction specs (evaluated on node[0].start_frame inside the single pass).
    socket_specs: List[Tuple[Any, Optional[str], Optional[Any], str, str]] = []
    seen_sockets: Set[str] = set()
    socket_sample_frame = nodes[0].start_frame if nodes else int(scene.frame_current)
    for obj in scene.objects:
        if obj.type != "EMPTY":
            continue
        sock_name = parse_socket_empty_name(obj.name)
        if sock_name is None or sock_name in seen_sockets:
            continue

        parent_bone = ""
        if getattr(obj, "parent_type", None) == "BONE" and getattr(obj, "parent_bone", ""):
            parent_bone = str(obj.parent_bone).strip()
        if not parent_bone:
            parent_bone = str(obj.get("backlot_parent_bone", "")).strip()
        if not parent_bone:
            continue

        parent_arm = None
        if getattr(obj, "parent", None) is not None and getattr(obj.parent, "type", None) == "ARMATURE":
            parent_arm = obj.parent
        else:
            role_hint = str(obj.get("backlot_target_role", "")).strip()
            if role_hint and role_hint in armatures_by_role:
                parent_arm = armatures_by_role[role_hint]
            else:
                for arm_obj in armatures_by_role.values():
                    if parent_bone in arm_obj.data.bones or _find_pose_bone_canonical(arm_obj, parent_bone) is not None:
                        parent_arm = arm_obj
                        break

        role_key = role_by_arm_id.get(id(parent_arm)) if parent_arm is not None else None
        socket_specs.append((obj, role_key, parent_arm, parent_bone, sock_name))
        seen_sockets.add(sock_name)

    # Prepare per-node IKPIN_* sample requests (evaluated at each pin's peak frame inside the single pass).
    node_pin_requests: List[List[Tuple[int, Any, Optional[str], Optional[Any], str, Tuple[str, str, str, str, List[List[float]]]]]] = [
        [] for _ in nodes
    ]
    for obj in scene.objects:
        if obj.type != "EMPTY":
            continue
        match = _IK_PIN_NAME_RE.match(obj.name)
        if not match:
            continue
        src_role, limb, dst_role, dst_bone = match.groups()
        dst_arm = armatures_by_role.get(dst_role)
        for n_idx, node in enumerate(nodes):
            curve = _sample_ik_weight_curve(obj, node.start_frame, node.end_frame, fps, node.duration_sec)
            max_w = max((w for _, w in curve), default=0.0)
            if max_w <= 1e-4:
                continue
            best_t, _ = max(curve, key=lambda pt: pt[1])
            sample_frame = max(
                node.start_frame,
                min(node.end_frame, int(round(node.start_frame + best_t * fps))),
            )
            node_pin_requests[n_idx].append(
                (sample_frame, obj, dst_role, dst_arm, dst_bone, (src_role, limb, dst_role, dst_bone, curve))
            )

    auto_contact_enabled = bool(scene.get("backlot_auto_contact_anchor", False)) and len(armatures_by_role) >= 2
    auto_threshold = float(scene.get("backlot_auto_contact_anchor_threshold_m", 0.22))

    # Unified single-pass frame evaluation per node (1x scene.frame_set + depsgraph.update per frame).
    socket_transforms: Dict[int, Tuple[Tuple[float, float, float], Tuple[float, float, float]]] = {}
    for n_idx, node in enumerate(nodes):
        sock_reqs = (
            [(socket_sample_frame, obj, role_key, p_arm, p_bone) for obj, role_key, p_arm, p_bone, _ in socket_specs]
            if n_idx == 0 and socket_specs
            else None
        )
        collect_anchors = auto_contact_enabled and node.contact_anchor is None
        rm, bclips, contact_samples, pin_res, sock_res = _extract_node_frame_data_single_pass(
            scene=scene,
            armatures_by_role=armatures_by_role,
            node=node,
            fps=fps,
            collect_contact_anchors=collect_anchors,
            ik_pin_requests=node_pin_requests[n_idx] or None,
            socket_requests=sock_reqs,
        )
        node.root_motion = rm
        node.bclips = bclips
        if collect_anchors:
            suggested = detect_closest_contact_anchor_bones(contact_samples, threshold_m=auto_threshold)
            if suggested is not None:
                node.contact_anchor = suggested
        for req_idx, (_sf, _obj, _dr, _da, _db, (src_role, limb, dst_role, dst_bone, curve)) in enumerate(
            node_pin_requests[n_idx]
        ):
            off = pin_res.get(req_idx, [0.0, 0.0, 0.0])
            node.ik_pins.append(
                IkPinData(
                    source_role=src_role,
                    limb=limb,
                    target_role=dst_role,
                    target_bone=dst_bone,
                    offset_local=off,
                    weight_curve=curve,
                )
            )
        if n_idx == 0:
            socket_transforms = sock_res

    sockets: List[SocketData] = []
    for s_idx, (obj, _role_key, parent_arm, parent_bone, sock_name) in enumerate(socket_specs):
        if s_idx in socket_transforms:
            off_local, rot_deg = socket_transforms[s_idx]
        else:
            off_local, rot_deg = _compute_socket_transform_local(
                scene, obj, parent_arm, parent_bone, socket_sample_frame
            )
        arm_bone_names = (
            [b.name for b in parent_arm.data.bones]
            if parent_arm is not None and getattr(parent_arm, "data", None) is not None
            else None
        )
        exported_parent_bone = _remap_bone_name(parent_bone, arm_bone_names)
        raw_proxy = str(obj.get("backlot_proxy_part", "")).strip().lower()
        proxy_part = raw_proxy if (raw_proxy and raw_proxy != "auto" and raw_proxy in VALID_PROXY_PARTS) else None

        raw_kind = str(obj.get("backlot_socket_kind", "point")).strip().lower() or "point"
        sock_kind = raw_kind if raw_kind in VALID_SOCKET_KINDS else "point"

        def _sock_prop(prop_name: str) -> Any:
            val = obj.get(prop_name, None)
            if val is None:
                val = obj.get(f"backlot_{prop_name}", None)
            return val

        def _opt_float(prop_name: str) -> Optional[float]:
            val = _sock_prop(prop_name)
            if val is None or val == "":
                return None
            return float(val)

        def _opt_str_list(prop_name: str) -> Optional[List[str]]:
            val = _sock_prop(prop_name)
            if val is None:
                return None
            if isinstance(val, str):
                items = [s.strip() for s in val.split(",") if s.strip()]
                return items or None
            try:
                items = [str(s).strip() for s in val if str(s).strip()]
                return items or None
            except TypeError:
                return None

        def _opt_float_list(prop_name: str) -> Optional[List[float]]:
            val = _sock_prop(prop_name)
            if val is None:
                return None
            if isinstance(val, str):
                items = [float(s.strip()) for s in val.split(",") if s.strip()]
                return items or None
            try:
                items = [float(v) for v in val]
                return items or None
            except TypeError:
                return None

        raw_bend = _sock_prop("curve_bend_deg")
        curve_bend: Optional[Tuple[float, float]] = None
        if raw_bend is not None and raw_bend != "":
            if isinstance(raw_bend, (int, float)):
                curve_bend = (float(raw_bend), 0.0)
            else:
                bend_vals = _opt_float_list("curve_bend_deg")
                if bend_vals:
                    curve_bend = (
                        bend_vals[0],
                        bend_vals[1] if len(bend_vals) > 1 else 0.0,
                    )

        raw_patch = _opt_float_list("patch_radii_m")
        patch_radii: Optional[Tuple[float, float, float]] = None
        if raw_patch is not None and len(raw_patch) >= 2:
            r2 = raw_patch[2] if len(raw_patch) >= 3 else min(raw_patch[0], raw_patch[1])
            patch_radii = (raw_patch[0], raw_patch[1], r2)
        raw_sdf = _sock_prop("sdf_path")
        sdf_path = str(raw_sdf).strip() if raw_sdf is not None and str(raw_sdf).strip() else None
        raw_landmark = _sock_prop("anchor_landmark")
        anchor_landmark = (
            str(raw_landmark).strip().lower()
            if raw_landmark is not None and str(raw_landmark).strip()
            else None
        )
        raw_grasp = _sock_prop("grasp_archetype")
        grasp_archetype = normalize_grasp_archetype(raw_grasp)
        if grasp_archetype is None and raw_grasp is not None and str(raw_grasp).strip():
            # Preserve the invalid raw token so `validate_scene_export` reports it instead of silently dropping it.
            grasp_archetype = str(raw_grasp).strip().lower()
        raw_keep_out = _opt_float_list("keep_out_normal_local")
        keep_out_normal: Optional[Tuple[float, float, float]] = (
            (raw_keep_out[0], raw_keep_out[1], raw_keep_out[2])
            if raw_keep_out is not None and len(raw_keep_out) >= 3
            else None
        )
        raw_contact_arch = _sock_prop("contact_archetype")
        contact_archetype = (
            str(raw_contact_arch).strip().lower()
            if raw_contact_arch is not None and str(raw_contact_arch).strip()
            else None
        )
        raw_st_prof = _sock_prop("soft_tissue_profile")
        soft_tissue_profile = (
            str(raw_st_prof).strip()
            if raw_st_prof is not None and str(raw_st_prof).strip()
            else None
        )
        sockets.append(
            SocketData(
                name=sock_name,
                parent_bone=exported_parent_bone,
                offset_local=off_local,
                rotation_deg=rot_deg,
                proxy_part=proxy_part,
                kind=sock_kind,
                entry_radius_m=_opt_float("entry_radius_m"),
                entry_radius_x_m=_opt_float("entry_radius_x_m"),
                entry_radius_z_m=_opt_float("entry_radius_z_m"),
                funnel_depth_m=_opt_float("funnel_depth_m"),
                funnel_flare_ratio=_opt_float("funnel_flare_ratio"),
                keep_out_normal_local=keep_out_normal,
                keep_out_clearance_m=_opt_float("keep_out_clearance_m"),
                entry_yield_threshold=_opt_float("entry_yield_threshold"),
                min_depth_m=_opt_float("min_depth_m"),
                max_depth_m=_opt_float("max_depth_m"),
                curve_bend_deg=curve_bend,
                chain_bones=_opt_str_list("chain_bones"),
                segment_radii_m=_opt_float_list("segment_radii_m"),
                max_bend_per_joint_deg=_opt_float("max_bend_per_joint_deg"),
                patch_radii_m=patch_radii,
                compliance=_opt_float("compliance"),
                max_squish_mm=_opt_float("max_squish_mm"),
                sdf_path=sdf_path,
                anchor_landmark=anchor_landmark,
                grasp_archetype=grasp_archetype,
                contact_archetype=contact_archetype,
                soft_tissue_profile=soft_tissue_profile,
            )
        )

    capture_raw = scene.get("backlot_capture_radius_m", None)
    capture_radius = float(capture_raw) if capture_raw is not None else None

    return SceneExportData(
        pack_id=str(scene.get("backlot_pack_id", "custom.blender-pack")),
        pack_name=str(scene.get("backlot_pack_name", scene.name)),
        pack_version=str(scene.get("backlot_pack_version", "0.1.0")),
        scene_id=re.sub(r"[^a-z0-9_]+", "_", scene.name.lower()).strip("_") or "blender_scene",
        display_name=scene.name,
        fps=fps,
        unit_scale=unit_scale,
        roles=roles,
        nodes=nodes,
        sockets=sockets,
        capture_radius_m=capture_radius,
        move_speed=str(scene.get("backlot_move_speed", "walk")),
        max_slope_deg=float(scene.get("backlot_max_slope_deg", 15.0)),
        visibility_tags=_parse_csv_list(scene.get("backlot_visibility_tags"), []),
        allowed_anchors=_parse_csv_list(scene.get("backlot_allowed_anchors"), ["open_ground"]),
    )


def compute_pelvis_height_scale(
    src_pelvis_z_m: Optional[float],
    dst_pelvis_z_m: Optional[float],
) -> float:
    """Compute proportional pelvis translation scale factor (`dst / src`, clamped to `0.65..=1.45`).

    Mirrors `bclip::scale_pelvis_translation_for_metrics` so retargeted Rigify/Mixamo/DAZ/Cascadeur
    animations transfer cleanly onto calibrated `rage9_biped_v1` rigs of differing stature.
    """
    if src_pelvis_z_m is None or dst_pelvis_z_m is None:
        return 1.0
    try:
        src = float(src_pelvis_z_m)
        dst = float(dst_pelvis_z_m)
    except (TypeError, ValueError):
        return 1.0
    if not (math.isfinite(src) and math.isfinite(dst)) or src <= 0.10 or dst <= 0.10:
        return 1.0
    return _clamp(dst / src, 0.65, 1.45)


def send_live_ipc_request(
    request_dict: Dict[str, Any],
    host: str = DEFAULT_LIVE_IPC_HOST,
    port: int = DEFAULT_LIVE_IPC_PORT,
    timeout_sec: float = DEFAULT_LIVE_IPC_TIMEOUT_SEC,
    max_response_bytes: int = 8 * 1024 * 1024,
) -> Dict[str, Any]:
    """Send a newline-delimited JSON-RPC request to the live Backlot Studio IPC server (`127.0.0.1:7879`)."""
    payload = (json.dumps(request_dict, separators=(",", ":")) + "\n").encode("utf-8")
    try:
        with socket.create_connection((host, int(port)), timeout=float(timeout_sec)) as sock:
            sock.settimeout(float(timeout_sec))
            sock.sendall(payload)
            chunks: List[bytes] = []
            total = 0
            while total < max_response_bytes:
                chunk = sock.recv(65536)
                if not chunk:
                    break
                chunks.append(chunk)
                total += len(chunk)
                if b"\n" in chunk:
                    break
    except (OSError, socket.timeout) as exc:
        raise ConnectionError(
            f"Backlot live bridge offline at {host}:{port} ({exc}). "
            f"Start the game with Backlot.asi attached or load an existing rig_calibration.json."
        ) from exc

    raw = b"".join(chunks).decode("utf-8", errors="replace").strip()
    if not raw:
        raise ConnectionError(f"Backlot live bridge at {host}:{port} closed connection without a response")
    line = raw.splitlines()[0].strip()
    try:
        decoded = json.loads(line)
    except json.JSONDecodeError as exc:
        raise ValueError(f"Malformed JSON from live IPC server at {host}:{port}: {exc}") from exc
    if not isinstance(decoded, dict):
        raise ValueError(f"Expected JSON object from live IPC server, got {type(decoded).__name__}")
    if decoded.get("kind") == "error":
        raise RuntimeError(str(decoded.get("message", "Live IPC returned error")))
    return decoded


def pull_live_rig_calibration(
    host: str = DEFAULT_LIVE_IPC_HOST,
    port: int = DEFAULT_LIVE_IPC_PORT,
    actor_raw: int = 0,
    prop_models: Optional[Sequence[str]] = None,
    out_path: Optional[Union[str, Path]] = None,
    timeout_sec: float = DEFAULT_LIVE_IPC_TIMEOUT_SEC,
) -> Dict[str, Any]:
    """Pull a live `rig_calibration.json` over TCP JSON-RPC (`ExportRigCalibration`) and optionally write it."""
    resp = send_live_ipc_request(
        {
            "op": "export_rig_calibration",
            "actor_raw": int(actor_raw),
            "prop_models": [str(m) for m in (prop_models or ()) if str(m).strip()],
        },
        host=host,
        port=port,
        timeout_sec=timeout_sec,
    )
    if resp.get("kind") not in (None, "rig_calibration"):
        raise ValueError(f"Unexpected live IPC response kind '{resp.get('kind')}' (expected 'rig_calibration')")
    calib = {k: v for k, v in resp.items() if k != "kind"}
    validate_rig_calibration_dict(calib, source=f"ipc://{host}:{port}")
    if out_path is not None:
        dest = Path(out_path)
        dest.parent.mkdir(parents=True, exist_ok=True)
        tmp = dest.with_suffix(dest.suffix + ".tmp")
        tmp.write_text(json.dumps(calib, indent=2) + "\n", encoding="utf-8")
        os.replace(tmp, dest)
    return calib


def trigger_live_hot_reload(
    host: str = DEFAULT_LIVE_IPC_HOST,
    port: int = DEFAULT_LIVE_IPC_PORT,
    timeout_sec: float = DEFAULT_LIVE_IPC_TIMEOUT_SEC,
) -> Dict[str, Any]:
    """Send `HotReloadPacks` over TCP JSON-RPC to `127.0.0.1:7879` and return the server acknowledgement."""
    resp = send_live_ipc_request(
        {"op": "hot_reload_packs"},
        host=host,
        port=port,
        timeout_sec=timeout_sec,
    )
    return {
        "ok": bool(resp.get("ok", True)),
        "kind": str(resp.get("kind", "action_ack")),
        "message": str(resp.get("message", "Packs hot-reloaded")),
    }


def _hermite_eval_vec3(
    p0: Vec3T,
    m0: Vec3T,
    p1: Vec3T,
    m1: Vec3T,
    t: float,
) -> Vec3T:
    t2 = t * t
    t3 = t2 * t
    h00 = 2.0 * t3 - 3.0 * t2 + 1.0
    h10 = t3 - 2.0 * t2 + t
    h01 = -2.0 * t3 + 3.0 * t2
    h11 = t3 - t2
    return (
        h00 * p0[0] + h10 * m0[0] + h01 * p1[0] + h11 * m1[0],
        h00 * p0[1] + h10 * m0[1] + h01 * p1[1] + h11 * m1[1],
        h00 * p0[2] + h10 * m0[2] + h01 * p1[2] + h11 * m1[2],
    )


def _transform_local_point(
    origin: Vec3T,
    rot_xyzw: QuatT,
    local_pt: Vec3T,
) -> Vec3T:
    r = _quat_rotate_vec(rot_xyzw, local_pt)
    return (origin[0] + r[0], origin[1] + r[1], origin[2] + r[2])


def build_corridor_gizmo_batches(
    gizmo_scene: Dict[str, Any],
    ring_segments: int = 24,
    hermite_steps: int = 12,
) -> List[Dict[str, Any]]:
    """Build lightweight 3D line-segment batches for Blender `gpu` viewport corridor/landmark/prop gizmos.

    Pure Python (zero `bpy`/`gpu` imports) so geometry generation is unit-testable headless.
    `gizmo_scene` keys:
      - `corridors`: list of dicts `{world_pos, world_rot_xyzw, entry_radius_m, entry_radius_x_m,
        entry_radius_z_m, funnel_depth_m, funnel_flare_ratio, min_depth_m, max_depth_m,
        curve_bend_deg, depth_waypoints (list of world pts or {pos, radius_m}),
        keep_out_normal_local, keep_out_clearance_m}`
      - `landmarks`: list of dicts `{name, world_pos, outward_normal}`
      - `prop_previews`: list of dicts `{name, world_pos, world_rot_xyzw, length_m}`
    Returns list of `{"label": str, "color": (r, g, b, a), "vertices": List[Vec3T]}` (`LINES` pairs).
    """
    batches: List[Dict[str, Any]] = []
    segs = max(8, int(ring_segments))

    ellipse_verts: List[Vec3T] = []
    funnel_verts: List[Vec3T] = []
    spline_verts: List[Vec3T] = []
    keepout_verts: List[Vec3T] = []
    landmark_verts: List[Vec3T] = []
    prop_x_verts: List[Vec3T] = []
    prop_y_verts: List[Vec3T] = []
    prop_z_verts: List[Vec3T] = []

    def _add_ring(
        out: List[Vec3T],
        origin: Vec3T,
        rot_q: QuatT,
        y_local: float,
        rx: float,
        rz: float,
    ) -> List[Vec3T]:
        pts: List[Vec3T] = []
        for i in range(segs):
            ang = 2.0 * math.pi * (i / float(segs))
            pts.append(_transform_local_point(origin, rot_q, (rx * math.cos(ang), y_local, rz * math.sin(ang))))
        for i in range(segs):
            out.append(pts[i])
            out.append(pts[(i + 1) % segs])
        return pts

    for corr in gizmo_scene.get("corridors") or []:
        origin = _as_xyz(corr.get("world_pos", (0.0, 0.0, 0.0)))
        rot_q = _quat_normalize(tuple(float(v) for v in corr.get("world_rot_xyzw", (0.0, 0.0, 0.0, 1.0))))  # type: ignore[arg-type]
        base_r = float(corr.get("entry_radius_m") or 0.025)
        rx = float(corr.get("entry_radius_x_m") or base_r)
        rz = float(corr.get("entry_radius_z_m") or base_r)
        rx = max(0.002, rx)
        rz = max(0.002, rz)

        # 1. Elliptical corridor opening ring at y_local = 0
        inner_ring = _add_ring(ellipse_verts, origin, rot_q, 0.0, rx, rz)

        # 2. Flared pre-entry funnel
        f_depth = float(corr.get("funnel_depth_m") or 0.0)
        f_flare = float(corr.get("funnel_flare_ratio") or 1.0)
        if f_depth > 1e-4 and f_flare > 1.0:
            outer_ring = _add_ring(funnel_verts, origin, rot_q, -f_depth, rx * f_flare, rz * f_flare)
            stride = max(1, segs // 8)
            for idx in range(0, segs, stride):
                funnel_verts.append(inner_ring[idx])
                funnel_verts.append(outer_ring[idx])

        # 3. Curved Hermite `depth_waypoints` centerline (or curve_bend_deg synthesis)
        raw_wps = corr.get("depth_waypoints") or []
        wp_pts: List[Vec3T] = []
        wp_radii: List[float] = []
        for wp in raw_wps:
            if isinstance(wp, dict) and "world_pos" in wp:
                wp_pts.append(_as_xyz(wp["world_pos"]))
                wp_radii.append(float(wp.get("radius_m") or min(rx, rz)))
            elif isinstance(wp, (list, tuple)) and len(wp) >= 3:
                wp_pts.append(_as_xyz(wp))
                wp_radii.append(min(rx, rz))
        if len(wp_pts) < 2:
            max_d = float(corr.get("max_depth_m") or 0.12)
            bend = corr.get("curve_bend_deg") or (0.0, 0.0)
            pitch_rad = math.radians(float(bend[0]) if len(bend) > 0 else 0.0)
            yaw_rad = math.radians(float(bend[1]) if len(bend) > 1 else 0.0)
            mid_local = (
                math.sin(yaw_rad * 0.5) * (0.5 * max_d),
                0.5 * max_d,
                math.sin(pitch_rad * 0.5) * (0.5 * max_d),
            )
            end_local = (
                math.sin(yaw_rad) * max_d,
                max_d,
                math.sin(pitch_rad) * max_d,
            )
            wp_pts = [
                origin,
                _transform_local_point(origin, rot_q, mid_local),
                _transform_local_point(origin, rot_q, end_local),
            ]
            wp_radii = [min(rx, rz), min(rx, rz) * 0.9, min(rx, rz) * 0.8]

        # Sample cubic Hermite spline across waypoints using Catmull-Rom tangents
        n_wp = len(wp_pts)
        tangents: List[Vec3T] = []
        for i in range(n_wp):
            p_prev = wp_pts[max(0, i - 1)]
            p_next = wp_pts[min(n_wp - 1, i + 1)]
            scale = 0.5 if (0 < i < n_wp - 1) else 1.0
            tangents.append(
                (
                    (p_next[0] - p_prev[0]) * scale,
                    (p_next[1] - p_prev[1]) * scale,
                    (p_next[2] - p_prev[2]) * scale,
                )
            )
        steps = max(4, int(hermite_steps))
        for i in range(n_wp - 1):
            prev_pt = wp_pts[i]
            for s in range(1, steps + 1):
                cur_pt = _hermite_eval_vec3(wp_pts[i], tangents[i], wp_pts[i + 1], tangents[i + 1], s / float(steps))
                spline_verts.append(prev_pt)
                spline_verts.append(cur_pt)
                prev_pt = cur_pt
            # Intermediate ring at waypoint end
            r_wp = max(0.002, wp_radii[i + 1] if i + 1 < len(wp_radii) else min(rx, rz))
            _add_ring(spline_verts, wp_pts[i + 1], rot_q, 0.0, r_wp, r_wp)

        # 4. Keep-out clearance cone / hyperplane
        ko_norm_raw = corr.get("keep_out_normal_local")
        ko_clear = float(corr.get("keep_out_clearance_m") or 0.0)
        if ko_norm_raw is not None and ko_clear > 1e-4:
            ko_local = _vec3_normalize(_as_xyz(ko_norm_raw))
            if ko_local is not None:
                ko_w = _quat_rotate_vec(rot_q, ko_local)
                tip = (
                    origin[0] + ko_w[0] * ko_clear,
                    origin[1] + ko_w[1] * ko_clear,
                    origin[2] + ko_w[2] * ko_clear,
                )
                keepout_verts.append(origin)
                keepout_verts.append(tip)
                # Build an orthonormal basis perpendicular to ko_w for an 8-rib clearance cone
                ref = (0.0, 0.0, 1.0) if abs(ko_w[2]) < 0.9 else (1.0, 0.0, 0.0)
                u_axis = _vec3_normalize(_vec3_cross(ko_w, ref)) or (1.0, 0.0, 0.0)
                v_axis = _vec3_normalize(_vec3_cross(ko_w, u_axis)) or (0.0, 1.0, 0.0)
                cone_r = max(0.015, ko_clear * 0.75)
                cone_pts: List[Vec3T] = []
                for k in range(8):
                    a = 2.0 * math.pi * (k / 8.0)
                    ca, sa = math.cos(a) * cone_r, math.sin(a) * cone_r
                    cone_pts.append(
                        (
                            tip[0] + u_axis[0] * ca + v_axis[0] * sa,
                            tip[1] + u_axis[1] * ca + v_axis[1] * sa,
                            tip[2] + u_axis[2] * ca + v_axis[2] * sa,
                        )
                    )
                for k in range(8):
                    keepout_verts.append(cone_pts[k])
                    keepout_verts.append(cone_pts[(k + 1) % 8])
                    keepout_verts.append(origin)
                    keepout_verts.append(cone_pts[k])

    # 5. LANDMARK_* crosshairs & normal vectors
    for lm in gizmo_scene.get("landmarks") or []:
        pos = _as_xyz(lm.get("world_pos", (0.0, 0.0, 0.0)))
        s = 0.014
        for dx, dy, dz in ((s, 0.0, 0.0), (0.0, s, 0.0), (0.0, 0.0, s)):
            landmark_verts.append((pos[0] - dx, pos[1] - dy, pos[2] - dz))
            landmark_verts.append((pos[0] + dx, pos[1] + dy, pos[2] + dz))
        out_n = lm.get("outward_normal")
        if out_n is not None:
            n_u = _vec3_normalize(_as_xyz(out_n))
            if n_u is not None:
                landmark_verts.append(pos)
                landmark_verts.append((pos[0] + n_u[0] * 0.045, pos[1] + n_u[1] * 0.045, pos[2] + n_u[2] * 0.045))

    # 6. PROP_PREVIEW_* basis vectors
    for prop in gizmo_scene.get("prop_previews") or []:
        origin = _as_xyz(prop.get("world_pos", (0.0, 0.0, 0.0)))
        rot_q = _quat_normalize(tuple(float(v) for v in prop.get("world_rot_xyzw", (0.0, 0.0, 0.0, 1.0))))  # type: ignore[arg-type]
        axis_len = max(0.05, float(prop.get("length_m") or 0.08))
        prop_x_verts.extend([origin, _transform_local_point(origin, rot_q, (axis_len, 0.0, 0.0))])
        prop_y_verts.extend([origin, _transform_local_point(origin, rot_q, (0.0, axis_len, 0.0))])
        prop_z_verts.extend([origin, _transform_local_point(origin, rot_q, (0.0, 0.0, axis_len))])

    for label, color, verts in (
        ("corridor_ellipse", (0.15, 0.90, 0.95, 0.95), ellipse_verts),
        ("corridor_funnel", (0.98, 0.72, 0.15, 0.85), funnel_verts),
        ("corridor_spline", (0.25, 0.95, 0.45, 0.95), spline_verts),
        ("corridor_keepout", (0.98, 0.25, 0.25, 0.90), keepout_verts),
        ("landmarks", (1.00, 0.92, 0.20, 0.95), landmark_verts),
        ("prop_axis_x", (0.95, 0.25, 0.25, 0.95), prop_x_verts),
        ("prop_axis_y", (0.25, 0.95, 0.35, 0.95), prop_y_verts),
        ("prop_axis_z", (0.25, 0.55, 0.98, 0.95), prop_z_verts),
    ):
        if verts:
            batches.append({"label": label, "color": color, "vertices": verts})
    return batches


def _probe_studio_running(port: int, timeout_sec: float = 0.3) -> bool:
    """Probe `http://127.0.0.1:<port>/api/pack` to check if Backlot Studio is already serving."""
    url = f"http://127.0.0.1:{port}/api/pack"
    req = urllib.request.Request(url, method="GET")
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(req, timeout=timeout_sec) as resp:
            return 200 <= getattr(resp, "status", 200) < 300
    except (urllib.error.URLError, TimeoutError, OSError):
        return False


def _stop_studio_process() -> bool:
    global _STUDIO_PROC
    if _STUDIO_PROC is not None and _STUDIO_PROC.poll() is None:
        _STUDIO_PROC.terminate()
        try:
            _STUDIO_PROC.wait(timeout=2.0)
        except subprocess.TimeoutExpired:
            _STUDIO_PROC.kill()
        _STUDIO_PROC = None
        return True
    _STUDIO_PROC = None
    return False


if HAS_BPY:
    from mathutils import Matrix, Quaternion, Vector  # type: ignore

    _ROLE_ENUM_CACHE: List[Tuple[str, str, str]] = []

    _POSTURE_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("standing", "Standing", "Upright standing posture"),
        ("kneeling", "Kneeling", "Kneeling posture"),
        ("seated", "Seated", "Seated posture"),
        ("prone", "Prone", "Prone / ground posture"),
        ("wall", "Wall", "Wall-braced or pinned posture"),
        ("elevated", "Elevated", "Elevated surface posture"),
    )

    _LIMB_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("left_hand", "Left Hand", "Pin source actor's left hand"),
        ("right_hand", "Right Hand", "Pin source actor's right hand"),
        ("left_foot", "Left Foot", "Pin source actor's left foot"),
        ("right_foot", "Right Foot", "Pin source actor's right foot"),
    )

    _WINDOW_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("hit", "Hit", "Active strike / contact hit window"),
        ("parry", "Parry", "Defensive parry / counter window"),
        ("branch_input", "Branch Input", "Interactive branch input window"),
    )

    _KEYFRAME_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("audio_cue", "Audio Cue", "Trigger sound cue (e.g. cue=impact_heavy,volume=0.9)"),
        ("variation_swap", "Variation Swap", "Swap actor clothing / component variation"),
        ("prop_attach", "Prop Attach", "Attach or detach prop on a role"),
        ("euphoria_pulse", "Euphoria Pulse", "Trigger NM/Euphoria physics impulse"),
        ("garment_state", "Garment State", "Set actor garment slot state (worn, open, displaced, removed)"),
    )

    _GARMENT_SLOT_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("hat", "Hat", "Headwear / hat garment slot"),
        ("eyewear", "Eyewear", "Glasses / goggles eyewear slot"),
        ("mask", "Mask", "Face mask / balaclava slot"),
        ("outerwear", "Outerwear", "Jacket / coat outerwear slot"),
        ("top", "Top", "Shirt / primary top slot"),
        ("under_top", "Under Top", "Undershirt / bra under-top slot"),
        ("bottom", "Bottom", "Pants / skirt bottom slot"),
        ("under_bottom", "Under Bottom", "Underwear under-bottom slot"),
        ("footwear", "Footwear", "Shoes / boots footwear slot"),
        ("gloves", "Gloves", "Gloves / handwear slot"),
        ("accessory", "Accessory", "Belt / watch / bag accessory slot"),
    )

    _GARMENT_STATE_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("worn", "Worn", "Garment is worn normally"),
        ("open", "Open", "Garment is unbuttoned / unzipped / open"),
        ("displaced", "Displaced", "Garment is pulled aside / displaced"),
        ("removed", "Removed", "Garment is removed"),
    )

    _BONE_MASK_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("full_body_locomotion", "Full Body Locomotion", "Override full skeleton from SKEL_ROOT"),
        ("upper_body_additive", "Upper Body Additive", "Additive upper spine and arms"),
    )

    _CANONICAL_BONE_ITEMS: Tuple[Tuple[str, str, str], ...] = tuple(
        (bone_name, bone_name, f"Canonical rage9_biped_v1 bone (ID {bone_id})")
        for bone_name, bone_id in RAGE9_BIPED_V1_BONE_IDS.items()
    )

    _PROXY_PART_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("auto", "Auto (None)", "Do not force a contact proxy part override"),
        ("head", "Head", "Head contact proxy capsule"),
        ("chest", "Chest", "Upper torso / chest contact proxy capsule"),
        ("belly", "Belly", "Mid-torso / belly contact proxy capsule"),
        ("pelvis", "Pelvis", "Pelvis / hip contact proxy capsule"),
        ("l_upper_arm", "Left Upper Arm", "Left upper arm contact proxy"),
        ("l_forearm", "Left Forearm", "Left forearm contact proxy"),
        ("l_hand", "Left Hand", "Left hand contact proxy"),
        ("r_upper_arm", "Right Upper Arm", "Right upper arm contact proxy"),
        ("r_forearm", "Right Forearm", "Right forearm contact proxy"),
        ("r_hand", "Right Hand", "Right hand contact proxy"),
        ("l_thigh", "Left Thigh", "Left thigh contact proxy"),
        ("l_calf", "Left Calf", "Left calf contact proxy"),
        ("l_foot", "Left Foot", "Left foot contact proxy"),
        ("r_thigh", "Right Thigh", "Right thigh contact proxy"),
        ("r_calf", "Right Calf", "Right calf contact proxy"),
        ("r_foot", "Right Foot", "Right foot contact proxy"),
    )

    _CONTACT_ANCHOR_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("bone_to_bone", "Bone / Socket to Bone / Socket", "Generic alignment between any two bones or named sockets"),
        ("corridor_align", "Corridor Align", "Align a source bone or socket into a target corridor socket"),
        ("chest_to_chest", "Chest to Chest", "Align source chest to target chest"),
        ("pelvis_to_pelvis", "Pelvis to Pelvis", "Align source pelvis to target pelvis"),
        ("pelvis_to_thigh", "Pelvis to Thigh", "Align source pelvis to target thigh"),
    )

    _SOCKET_KIND_ITEMS: Tuple[Tuple[str, str, str], ...] = (
        ("point", "Point", "Standard point socket (default)"),
        ("corridor", "Corridor", "Tubular corridor socket with entry radius, depth range, and curve bend"),
        ("chain", "Chain", "Multi-bone chain socket with segment radii and joint bend limit"),
        ("surface_patch", "Surface Patch", "Deformable surface patch socket with radii, compliance, and squish"),
    )

    def _collect_scene_roles(scene: Any) -> List[str]:
        roles: List[str] = []
        seen: Set[str] = set()
        if scene is None:
            return roles
        for obj in getattr(scene, "objects", []):
            if getattr(obj, "type", None) == "ARMATURE" and "backlot_role" in obj:
                slot = str(obj["backlot_role"]).strip()
                if slot and slot not in seen:
                    roles.append(slot)
                    seen.add(slot)
        return roles

    def _role_enum_items(_self: Any, context: Any) -> List[Tuple[str, str, str]]:
        global _ROLE_ENUM_CACHE
        scene = getattr(context, "scene", None) if context is not None else None
        roles = _collect_scene_roles(scene)
        if not roles:
            roles = ["initiator", "target"]
        _ROLE_ENUM_CACHE = [(r, r, f"Backlot role '{r}'") for r in roles]
        return _ROLE_ENUM_CACHE

    def _get_addon_prefs(context: Any) -> Any:
        addons = getattr(getattr(context, "preferences", None), "addons", None)
        if addons is None:
            return None
        addon = addons.get(__name__)
        return getattr(addon, "preferences", None) if addon is not None else None

    def _resolve_export_dir(context: Any, explicit_dir: str = "", default_leaf: str = "backlot-export") -> Path:
        if explicit_dir and explicit_dir.strip():
            return Path(bpy.path.abspath(explicit_dir.strip()))
        scene = getattr(context, "scene", None)
        scene_dir = str(getattr(scene, "backlot_export_dir", "") or "").strip() if scene is not None else ""
        if scene_dir:
            return Path(bpy.path.abspath(scene_dir))
        if _LAST_EXPORT_DIR:
            return Path(_LAST_EXPORT_DIR)
        return Path(tempfile.gettempdir()) / default_leaf

    def _sync_export_dir(context: Any, out_dir: Path) -> None:
        global _LAST_EXPORT_DIR
        _LAST_EXPORT_DIR = str(out_dir)
        scene = getattr(context, "scene", None)
        if scene is not None and hasattr(scene, "backlot_export_dir"):
            scene.backlot_export_dir = str(out_dir)

    def _find_active_armature(context: Any) -> Optional[Any]:
        active = getattr(context, "active_object", None)
        if active is not None and getattr(active, "type", None) == "ARMATURE":
            return active
        for obj in getattr(context, "selected_objects", []) or []:
            if getattr(obj, "type", None) == "ARMATURE":
                return obj
        return None

    def _format_nudge_entry(idx: int, entry: Dict[str, Any]) -> str:
        return (
            f"#{idx} scene=0x{entry['scene_hash']:x} "
            f"d=({entry['dx_m'] * 1000.0:+.1f}, {entry['dy_m'] * 1000.0:+.1f}, {entry['dz_m'] * 1000.0:+.1f})mm "
            f"yaw={entry['yaw_deg']:+.1f}deg"
        )

    class BacklotAddonPreferences(bpy.types.AddonPreferences):
        bl_idname = __name__

        backlot_cli_path: bpy.props.StringProperty(  # type: ignore
            name="backlot-cli Binary",
            description="Optional explicit path to backlot-cli (auto-detected from PATH or repo target/ when blank)",
            subtype="FILE_PATH",
            default="",
        )
        studio_port: bpy.props.IntProperty(  # type: ignore
            name="Studio Port",
            description="Local port for Backlot Live Studio preview server",
            default=7878,
            min=1024,
            max=65535,
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "backlot_cli_path")
            layout.prop(self, "studio_port")
            detected = discover_backlot_cli(self.backlot_cli_path or None)
            layout.label(text=f"Resolved CLI: {detected or 'Not found'}", icon="CHECKMARK" if detected else "ERROR")

    class BACKLOT_OT_setup_role(bpy.types.Operator):
        bl_idname = "backlot.setup_role"
        bl_label = "Setup Actor Role"
        bl_description = "Tag the active armature with Backlot role and retargeting metadata"
        bl_options = {"REGISTER", "UNDO"}

        role: bpy.props.StringProperty(  # type: ignore
            name="Role Slot",
            description="Role identifier (e.g. initiator, target)",
            default="initiator",
        )
        anim_dict: bpy.props.StringProperty(  # type: ignore
            name="Anim Dict",
            description="Target RAGE anim dictionary name (auto-generated when blank)",
            default="",
        )
        bone_mask: bpy.props.EnumProperty(  # type: ignore
            name="Bone Mask",
            description="Exported bone mask profile",
            items=_BONE_MASK_ITEMS,
            default="full_body_locomotion",
        )
        allow_pelvis_comp: bpy.props.BoolProperty(  # type: ignore
            name="Allow Pelvis Compensation",
            description="Allow automatic height-delta pelvis drop during IK retargeting",
            default=True,
        )
        max_knee_flex_deg: bpy.props.FloatProperty(  # type: ignore
            name="Max Knee Flex (deg)",
            description="Maximum knee flex angle allowed during pelvis height compensation",
            default=48.0,
            min=0.0,
            max=120.0,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            arm_obj = _find_active_armature(context)
            if arm_obj is None:
                self.report({"ERROR"}, "Select an Armature object first to assign a Backlot role")
                return {"CANCELLED"}

            existing_roles = set(_collect_scene_roles(context.scene))
            if "backlot_role" in arm_obj:
                self.role = str(arm_obj["backlot_role"])
            else:
                self.role = "target" if "initiator" in existing_roles else "initiator"

            default_dict = f"custom@{re.sub(r'[^a-z0-9_]+', '_', context.scene.name.lower()).strip('_') or 'scene'}"
            self.anim_dict = str(arm_obj.get("backlot_anim_dict", default_dict))
            existing_mask = str(arm_obj.get("backlot_bone_mask", "full_body_locomotion"))
            if existing_mask in {"full_body_locomotion", "upper_body_additive"}:
                self.bone_mask = existing_mask
            self.allow_pelvis_comp = bool(arm_obj.get("backlot_allow_pelvis_comp", True))
            self.max_knee_flex_deg = float(arm_obj.get("backlot_max_knee_flex_deg", 48.0))
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            arm_obj = _find_active_armature(context)
            if arm_obj is None:
                self.report({"ERROR"}, "No active or selected Armature object")
                return {"CANCELLED"}
            try:
                role_slot = _sanitize_role_slot(self.role)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

            scene_slug = re.sub(r"[^a-z0-9_]+", "_", context.scene.name.lower()).strip("_") or "scene"
            anim_dict = self.anim_dict.strip() or f"custom@{scene_slug}"
            arm_obj["backlot_role"] = role_slot
            arm_obj["backlot_anim_dict"] = anim_dict
            arm_obj["backlot_bone_mask"] = self.bone_mask
            arm_obj["backlot_allow_pelvis_comp"] = bool(self.allow_pelvis_comp)
            arm_obj["backlot_max_knee_flex_deg"] = float(self.max_knee_flex_deg)

            bone_names = [b.name for b in arm_obj.data.bones]
            missing = _missing_required_biped_bones(bone_names)
            if missing:
                self.report(
                    {"WARNING"},
                    f"Tagged '{arm_obj.name}' as role '{role_slot}' (missing {len(missing)} canonical bones: {', '.join(missing[:4])})",
                )
            else:
                self.report(
                    {"INFO"},
                    f"Tagged '{arm_obj.name}' as role '{role_slot}' (dict={anim_dict}, mask={self.bone_mask})",
                )
            return {"FINISHED"}

    class BACKLOT_OT_add_contact_pin(bpy.types.Operator):
        bl_idname = "backlot.add_contact_pin"
        bl_label = "Add Contact Pin"
        bl_description = "Create an IKPIN_* contact Empty at the target bone with a keyed backlot_weight curve"
        bl_options = {"REGISTER", "UNDO"}

        source_role: bpy.props.EnumProperty(  # type: ignore
            name="Source Role",
            description="Actor role whose limb is pinned",
            items=_role_enum_items,
        )
        limb: bpy.props.EnumProperty(  # type: ignore
            name="Limb",
            description="Source actor limb to pin",
            items=_LIMB_ITEMS,
            default="right_hand",
        )
        target_role: bpy.props.EnumProperty(  # type: ignore
            name="Target Role",
            description="Actor role receiving the contact pin",
            items=_role_enum_items,
        )
        target_bone: bpy.props.EnumProperty(  # type: ignore
            name="Target Bone",
            description="Canonical rage9_biped_v1 target bone",
            items=_CANONICAL_BONE_ITEMS,
            default="SKEL_Spine3",
        )
        ramp_frames: bpy.props.IntProperty(  # type: ignore
            name="Ramp Frames",
            description="Frames to ramp weight 0 -> 1 and 1 -> 0",
            default=6,
            min=1,
            max=300,
        )
        hold_frames: bpy.props.IntProperty(  # type: ignore
            name="Hold Frames",
            description="Frames to hold full 1.0 contact weight",
            default=18,
            min=1,
            max=1800,
        )
        surface_offset_y: bpy.props.FloatProperty(  # type: ignore
            name="Front Surface Offset Y (m)",
            description="Canonical front offset along target -Y forward axis (default -0.17m)",
            default=-0.17,
            min=-1.0,
            max=1.0,
            precision=3,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            roles = _collect_scene_roles(context.scene)
            if len(roles) >= 2:
                self.source_role = roles[0]
                self.target_role = roles[1]
            elif len(roles) == 1:
                self.source_role = roles[0]
                self.target_role = roles[0]
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            scene = context.scene
            try:
                pin_name = build_ik_pin_name(self.source_role, self.limb, self.target_role, self.target_bone)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

            pin_obj = scene.objects.get(pin_name)
            if pin_obj is None or pin_obj.type != "EMPTY":
                pin_obj = bpy.data.objects.new(pin_name, None)
                pin_obj.empty_display_type = "SPHERE"
                pin_obj.empty_display_size = 0.06
                target_collection = getattr(context, "collection", None) or scene.collection
                target_collection.objects.link(pin_obj)

            # Find target armature and position at target bone world pos + canonical front offset (-Y).
            target_arm = None
            for obj in scene.objects:
                if obj.type == "ARMATURE" and str(obj.get("backlot_role", "")) == self.target_role:
                    target_arm = obj
                    break

            if target_arm is not None:
                depsgraph = context.evaluated_depsgraph_get()
                depsgraph.update()
                arm_eval = target_arm.evaluated_get(depsgraph)
                pose_bones = getattr(arm_eval, "pose", None)
                dst_pbone = pose_bones.bones.get(self.target_bone) if pose_bones is not None else None
                if dst_pbone is not None:
                    bone_world_pos = (arm_eval.matrix_world @ dst_pbone.matrix).to_translation()
                else:
                    bone_world_pos = arm_eval.matrix_world.to_translation()
                canonical_rot = _canonical_root_rotation(arm_eval)
                world_pos = bone_world_pos + (canonical_rot @ Vector((0.0, float(self.surface_offset_y), 0.0)))

                pin_obj.parent = target_arm
                if self.target_bone in target_arm.data.bones:
                    pin_obj.parent_type = "BONE"
                    pin_obj.parent_bone = self.target_bone
                else:
                    pin_obj.parent_type = "OBJECT"
                pin_obj.matrix_parent_inverse = Matrix.Identity(4)
                context.view_layer.update()
                pin_obj.matrix_world = Matrix.Translation(world_pos)
            else:
                pin_obj.parent = None
                pin_obj.location = (0.0, float(self.surface_offset_y), 1.25)

            # Configure `backlot_weight` custom property and key 0 -> 1 -> 1 -> 0 F-curve.
            pin_obj["backlot_weight"] = 0.0
            try:
                ui = pin_obj.id_properties_ui("backlot_weight")
                ui.update(min=0.0, max=1.0, soft_min=0.0, soft_max=1.0, description="Backlot Two-Bone IK pin weight")
            except Exception:
                pass

            f0 = int(scene.frame_current)
            f1 = f0 + int(self.ramp_frames)
            f2 = f1 + int(self.hold_frames)
            f3 = f2 + int(self.ramp_frames)
            for frame, weight in ((f0, 0.0), (f1, 1.0), (f2, 1.0), (f3, 0.0)):
                pin_obj["backlot_weight"] = float(weight)
                pin_obj.keyframe_insert(data_path='["backlot_weight"]', frame=frame)
            pin_obj["backlot_weight"] = 0.0

            # Select and make active so the author can immediately tweak placement.
            try:
                for obj in context.selected_objects:
                    obj.select_set(False)
                pin_obj.select_set(True)
                context.view_layer.objects.active = pin_obj
            except Exception:
                pass

            self.report(
                {"INFO"},
                f"Created {pin_name} keyed 0->1->1->0 across frames [{f0}, {f1}, {f2}, {f3}]",
            )
            return {"FINISHED"}

    class BACKLOT_OT_mark_node(bpy.types.Operator):
        bl_idname = "backlot.mark_node"
        bl_label = "Mark Node"
        bl_description = "Insert a Backlot node boundary timeline marker at the current frame"
        bl_options = {"REGISTER", "UNDO"}

        node_id: bpy.props.StringProperty(  # type: ignore
            name="Node ID",
            description="Unique node identifier (e.g. pin_enter, pin_hold)",
            default="node_01",
        )
        posture_in: bpy.props.EnumProperty(  # type: ignore
            name="Posture In",
            description="Posture entering this node",
            items=_POSTURE_ITEMS,
            default="standing",
        )
        posture_out: bpy.props.EnumProperty(  # type: ignore
            name="Posture Out",
            description="Posture exiting this node",
            items=_POSTURE_ITEMS,
            default="standing",
        )
        looping: bpy.props.BoolProperty(  # type: ignore
            name="Looping",
            description="Loop this node continuously until a branch or exit triggers",
            default=False,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            existing_nodes = sum(1 for m in context.scene.timeline_markers if m.name.startswith("node:"))
            self.node_id = f"node_{existing_nodes + 1:02d}"
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                marker_name = build_node_marker_name(self.node_id, self.posture_in, self.posture_out, self.looping)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            frame = int(context.scene.frame_current)
            context.scene.timeline_markers.new(marker_name, frame=frame)
            self.report({"INFO"}, f"Added marker '{marker_name}' at frame {frame}")
            return {"FINISHED"}

    class BACKLOT_OT_add_window(bpy.types.Operator):
        bl_idname = "backlot.add_window"
        bl_label = "Add Action Window"
        bl_description = "Insert matching start and end Backlot action window markers"
        bl_options = {"REGISTER", "UNDO"}

        kind: bpy.props.EnumProperty(  # type: ignore
            name="Window Kind",
            description="Gameplay window type",
            items=_WINDOW_ITEMS,
            default="hit",
        )
        role: bpy.props.EnumProperty(  # type: ignore
            name="Role",
            description="Actor role owning this action window",
            items=_role_enum_items,
        )
        duration_frames: bpy.props.IntProperty(  # type: ignore
            name="Duration (Frames)",
            description="Length of the action window in frames",
            default=12,
            min=1,
            max=1800,
        )
        input_action: bpy.props.StringProperty(  # type: ignore
            name="Input Action",
            description="Optional input action identifier (e.g. melee_counter)",
            default="",
        )

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                start_name, end_name = build_window_marker_names(self.kind, self.role, self.input_action)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            f_start = int(context.scene.frame_current)
            f_end = f_start + int(self.duration_frames)
            context.scene.timeline_markers.new(start_name, frame=f_start)
            context.scene.timeline_markers.new(end_name, frame=f_end)
            self.report({"INFO"}, f"Added '{start_name}' (f{f_start}) .. '{end_name}' (f{f_end})")
            return {"FINISHED"}

    class BACKLOT_OT_add_keyframe(bpy.types.Operator):
        bl_idname = "backlot.add_keyframe"
        bl_label = "Add Event Keyframe"
        bl_description = "Insert a Backlot event keyframe marker at the current frame"
        bl_options = {"REGISTER", "UNDO"}

        kind: bpy.props.EnumProperty(  # type: ignore
            name="Event Kind",
            description="Event keyframe category",
            items=_KEYFRAME_ITEMS,
            default="audio_cue",
        )
        role: bpy.props.EnumProperty(  # type: ignore
            name="Role",
            description="Actor role emitting this event keyframe",
            items=_role_enum_items,
        )
        params: bpy.props.StringProperty(  # type: ignore
            name="Params (k=v,...)",
            description="Comma-separated key=value event parameters",
            default="cue=impact_heavy,volume=0.9",
        )
        garment_slot: bpy.props.EnumProperty(  # type: ignore
            name="Garment Slot",
            description="Target garment slot for garment_state keyframes",
            items=_GARMENT_SLOT_ITEMS,
            default="outerwear",
        )
        garment_state: bpy.props.EnumProperty(  # type: ignore
            name="Garment State",
            description="Target garment state for garment_state keyframes",
            items=_GARMENT_STATE_ITEMS,
            default="open",
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "kind")
            layout.prop(self, "role")
            if self.kind == "garment_state":
                box = layout.box()
                box.label(text="Garment State Parameters")
                box.prop(self, "garment_slot")
                box.prop(self, "garment_state")
            else:
                layout.prop(self, "params")

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                if self.kind == "garment_state":
                    marker_name = build_keyframe_marker_name(
                        self.kind,
                        self.role,
                        garment_slot=self.garment_slot,
                        garment_state=self.garment_state,
                    )
                else:
                    marker_name = build_keyframe_marker_name(self.kind, self.role, self.params)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            frame = int(context.scene.frame_current)
            context.scene.timeline_markers.new(marker_name, frame=frame)
            self.report({"INFO"}, f"Added event marker '{marker_name}' at frame {frame}")
            return {"FINISHED"}

    class BACKLOT_OT_add_socket(bpy.types.Operator):
        bl_idname = "backlot.add_socket"
        bl_label = "Add Mesh Socket"
        bl_description = "Create a named SOCKET_<name> Empty parented to any armature bone for [sockets.<name>] export"
        bl_options = {"REGISTER", "UNDO"}

        socket_name: bpy.props.StringProperty(  # type: ignore
            name="Socket Name",
            description="Canonical socket identifier exported as [sockets.<name>] (e.g. mouth_center)",
            default="mouth_center",
        )
        target_role: bpy.props.EnumProperty(  # type: ignore
            name="Target Role",
            description="Actor role whose armature owns this socket",
            items=_role_enum_items,
        )
        parent_bone: bpy.props.StringProperty(  # type: ignore
            name="Parent Bone",
            description="Any bone name on the rig (canonical or custom, e.g. SKEL_Head)",
            default="SKEL_Head",
        )
        offset_y: bpy.props.FloatProperty(  # type: ignore
            name="Front Offset Y (m)",
            description="Initial offset along target -Y forward axis in meters (default -0.10m)",
            default=-0.10,
            min=-2.0,
            max=2.0,
            precision=3,
        )
        proxy_part: bpy.props.EnumProperty(  # type: ignore
            name="Proxy Part",
            description="Optional contact proxy capsule part associated with this socket",
            items=_PROXY_PART_ITEMS,
            default="auto",
        )
        kind: bpy.props.EnumProperty(  # type: ignore
            name="Socket Kind",
            description="Typed socket geometry (point, corridor, chain, or surface_patch)",
            items=_SOCKET_KIND_ITEMS,
            default="point",
        )
        entry_radius_m: bpy.props.FloatProperty(  # type: ignore
            name="Entry Radius (m)",
            description="Corridor entry radius in meters",
            default=0.025,
            min=0.001,
            max=1.0,
            precision=4,
        )
        min_depth_m: bpy.props.FloatProperty(  # type: ignore
            name="Min Depth (m)",
            description="Corridor minimum insertion depth in meters",
            default=0.02,
            min=0.0,
            max=2.0,
            precision=4,
        )
        max_depth_m: bpy.props.FloatProperty(  # type: ignore
            name="Max Depth (m)",
            description="Corridor maximum insertion depth in meters",
            default=0.15,
            min=0.0,
            max=2.0,
            precision=4,
        )
        curve_bend_deg: bpy.props.FloatVectorProperty(  # type: ignore
            name="Curve Bend (deg)",
            description="Corridor centerline bend angles [pitch_deg, yaw_deg]",
            size=2,
            default=(15.0, 0.0),
            min=-90.0,
            max=90.0,
            precision=2,
        )
        chain_bones: bpy.props.StringProperty(  # type: ignore
            name="Chain Bones",
            description="Comma-separated bone names forming the chain (e.g. SKEL_Spine1, SKEL_Spine2)",
            default="",
        )
        segment_radii_m: bpy.props.StringProperty(  # type: ignore
            name="Segment Radii (m)",
            description="Comma-separated capsule radii per chain segment in meters",
            default="0.025",
        )
        max_bend_per_joint_deg: bpy.props.FloatProperty(  # type: ignore
            name="Max Bend / Joint (deg)",
            description="Maximum bend angle per chain joint in degrees",
            default=25.0,
            min=0.0,
            max=120.0,
            precision=2,
        )
        patch_radii_m: bpy.props.FloatVectorProperty(  # type: ignore
            name="Patch Radii (m)",
            description="Surface patch (rx, ry, rz) half-extents in meters",
            size=3,
            default=(0.06, 0.05, 0.04),
            min=0.001,
            max=1.0,
            precision=4,
        )
        compliance: bpy.props.FloatProperty(  # type: ignore
            name="Compliance",
            description="Surface patch compliance factor [0..1]",
            default=0.35,
            min=0.0,
            max=1.0,
            precision=3,
        )
        max_squish_mm: bpy.props.FloatProperty(  # type: ignore
            name="Max Squish (mm)",
            description="Maximum surface patch compression in millimeters",
            default=12.0,
            min=0.0,
            max=200.0,
            precision=2,
        )
        sdf_path: bpy.props.StringProperty(  # type: ignore
            name="SDF Path",
            description="Optional relative path to baked .bsdf file (e.g. sdfs/mouth_center.bsdf)",
            default="",
        )
        anchor_landmark: bpy.props.StringProperty(  # type: ignore
            name="Anchor Landmark",
            description="Optional semantic landmark id the socket resolves live (e.g. face.mouth_center, pelvis.corridor_entry)",
            default="",
        )
        grasp_archetype: bpy.props.StringProperty(  # type: ignore
            name="Grasp Archetype",
            description="Optional procedural grasp archetype (cylinder_wrap, pinch_neck, handle_grip, palm_cup)",
            default="",
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "socket_name")
            layout.prop(self, "kind")
            layout.prop(self, "target_role")
            layout.prop(self, "parent_bone")
            layout.prop(self, "offset_y")
            layout.prop(self, "proxy_part")
            if self.kind == "corridor":
                box = layout.box()
                box.label(text="Corridor Parameters")
                box.prop(self, "entry_radius_m")
                box.prop(self, "min_depth_m")
                box.prop(self, "max_depth_m")
                box.prop(self, "curve_bend_deg")
            elif self.kind == "chain":
                box = layout.box()
                box.label(text="Chain Parameters")
                box.prop(self, "chain_bones")
                box.prop(self, "segment_radii_m")
                box.prop(self, "max_bend_per_joint_deg")
            elif self.kind == "surface_patch":
                box = layout.box()
                box.label(text="Surface Patch Parameters")
                box.prop(self, "patch_radii_m")
                box.prop(self, "compliance")
                box.prop(self, "max_squish_mm")
            layout.prop(self, "sdf_path")
            layout.prop(self, "anchor_landmark")
            layout.prop(self, "grasp_archetype")

        def invoke(self, context: Any, _event: Any) -> set:
            roles = _collect_scene_roles(context.scene)
            active_arm = _find_active_armature(context)
            if active_arm is not None and "backlot_role" in active_arm:
                active_role = str(active_arm["backlot_role"]).strip()
                if active_role in roles:
                    self.target_role = active_role
            elif roles:
                self.target_role = roles[0]

            active_pbone = getattr(context, "active_pose_bone", None)
            if active_pbone is not None and getattr(active_pbone, "name", ""):
                self.parent_bone = str(active_pbone.name)
            elif active_arm is not None and getattr(active_arm.data.bones, "active", None) is not None:
                self.parent_bone = str(active_arm.data.bones.active.name)
            else:
                self.parent_bone = "SKEL_Head"
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            scene = context.scene
            try:
                empty_name = build_socket_empty_name(self.socket_name)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

            bone_name = self.parent_bone.strip()
            if not bone_name or any(ch.isspace() for ch in bone_name):
                self.report({"ERROR"}, f"Invalid parent_bone '{self.parent_bone}'")
                return {"CANCELLED"}

            sock_obj = scene.objects.get(empty_name)
            if sock_obj is None or sock_obj.type != "EMPTY":
                sock_obj = bpy.data.objects.new(empty_name, None)
                sock_obj.empty_display_type = "PLAIN_AXES"
                sock_obj.empty_display_size = 0.05
                target_collection = getattr(context, "collection", None) or scene.collection
                target_collection.objects.link(sock_obj)

            target_arm = None
            for obj in scene.objects:
                if obj.type == "ARMATURE" and str(obj.get("backlot_role", "")) == self.target_role:
                    target_arm = obj
                    break

            if target_arm is not None:
                depsgraph = context.evaluated_depsgraph_get()
                depsgraph.update()
                arm_eval = target_arm.evaluated_get(depsgraph)
                parent_pbone = _find_pose_bone_canonical(arm_eval, bone_name)
                if parent_pbone is not None:
                    bone_world_pos = (arm_eval.matrix_world @ parent_pbone.matrix).to_translation()
                else:
                    bone_world_pos = arm_eval.matrix_world.to_translation()
                canonical_rot = _canonical_bone_world_rotation(arm_eval, bone_name)
                world_pos = bone_world_pos + (canonical_rot @ Vector((0.0, float(self.offset_y), 0.0)))

                sock_obj.parent = target_arm
                actual_bone_name = parent_pbone.name if parent_pbone is not None else bone_name
                if actual_bone_name in target_arm.data.bones:
                    sock_obj.parent_type = "BONE"
                    sock_obj.parent_bone = actual_bone_name
                else:
                    sock_obj.parent_type = "OBJECT"
                sock_obj.matrix_parent_inverse = Matrix.Identity(4)
                context.view_layer.update()
                sock_obj.matrix_world = Matrix.Translation(world_pos) @ canonical_rot.to_matrix().to_4x4()
            else:
                sock_obj.parent = None
                sock_obj.location = (0.0, float(self.offset_y), 1.55)

            sock_obj["backlot_parent_bone"] = bone_name
            sock_obj["backlot_target_role"] = self.target_role
            if self.proxy_part != "auto":
                sock_obj["backlot_proxy_part"] = self.proxy_part
            elif "backlot_proxy_part" in sock_obj:
                del sock_obj["backlot_proxy_part"]

            if self.kind != "point":
                sock_obj["backlot_socket_kind"] = self.kind
            elif "backlot_socket_kind" in sock_obj:
                del sock_obj["backlot_socket_kind"]

            for stale_key in (
                "entry_radius_m",
                "min_depth_m",
                "max_depth_m",
                "curve_bend_deg",
                "chain_bones",
                "segment_radii_m",
                "max_bend_per_joint_deg",
                "patch_radii_m",
                "compliance",
                "max_squish_mm",
            ):
                if stale_key in sock_obj:
                    del sock_obj[stale_key]

            if self.kind == "corridor":
                sock_obj["entry_radius_m"] = float(self.entry_radius_m)
                sock_obj["min_depth_m"] = float(self.min_depth_m)
                sock_obj["max_depth_m"] = float(self.max_depth_m)
                sock_obj["curve_bend_deg"] = [float(self.curve_bend_deg[0]), float(self.curve_bend_deg[1])]
            elif self.kind == "chain":
                if self.chain_bones.strip():
                    sock_obj["chain_bones"] = [b.strip() for b in self.chain_bones.split(",") if b.strip()]
                if self.segment_radii_m.strip():
                    try:
                        sock_obj["segment_radii_m"] = [
                            float(r.strip()) for r in self.segment_radii_m.split(",") if r.strip()
                        ]
                    except ValueError:
                        self.report({"ERROR"}, "segment_radii_m must be comma-separated floats")
                        return {"CANCELLED"}
                sock_obj["max_bend_per_joint_deg"] = float(self.max_bend_per_joint_deg)
            elif self.kind == "surface_patch":
                sock_obj["patch_radii_m"] = [
                    float(self.patch_radii_m[0]),
                    float(self.patch_radii_m[1]),
                    float(self.patch_radii_m[2]),
                ]
                sock_obj["compliance"] = float(self.compliance)
                sock_obj["max_squish_mm"] = float(self.max_squish_mm)

            if self.sdf_path.strip():
                sock_obj["sdf_path"] = self.sdf_path.strip()
            elif "sdf_path" in sock_obj:
                del sock_obj["sdf_path"]

            for _prop_name, _prop_val in (
                ("anchor_landmark", self.anchor_landmark.strip().lower()),
                ("grasp_archetype", self.grasp_archetype.strip().lower()),
            ):
                if _prop_val:
                    sock_obj[_prop_name] = _prop_val
                elif _prop_name in sock_obj:
                    del sock_obj[_prop_name]
            try:
                for obj in context.selected_objects:
                    obj.select_set(False)
                sock_obj.select_set(True)
                context.view_layer.objects.active = sock_obj
            except Exception:
                pass

            proxy_note = f", proxy_part={self.proxy_part}" if self.proxy_part != "auto" else ""
            self.report({"INFO"}, f"Created {empty_name} parented to {bone_name}{proxy_note}")
            return {"FINISHED"}

    class BACKLOT_OT_set_contact_anchor(bpy.types.Operator):
        bl_idname = "backlot.set_contact_anchor"
        bl_label = "Set Contact Anchor"
        bl_description = "Insert a contact-anchor timeline marker (preset or generic bone_to_bone / socket_to_socket) at the current frame"
        bl_options = {"REGISTER", "UNDO"}

        kind: bpy.props.EnumProperty(  # type: ignore
            name="Anchor Kind",
            description="Contact anchor alignment mode",
            items=_CONTACT_ANCHOR_ITEMS,
            default="bone_to_bone",
        )
        source_role: bpy.props.EnumProperty(  # type: ignore
            name="Source Role",
            description="Actor role aligned onto the target",
            items=_role_enum_items,
        )
        source_bone: bpy.props.StringProperty(  # type: ignore
            name="Source Bone / Socket",
            description="Any bone name (e.g. SKEL_Head) or socket (e.g. my_framework:mouth_center)",
            default="SKEL_Head",
        )
        target_role: bpy.props.EnumProperty(  # type: ignore
            name="Target Role",
            description="Reference actor role receiving the alignment",
            items=_role_enum_items,
        )
        target_bone: bpy.props.StringProperty(  # type: ignore
            name="Target Bone / Socket",
            description="Any bone name (e.g. SKEL_Pelvis) or socket (e.g. my_framework:hip_front)",
            default="SKEL_Pelvis",
        )

        def draw(self, _context: Any) -> None:
            layout = self.layout
            layout.prop(self, "kind")
            layout.prop(self, "source_role")
            if self.kind in ("bone_to_bone", "corridor_align"):
                layout.prop(self, "source_bone")
            layout.prop(self, "target_role")
            if self.kind in ("bone_to_bone", "corridor_align"):
                layout.prop(self, "target_bone")

        def invoke(self, context: Any, _event: Any) -> set:
            roles = _collect_scene_roles(context.scene)
            if len(roles) >= 2:
                self.source_role = roles[0]
                self.target_role = roles[1]
            elif len(roles) == 1:
                self.source_role = roles[0]
                self.target_role = roles[0]
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            try:
                marker_name = build_contact_anchor_marker_name(
                    self.kind,
                    self.source_role,
                    self.target_role,
                    source_bone=self.source_bone if self.kind in ("bone_to_bone", "corridor_align") else None,
                    target_bone=self.target_bone if self.kind in ("bone_to_bone", "corridor_align") else None,
                )
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            frame = int(context.scene.frame_current)
            context.scene.timeline_markers.new(marker_name, frame=frame)
            self.report({"INFO"}, f"Added contact anchor marker '{marker_name}' at frame {frame}")
            return {"FINISHED"}

    class BACKLOT_OT_bake_local_sdf(bpy.types.Operator):
        bl_idname = "backlot.bake_local_sdf"
        bl_label = "Bake Local SDF"
        bl_description = "Bake a 16x16x16 local .bsdf v1 signed-distance field around the active SOCKET_* Empty and set sdf_path"
        bl_options = {"REGISTER", "UNDO"}

        grid_dim: bpy.props.IntProperty(  # type: ignore
            name="Grid Dimension",
            description="Cubic voxel grid resolution (4..32, default 16 -> 16x16x16)",
            default=16,
            min=_BSDF_MIN_DIM,
            max=_BSDF_MAX_DIM,
        )
        voxel_size_mm: bpy.props.FloatProperty(  # type: ignore
            name="Voxel Size (mm)",
            description="Voxel spacing in millimeters (0.25..50.0 mm)",
            default=12.0,
            min=_BSDF_MIN_VOXEL_SIZE_MM,
            max=_BSDF_MAX_VOXEL_SIZE_MM,
            precision=2,
        )
        target_mesh: bpy.props.StringProperty(  # type: ignore
            name="Target Mesh",
            description="Optional mesh object name to sample (auto-detects parent armature's mesh when blank)",
            default="",
        )

        @staticmethod
        def _find_active_socket(context: Any) -> Optional[Any]:
            active = getattr(context, "active_object", None)
            if active is not None and getattr(active, "type", None) == "EMPTY":
                if parse_socket_empty_name(active.name) is not None:
                    return active
            for obj in getattr(context, "selected_objects", []):
                if getattr(obj, "type", None) == "EMPTY" and parse_socket_empty_name(obj.name) is not None:
                    return obj
            return None

        @staticmethod
        def _find_parent_armature(context: Any, sock_obj: Any, parent_bone: str) -> Optional[Any]:
            parent = getattr(sock_obj, "parent", None)
            if parent is not None and getattr(parent, "type", None) == "ARMATURE":
                return parent
            scene = context.scene
            role_hint = str(sock_obj.get("backlot_target_role", "")).strip()
            if role_hint:
                for obj in scene.objects:
                    if getattr(obj, "type", None) == "ARMATURE" and str(obj.get("backlot_role", "")).strip() == role_hint:
                        return obj
            if parent_bone:
                for obj in scene.objects:
                    if getattr(obj, "type", None) == "ARMATURE":
                        if _find_pose_bone_canonical(obj, parent_bone) is not None:
                            return obj
            return None

        @staticmethod
        def _find_target_mesh(context: Any, sock_obj: Any, mesh_name: str, parent_arm: Optional[Any] = None) -> Optional[Any]:
            scene = context.scene
            if mesh_name.strip():
                cand = scene.objects.get(mesh_name.strip())
                if cand is not None and getattr(cand, "type", None) == "MESH":
                    return cand
                return None
            arm = parent_arm or getattr(sock_obj, "parent", None)
            if arm is not None:
                for obj in scene.objects:
                    if getattr(obj, "type", None) == "MESH" and getattr(obj, "parent", None) == arm:
                        return obj
            for obj in getattr(context, "selected_objects", []):
                if getattr(obj, "type", None) == "MESH":
                    return obj
            for obj in scene.objects:
                if getattr(obj, "type", None) == "MESH":
                    return obj
            return None

        @staticmethod
        def _parity_is_inside(bvh: Any, pt: Any) -> bool:
            # Majority vote across 3 cardinal ray directions for robust watertight parity sign check.
            inside_votes = 0
            for dvec in (Vector((1.0, 0.0, 0.0)), Vector((0.0, 1.0, 0.0)), Vector((0.0, 0.0, 1.0))):
                hits = 0
                origin = pt.copy()
                for _ in range(64):
                    loc, _norm, _idx, _dist = bvh.ray_cast(origin, dvec)
                    if loc is None:
                        break
                    hits += 1
                    origin = loc + dvec * 1e-4
                if hits % 2 == 1:
                    inside_votes += 1
            return inside_votes >= 2

        def invoke(self, context: Any, _event: Any) -> set:
            return context.window_manager.invoke_props_dialog(self)

        def execute(self, context: Any) -> set:
            from mathutils.bvhtree import BVHTree  # type: ignore

            sock_obj = self._find_active_socket(context)
            if sock_obj is None:
                self.report({"ERROR"}, "Select or activate a SOCKET_* Empty first")
                return {"CANCELLED"}

            sock_name = parse_socket_empty_name(sock_obj.name)
            if sock_name is None:
                self.report({"ERROR"}, f"Invalid socket name '{sock_obj.name}'")
                return {"CANCELLED"}

            parent_bone = str(sock_obj.get("backlot_parent_bone", "") or getattr(sock_obj, "parent_bone", "")).strip()
            parent_arm = self._find_parent_armature(context, sock_obj, parent_bone)
            mesh_obj = self._find_target_mesh(context, sock_obj, self.target_mesh, parent_arm=parent_arm)
            if mesh_obj is None:
                self.report({"ERROR"}, "No target MESH object found to bake SDF from")
                return {"CANCELLED"}

            depsgraph = context.evaluated_depsgraph_get()
            depsgraph.update()
            bvh = BVHTree.FromObject(mesh_obj, depsgraph)

            sock_eval = sock_obj.evaluated_get(depsgraph)
            mesh_eval = mesh_obj.evaluated_get(depsgraph)
            mesh_world = mesh_eval.matrix_world.copy()
            mesh_inv = mesh_world.inverted()

            dim = max(_BSDF_MIN_DIM, min(_BSDF_MAX_DIM, int(self.grid_dim)))
            voxel_mm = _clamp(float(self.voxel_size_mm), _BSDF_MIN_VOXEL_SIZE_MM, _BSDF_MAX_VOXEL_SIZE_MM)
            half_extent_m = 0.5 * (dim - 1) * (voxel_mm * 0.001)

            # Resolve canonical u16 parent_bone_id (exact parity with Rust `resolve_bone_id`).
            arm_bone_names = (
                [b.name for b in parent_arm.data.bones]
                if parent_arm is not None and getattr(parent_arm, "data", None) is not None
                else None
            )
            mapped_parent_bone = _remap_bone_name(parent_bone, arm_bone_names) if parent_bone else ""
            parent_bone_id = resolve_bclip_bone_id(mapped_parent_bone) if mapped_parent_bone else 0

            # Bake in `parent_bone` canonical space (origin = bone head, rotation = bone canonical orientation,
            # scale stripped to unit meters) centered around the socket's local offset, matching
            # `LocalSdfGrid::sample_world(bone_world, pos_world)` in `crates/backlot-stage/src/local_sdf.rs`.
            sock_world_pos = sock_eval.matrix_world.to_translation()
            arm_eval = parent_arm.evaluated_get(depsgraph) if parent_arm is not None else None
            parent_pbone = (
                _find_pose_bone_canonical(arm_eval, parent_bone)
                if arm_eval is not None and parent_bone
                else None
            )
            if arm_eval is not None and parent_pbone is not None:
                bone_world_pos = (arm_eval.matrix_world @ parent_pbone.matrix).to_translation()
                bone_canon_rot = _canonical_bone_world_rotation(arm_eval, parent_bone)
                frame_world = Matrix.Translation(bone_world_pos) @ bone_canon_rot.to_matrix().to_4x4()
                sock_center_local = frame_world.inverted() @ sock_world_pos
                origin_local = (
                    float(sock_center_local.x) - half_extent_m,
                    float(sock_center_local.y) - half_extent_m,
                    float(sock_center_local.z) - half_extent_m,
                )
            else:
                sock_loc, sock_rot, _sock_scale = sock_eval.matrix_world.decompose()
                frame_world = Matrix.Translation(sock_loc) @ sock_rot.normalized().to_matrix().to_4x4()
                origin_local = (-half_extent_m, -half_extent_m, -half_extent_m)

            def _sample_local(local_pt: Tuple[float, float, float]) -> float:
                world_pt = frame_world @ Vector(local_pt)
                mesh_pt = mesh_inv @ world_pt
                loc, _norm, _idx, _dist = bvh.find_nearest(mesh_pt)
                if loc is None:
                    return 1.0
                nearest_world = mesh_world @ loc
                d = float((nearest_world - world_pt).length)
                return -d if self._parity_is_inside(bvh, mesh_pt) else d

            bsdf_bytes = bake_sdf_from_sampler(
                (dim, dim, dim),
                voxel_mm,
                origin_local,
                parent_bone_id,
                _sample_local,
            )
            info = verify_bsdf_bytes(bsdf_bytes)

            export_dir = _resolve_export_dir(context)
            rel_path = f"sdfs/{sock_name}.bsdf"
            out_path = export_dir / rel_path
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(bsdf_bytes)

            sock_obj["sdf_path"] = rel_path
            self.report(
                {"INFO"},
                f"Baked {out_path} ({info['byte_size']} bytes, {dim}x{dim}x{dim}, bone_id={parent_bone_id}) and set sdf_path='{rel_path}'",
            )
            return {"FINISHED"}

    class BACKLOT_OT_import_studio_nudges(bpy.types.Operator):
        bl_idname = "backlot.import_studio_nudges"
        bl_label = "Import Studio Nudges"
        bl_description = "Load .backlot_studio_nudges.json from the export directory and optionally apply a nudge to the active IKPIN_* Empty"
        bl_options = {"REGISTER", "UNDO"}

        nudge_index: bpy.props.IntProperty(  # type: ignore
            name="Nudge Entry Index",
            description="0-based index of the saved Studio nudge entry to apply",
            default=0,
            min=0,
        )
        apply_to_active_pin: bpy.props.BoolProperty(  # type: ignore
            name="Apply to Active IKPIN Empty",
            description="Add the selected nudge (dx_m, dy_m, dz_m) onto the active IKPIN_* Empty",
            default=True,
        )

        _loaded_preview: List[Dict[str, Any]] = []

        def _nudge_path(self, context: Any) -> Path:
            return _resolve_export_dir(context, default_leaf="backlot-studio-preview") / STUDIO_NUDGE_FILENAME

        def draw(self, context: Any) -> None:
            layout = self.layout
            if not self._loaded_preview:
                layout.label(text="No saved nudges loaded.", icon="INFO")
                return
            box = layout.box()
            box.label(text=f"Saved Studio Nudges ({len(self._loaded_preview)}):", icon="PRESET")
            for idx, entry in enumerate(self._loaded_preview[:6]):
                box.label(text=_format_nudge_entry(idx, entry))
            if len(self._loaded_preview) > 6:
                box.label(text=f"... and {len(self._loaded_preview) - 6} more")
            layout.prop(self, "nudge_index")
            active = getattr(context, "active_object", None)
            has_pin = active is not None and active.type == "EMPTY" and active.name.startswith("IKPIN_")
            row = layout.row()
            row.enabled = has_pin
            row.prop(self, "apply_to_active_pin")
            if not has_pin:
                layout.label(text="Select an IKPIN_* Empty to apply delta.", icon="INFO")

        def invoke(self, context: Any, _event: Any) -> set:
            nudge_path = self._nudge_path(context)
            if not nudge_path.is_file():
                self.report({"INFO"}, f"No {STUDIO_NUDGE_FILENAME} found in {nudge_path.parent}")
                return {"CANCELLED"}
            try:
                entries = load_studio_nudges_json(nudge_path)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            self._loaded_preview = entries
            if not entries:
                self.report({"INFO"}, f"{nudge_path.name} contains 0 saved pair nudges")
                return {"FINISHED"}
            self.nudge_index = min(self.nudge_index, len(entries) - 1)
            return context.window_manager.invoke_props_dialog(self, width=380)

        def execute(self, context: Any) -> set:
            nudge_path = self._nudge_path(context)
            if not nudge_path.is_file():
                self.report({"INFO"}, f"No {STUDIO_NUDGE_FILENAME} found in {nudge_path.parent}")
                return {"CANCELLED"}
            try:
                entries = load_studio_nudges_json(nudge_path)
            except ValueError as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}
            if not entries:
                self.report({"INFO"}, f"{nudge_path.name} contains 0 saved pair nudges")
                return {"FINISHED"}

            summary = "; ".join(_format_nudge_entry(i, e) for i, e in enumerate(entries[:3]))
            if len(entries) > 3:
                summary += f" (+{len(entries) - 3} more)"

            active = getattr(context, "active_object", None)
            if (
                self.apply_to_active_pin
                and active is not None
                and active.type == "EMPTY"
                and active.name.startswith("IKPIN_")
            ):
                idx = min(max(0, int(self.nudge_index)), len(entries) - 1)
                chosen = entries[idx]
                delta_canonical = Vector((chosen["dx_m"], chosen["dy_m"], chosen["dz_m"]))

                # Transform canonical delta into world space via target armature's root frame when available.
                delta_world = delta_canonical
                match = _IK_PIN_NAME_RE.match(active.name)
                if match:
                    dst_role = match.group(3)
                    dst_arm = next(
                        (
                            o
                            for o in context.scene.objects
                            if o.type == "ARMATURE" and str(o.get("backlot_role", "")) == dst_role
                        ),
                        None,
                    )
                    if dst_arm is not None:
                        depsgraph = context.evaluated_depsgraph_get()
                        depsgraph.update()
                        arm_eval = dst_arm.evaluated_get(depsgraph)
                        delta_world = _canonical_root_rotation(arm_eval) @ delta_canonical

                new_world_pos = active.matrix_world.to_translation() + delta_world
                active.matrix_world = Matrix.Translation(new_world_pos)
                self.report(
                    {"INFO"},
                    f"Applied nudge #{idx} ({chosen['dx_m']:+.4f}, {chosen['dy_m']:+.4f}, {chosen['dz_m']:+.4f})m to {active.name} | {len(entries)} total: {summary}",
                )
            else:
                self.report({"INFO"}, f"Loaded {len(entries)} Studio nudge(s): {summary}")
            return {"FINISHED"}

    def _collect_scene_calibration_and_arms(scene: Any) -> Tuple[Optional[Dict[str, Any]], Dict[str, Any]]:
        arms: Dict[str, Any] = {}
        calib: Optional[Dict[str, Any]] = None
        for obj in scene.objects:
            if obj.type == "ARMATURE" and "backlot_role" in obj:
                arms[str(obj["backlot_role"])] = obj
                if calib is None:
                    calib = _resolve_armature_calibration(obj, scene=scene)
        if calib is None:
            calib = _resolve_armature_calibration(None, scene=scene)
        return calib, arms

    class EXPORT_SCENE_OT_backlot_pack(bpy.types.Operator):
        bl_idname = "export_scene.backlot_pack"
        bl_label = "Export Backlot Scene Pack (manifest.toml)"
        bl_description = "Export roles, timeline markers, IK weight curves, and root motion to manifest.toml"
        directory: bpy.props.StringProperty(subtype="DIR_PATH")  # type: ignore
        use_scene_dir: bpy.props.BoolProperty(default=False, options={"SKIP_SAVE"})  # type: ignore

        def execute(self, context: Any) -> set:
            try:
                out_dir = _resolve_export_dir(context, explicit_dir=self.directory, default_leaf="backlot-export")
                data = extract_from_blender_scene(context.scene)
                calib, arms = _collect_scene_calibration_and_arms(context.scene)
                all_clips = [c for n in data.nodes for c in n.bclips.values()]
                calib_export = (
                    _collect_blender_calibration_export_data(
                        context.scene, arms, sockets=data.sockets, clips=all_clips, calibration=calib
                    )
                    if calib is not None
                    else None
                )
                manifest_path, report_path = write_export_bundle(
                    data, out_dir, calibration=calib, calibration_export_data=calib_export
                )
                _sync_export_dir(context, out_dir)
                prefs = _get_addon_prefs(context)
                cli_override = getattr(prefs, "backlot_cli_path", None) or None
                ok, msg = run_backlot_lint(manifest_path, cli_override)
                extra_notes: List[str] = []
                report = json.loads(report_path.read_text(encoding="utf-8"))
                parity = report.get("calibration_parity")
                if isinstance(parity, dict):
                    if parity.get("ok"):
                        extra_notes.append(
                            f"parity OK ({parity['max_pos_err_mm']:.2f}mm/{parity['max_rot_err_deg']:.2f}deg)"
                        )
                    else:
                        ok = False
                        extra_notes.append(
                            f"PARITY FAIL ({parity['max_pos_err_mm']:.2f}mm/{parity['max_rot_err_deg']:.2f}deg)"
                        )
                bad_seams = [s for s in (report.get("loop_seam_checks") or []) if s.get("checked") and not s.get("ok")]
                if bad_seams:
                    ok = False
                    extra_notes.append(f"loop seam pop on {len(bad_seams)} clip(s)")
                suffix = f" | {', '.join(extra_notes)}" if extra_notes else ""
                self.report({"INFO" if ok else "WARNING"}, f"Exported {manifest_path} ({msg[:120]}{suffix})")
                return {"FINISHED"}
            except Exception as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

        def invoke(self, context: Any, _event: Any) -> set:
            scene_dir = str(getattr(context.scene, "backlot_export_dir", "") or "").strip()
            if self.use_scene_dir and scene_dir:
                self.directory = scene_dir
                return self.execute(context)
            if not self.directory and scene_dir:
                self.directory = scene_dir
            elif not self.directory and _LAST_EXPORT_DIR:
                self.directory = _LAST_EXPORT_DIR
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

    class BACKLOT_OT_preview_studio(bpy.types.Operator):
        bl_idname = "backlot.preview_studio"
        bl_label = "Preview in Backlot Studio"
        bl_description = "Export current scene, lint it, and launch or hot-reload Backlot Live Studio"
        open_browser: bpy.props.BoolProperty(default=True)  # type: ignore

        def execute(self, context: Any) -> set:
            global _STUDIO_PROC, _STUDIO_PORT
            try:
                prefs = _get_addon_prefs(context)
                cli_override = getattr(prefs, "backlot_cli_path", None) or None
                port = int(getattr(prefs, "studio_port", 7878))
                cli_bin = discover_backlot_cli(cli_override)
                studio_already_running = _probe_studio_running(port, timeout_sec=0.3)

                if not studio_already_running and not cli_bin:
                    self.report({"ERROR"}, "backlot-cli not found; build it (`cargo build -p backlot-cli`) or set path in Add-on Preferences")
                    return {"CANCELLED"}

                out_dir = _resolve_export_dir(context, default_leaf="backlot-studio-preview")
                data = extract_from_blender_scene(context.scene)
                manifest_path, _ = write_export_bundle(data, out_dir)
                _sync_export_dir(context, out_dir)

                lint_ok, lint_msg = run_backlot_lint(manifest_path, cli_bin) if cli_bin else (True, "")
                url = f"http://127.0.0.1:{port}"

                # If Studio is already running on this port, finish exporting in place so its
                # hot-reload picks up the updated manifest/.bclip files without respawning or
                # opening duplicate browser tabs.
                if studio_already_running:
                    _STUDIO_PORT = port
                    if not lint_ok:
                        self.report(
                            {"WARNING"},
                            f"Exported {manifest_path.name} for hot-reload at {url} (lint issues visible in Studio banner: {lint_msg[:120]})",
                        )
                    else:
                        self.report({"INFO"}, f"Updated {manifest_path.name} in place for running Backlot Studio at {url}")
                    return {"FINISHED"}

                # Do NOT abort on lint errors: Studio displays a live lint banner so authors
                # can inspect and fix issues visually.
                _stop_studio_process()
                _STUDIO_PORT = port
                stderr_log_path = Path(tempfile.gettempdir()) / f"backlot-studio-{port}.stderr.log"
                stderr_file = open(stderr_log_path, "w+b")
                try:
                    _STUDIO_PROC = subprocess.Popen(
                        [cli_bin, "studio", "--pack", str(manifest_path), "--port", str(port)],
                        stdout=subprocess.DEVNULL,
                        stderr=stderr_file,
                    )
                except OSError as spawn_exc:
                    stderr_file.close()
                    _STUDIO_PROC = None
                    self.report({"WARNING"}, f"Failed to spawn Backlot Studio ({cli_bin}): {spawn_exc}")
                    return {"CANCELLED"}

                deadline = time.monotonic() + 0.5
                while time.monotonic() < deadline:
                    if _STUDIO_PROC.poll() is not None:
                        break
                    if _probe_studio_running(port, timeout_sec=0.15):
                        break
                    time.sleep(0.05)

                exit_code = _STUDIO_PROC.poll()
                if exit_code is not None:
                    stderr_file.flush()
                    stderr_file.seek(0)
                    err_text = stderr_file.read().decode("utf-8", errors="replace").strip()
                    stderr_file.close()
                    _STUDIO_PROC = None
                    detail = err_text[-240:] if err_text else f"exited with status {exit_code}"
                    self.report({"WARNING"}, f"Backlot Studio exited early (code {exit_code}): {detail}")
                    return {"CANCELLED"}

                stderr_file.close()
                if self.open_browser:
                    webbrowser.open(url)
                if not lint_ok:
                    self.report(
                        {"WARNING"},
                        f"Backlot Studio serving {manifest_path.name} at {url} (lint issues visible in Studio banner: {lint_msg[:120]})",
                    )
                else:
                    self.report({"INFO"}, f"Backlot Studio serving {manifest_path.name} at {url}")
                return {"FINISHED"}
            except Exception as exc:
                self.report({"ERROR"}, str(exc))
                return {"CANCELLED"}

    class BACKLOT_OT_stop_studio(bpy.types.Operator):
        bl_idname = "backlot.stop_studio"
        bl_label = "Stop Studio Server"
        bl_description = "Stop the background Backlot Live Studio server started from Blender"

        def execute(self, _context: Any) -> set:
            stopped = _stop_studio_process()
            self.report({"INFO"}, "Stopped Backlot Studio server" if stopped else "Backlot Studio was not running")
            return {"FINISHED"}

    class BACKLOT_OT_import_animation(bpy.types.Operator):
        bl_idname = "backlot.import_animation"
        bl_label = "Retarget & Bake Anim (FBX/BVH/Rigify/DAZ)"
        bl_description = (
            "1-click Rigify, Mixamo, DAZ Genesis, Cascadeur, FBX, BVH, or GLB retarget & bake "
            "onto calibrated rage9_biped_v1 with automatic pelvis-height scaling and parity report"
        )
        bl_options = {"REGISTER", "UNDO"}

        filepath: bpy.props.StringProperty(  # type: ignore
            name="Animation File",
            description="Path to an FBX, BVH, GLB, or glTF animation file (leave empty to retarget selected armature)",
            subtype="FILE_PATH",
            default="",
        )
        filter_glob: bpy.props.StringProperty(  # type: ignore
            default="*.fbx;*.bvh;*.glb;*.gltf",
            options={"HIDDEN"},
        )
        source_armature: bpy.props.StringProperty(  # type: ignore
            name="Source Armature",
            description="Optional existing Rigify/Mixamo/DAZ/Cascadeur armature in scene to retarget onto active calibrated rig",
            default="",
        )
        scale_pelvis_height: bpy.props.BoolProperty(  # type: ignore
            name="Auto Pelvis-Height Scaling",
            description="Proportionally scale SKEL_Pelvis translation deltas by (target_pelvis_z / source_pelvis_z)",
            default=True,
        )

        def invoke(self, context: Any, _event: Any) -> set:
            if self.source_armature and self.source_armature in bpy.data.objects:
                return self.execute(context)
            # If user selected two armatures (source + active calibrated target), retarget directly without file dialog.
            sel_arms = [o for o in context.selected_objects if o.type == "ARMATURE"]
            if len(sel_arms) == 2 and context.active_object in sel_arms:
                other = next(o for o in sel_arms if o is not context.active_object)
                self.source_armature = other.name
                return self.execute(context)
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

        def execute(self, context: Any) -> set:
            target_arm = context.active_object if (
                context.active_object is not None and context.active_object.type == "ARMATURE"
            ) else None
            if target_arm is None:
                for obj in context.scene.objects:
                    if obj.type == "ARMATURE" and obj.get("backlot_role"):
                        target_arm = obj
                        break

            imported_from_file = False
            imported_arm = None
            if self.source_armature and self.source_armature in bpy.data.objects:
                cand = bpy.data.objects[self.source_armature]
                if cand.type == "ARMATURE":
                    imported_arm = cand
            if imported_arm is None:
                path = Path(self.filepath)
                ext = path.suffix.lower()
                if ext not in (".fbx", ".bvh", ".glb", ".gltf"):
                    self.report({"ERROR"}, f"Unsupported animation format '{ext}'. Expected .fbx, .bvh, .glb, or .gltf")
                    return {"CANCELLED"}
                before_objs = set(bpy.data.objects)
                if ext == ".bvh":
                    bpy.ops.import_anim.bvh(filepath=str(path))
                elif ext in (".glb", ".gltf"):
                    bpy.ops.import_scene.gltf(filepath=str(path))
                else:
                    bpy.ops.import_scene.fbx(filepath=str(path))
                new_armatures = [
                    obj for obj in bpy.data.objects
                    if obj not in before_objs and obj.type == "ARMATURE"
                ]
                if not new_armatures:
                    self.report({"WARNING"}, f"Imported {path.name}, but no armature was created")
                    return {"FINISHED"}
                imported_arm = new_armatures[0]
                imported_from_file = True

            all_src_names = [b.name for b in imported_arm.data.bones]
            remapped_count = 0
            if imported_from_file:
                existing_names = set(all_src_names)
                for bone in list(imported_arm.data.bones):
                    mapped = _remap_bone_name(bone.name, all_src_names)
                    if mapped != bone.name and mapped not in existing_names:
                        existing_names.discard(bone.name)
                        bone.name = mapped
                        existing_names.add(mapped)
                        remapped_count += 1

            action = imported_arm.animation_data.action if imported_arm.animation_data else None
            if action is not None:
                _assign_action_with_slot(imported_arm, action)

            if target_arm is not None and target_arm is not imported_arm and action is not None:
                scene = context.scene
                fr = getattr(action, "frame_range", None)
                if fr is not None and len(fr) >= 2 and float(fr[1]) >= float(fr[0]):
                    start_f = int(math.floor(float(fr[0])))
                    end_f = int(math.ceil(float(fr[1])))
                else:
                    start_f = int(scene.frame_start)
                    end_f = int(scene.frame_end)
                end_f = max(start_f, end_f)
                frame_indices = list(range(start_f, end_f + 1))

                # Build matched (src_bone_name, dst_bone_name, canonical_name) pairs across armatures.
                src_names_now = [b.name for b in imported_arm.data.bones]
                dst_names_now = [
                    b.name for b in target_arm.data.bones if not _is_control_rig_bone(b.name, b)
                ]
                dst_by_canon: Dict[str, str] = {}
                for dname in dst_names_now:
                    dcanon = _remap_bone_name(dname, dst_names_now)
                    if dcanon not in dst_by_canon or dname == dcanon:
                        dst_by_canon[dcanon] = dname
                matched_bones: List[Tuple[str, str, str]] = []
                seen_dst: Set[str] = set()
                for sname in src_names_now:
                    if _is_control_rig_bone(sname):
                        continue
                    scanon = _remap_bone_name(sname, src_names_now)
                    dname = sname if (sname in target_arm.data.bones and not _is_control_rig_bone(sname)) else dst_by_canon.get(scanon)
                    if dname is not None and dname not in seen_dst:
                        matched_bones.append((sname, dname, scanon))
                        seen_dst.add(dname)

                # Compute automatic pelvis-height scale factor between source and calibrated target rigs.
                dst_calib = _resolve_armature_calibration(target_arm, scene=scene)
                src_arm_q0, src_arm_s0 = _mat_decompose_quat_scale_xyzw(imported_arm.matrix_world)
                dst_arm_q0, dst_arm_s0 = _mat_decompose_quat_scale_xyzw(target_arm.matrix_world)
                src_upright_q, src_r_tpose = _compute_armature_upright_and_tpose_corrections(
                    imported_arm, src_arm_q0, src_arm_s0, scene=scene
                )
                dst_upright_q, dst_r_tpose = _compute_armature_upright_and_tpose_corrections(
                    target_arm, dst_arm_q0, dst_arm_s0, calibration=dst_calib, scene=scene
                )
                src_pelvis_mm = _compute_armature_pelvis_height_mm(
                    imported_arm, src_arm_q0, src_arm_s0, rest_to_upright_q=src_upright_q
                )
                dst_pelvis_mm = _compute_armature_pelvis_height_mm(
                    target_arm, dst_arm_q0, dst_arm_s0, rest_to_upright_q=dst_upright_q, calibration=dst_calib
                )
                pelvis_scale = (
                    compute_pelvis_height_scale(
                        src_pelvis_mm / 1000.0 if src_pelvis_mm > 0 else None,
                        dst_pelvis_mm / 1000.0 if dst_pelvis_mm > 0 else None,
                    )
                    if self.scale_pelvis_height
                    else 1.0
                )

                extra_trans = _resolve_armature_extra_translation_bones(target_arm, scene=scene)
                sampled_rot: Dict[str, List[Tuple[float, float, float, float]]] = {
                    dname: [] for _s, dname, _c in matched_bones
                }
                sampled_loc: Dict[str, List[Tuple[float, float, float]]] = {
                    dname: []
                    for _s, dname, canon in matched_bones
                    if _bone_wants_translation_export(
                        target_arm, dname, canon, extra_translation_bones=extra_trans
                    )
                }
                prev_basis_q: Dict[str, Tuple[float, float, float, float]] = {}

                orig_frame = scene.frame_current
                try:
                    for frame in frame_indices:
                        scene.frame_set(frame)
                        depsgraph = context.evaluated_depsgraph_get()
                        depsgraph.update()
                        src_eval = imported_arm.evaluated_get(depsgraph)
                        dst_eval = target_arm.evaluated_get(depsgraph)
                        src_arm_q, src_arm_scale = _mat_decompose_quat_scale_xyzw(src_eval.matrix_world)
                        dst_arm_q, dst_arm_scale = _mat_decompose_quat_scale_xyzw(dst_eval.matrix_world)

                        for sname, dname, canon in matched_bones:
                            spbone = src_eval.pose.bones.get(sname)
                            dbone = target_arm.data.bones.get(dname)
                            if spbone is None or dbone is None:
                                continue

                            wants_loc = dname in sampled_loc
                            loc_canon, rot_canon = _sample_pose_bone_canonical_delta(
                                pbone=spbone,
                                wants_trans=wants_loc,
                                arm_q=src_arm_q,
                                arm_scale=src_arm_scale,
                                rest_to_upright_q=src_upright_q,
                                r_tpose_by_bone=src_r_tpose,
                            )
                            if wants_loc and canon in ("SKEL_Pelvis", "SKEL_ROOT"):
                                loc_canon = (
                                    loc_canon[0] * pelvis_scale,
                                    loc_canon[1] * pelvis_scale,
                                    loc_canon[2] * pelvis_scale,
                                )
                            # Convert T-pose canonical delta back into target armature's rest-relative delta
                            if dst_r_tpose:
                                dst_b_r = dst_r_tpose.get(dname, (0.0, 0.0, 0.0, 1.0))
                                dst_p_r = (
                                    dst_r_tpose.get(dbone.parent.name, (0.0, 0.0, 0.0, 1.0))
                                    if dbone.parent is not None
                                    else (0.0, 0.0, 0.0, 1.0)
                                )
                                rot_canon = _quat_normalize(
                                    _quat_mul(_quat_mul(_quat_conj(dst_p_r), rot_canon), dst_b_r)
                                )
                            dst_rest_q = _quat_obj_to_xyzw(dbone.matrix_local.to_quaternion())
                            dst_loc_basis, dst_rot_basis = retarget_canonical_delta_to_bone_basis(
                                loc_canon, rot_canon, dst_rest_q, dst_arm_q, dst_arm_scale
                            )
                            prev_q = prev_basis_q.get(dname)
                            if prev_q is not None and _quat_dot(prev_q, dst_rot_basis) < 0.0:
                                dst_rot_basis = (
                                    -dst_rot_basis[0],
                                    -dst_rot_basis[1],
                                    -dst_rot_basis[2],
                                    -dst_rot_basis[3],
                                )
                            prev_basis_q[dname] = dst_rot_basis
                            sampled_rot[dname].append(dst_rot_basis)
                            if wants_loc:
                                sampled_loc[dname].append(dst_loc_basis)

                    retargeted_action = bpy.data.actions.new(name=f"{action.name}_retargeted")
                    _assign_action_with_slot(target_arm, retargeted_action)

                    for _sname, dname, _canon in matched_bones:
                        dpbone = target_arm.pose.bones.get(dname)
                        if dpbone is not None:
                            dpbone.rotation_mode = "QUATERNION"

                    for idx_f, frame in enumerate(frame_indices):
                        for _sname, dname, _canon in matched_bones:
                            dpbone = target_arm.pose.bones.get(dname)
                            if dpbone is None or idx_f >= len(sampled_rot[dname]):
                                continue
                            qx, qy, qz, qw = sampled_rot[dname][idx_f]
                            dpbone.rotation_quaternion = Quaternion((qw, qx, qy, qz))
                            dpbone.keyframe_insert(data_path="rotation_quaternion", frame=frame)
                            if dname in sampled_loc and idx_f < len(sampled_loc[dname]):
                                dpbone.location = sampled_loc[dname][idx_f]
                                dpbone.keyframe_insert(data_path="location", frame=frame)
                finally:
                    scene.frame_set(orig_frame)

                if imported_from_file:
                    bpy.data.objects.remove(imported_arm, do_unlink=True)

                parity_str = ""
                if dst_calib is not None:
                    export_payload = _collect_blender_calibration_export_data(
                        scene,
                        {str(target_arm.get("backlot_role", "initiator")): target_arm},
                        calibration=dst_calib,
                    )
                    parity = validate_export_against_calibration(export_payload, dst_calib)
                    parity_str = (
                        f", parity={'OK' if parity['ok'] else 'WARN'} "
                        f"({parity['max_pos_err_mm']:.2f}mm/{parity['max_rot_err_deg']:.2f}deg)"
                    )
                    print(
                        f"[Backlot Retarget Parity] {target_arm.name}: ok={parity['ok']}, "
                        f"max_pos={parity['max_pos_err_mm']:.3f}mm, max_rot={parity['max_rot_err_deg']:.3f}deg, "
                        f"pelvis_scale={pelvis_scale:.3f}x ({src_pelvis_mm}mm -> {dst_pelvis_mm}mm)"
                    )

                self.report(
                    {"INFO"},
                    f"Retargeted '{retargeted_action.name}' onto '{target_arm.name}' "
                    f"({len(matched_bones)} bones, {len(frame_indices)} frames, "
                    f"pelvis_scale={pelvis_scale:.2f}x{parity_str})",
                )
            else:
                self.report(
                    {"INFO"},
                    f"Imported '{imported_arm.name}' ({remapped_count} bones remapped to rage9_biped_v1)",
                )
            return {"FINISHED"}

    class BACKLOT_OT_quick_pack_from_fbx(bpy.types.Operator):
        bl_idname = "backlot.quick_pack_from_fbx"
        bl_label = "Quick-Pack FBX/BVH/GLB (1-Click)"
        bl_description = (
            "Convert any Mixamo/Cascadeur/Rokoko/Sketchfab .fbx/.bvh/.glb/.gltf (or active armature) "
            "into a complete lint-clean drop-in pack folder (manifest.toml + clips/*.bclip) with auto loop & foot-lock detection"
        )
        bl_options = {"REGISTER", "UNDO"}

        filepath: bpy.props.StringProperty(  # type: ignore
            name="Source FBX/BVH/GLB",
            description="Optional .fbx, .bvh, .glb, or .gltf file (leave empty when using Active Armature)",
            subtype="FILE_PATH",
            default="",
        )
        filter_glob: bpy.props.StringProperty(  # type: ignore
            default="*.fbx;*.bvh;*.glb;*.gltf",
            options={"HIDDEN"},
        )
        glb_initiator: bpy.props.StringProperty(name="GLB initiator armature", default="")
        glb_target: bpy.props.StringProperty(name="GLB target armature", default="")
        glb_take: bpy.props.StringProperty(name="Shared GLB take (NLA track)", default="")
        use_active_armature: bpy.props.BoolProperty(  # type: ignore
            name="Use Active Armature",
            description="Pack the currently selected armature without importing a file",
            default=False,
        )
        pack_id: bpy.props.StringProperty(  # type: ignore
            name="Pack ID",
            description="Dot-namespaced pack ID (auto-derived if empty)",
            default="",
        )

        def invoke(self, context: Any, _event: Any) -> set:
            if self.use_active_armature:
                return self.execute(context)
            context.window_manager.fileselect_add(self)
            return {"RUNNING_MODAL"}

        def execute(self, context: Any) -> set:
            scene = context.scene
            fps = int(scene.render.fps) or 30
            prefs = _get_addon_prefs(context)
            cli_override = getattr(prefs, "backlot_cli_path", None) or None

            paired_arms = []
            pair = (self.glb_initiator.strip(), self.glb_target.strip(), self.glb_take.strip())
            if any(pair) and (self.use_active_armature or Path(self.filepath).suffix.lower() not in (".glb", ".gltf")):
                self.report({"ERROR"}, "Paired role and take selection requires a GLB or glTF file")
                return {"CANCELLED"}

            if not self.use_active_armature and self.filepath:
                src_path = Path(self.filepath)
                ext = src_path.suffix.lower()
                if ext == ".bvh":
                    out_dir = _resolve_export_dir(context, default_leaf=f"quickpack-{src_path.stem}")
                    res = quick_pack_from_bvh_file(
                        src_path,
                        out_dir,
                        pack_id=self.pack_id.strip() or None,
                    )
                    ok, msg = run_backlot_lint(res["manifest_path"], cli_override)
                    self.report(
                        {"INFO" if ok else "WARNING"},
                        f"Quick-Pack BVH -> {out_dir} (loop={res['looping']}, foot_markers={res['foot_markers_added']}, lint={'OK' if ok else msg[:80]})",
                    )
                    return {"FINISHED"}
                if ext not in (".fbx", ".glb", ".gltf"):
                    self.report({"ERROR"}, f"Expected .fbx, .bvh, .glb, or .gltf file, got '{ext}'")
                    return {"CANCELLED"}

                before_objs = set(bpy.data.objects)
                if ext in (".glb", ".gltf"):
                    bpy.ops.import_scene.gltf(filepath=str(src_path))
                else:
                    bpy.ops.import_scene.fbx(filepath=str(src_path))
                new_arms = [o for o in bpy.data.objects if o not in before_objs and o.type == "ARMATURE"]
                if not new_arms:
                    self.report({"ERROR"}, f"Imported {src_path.name} but found no armature")
                    return {"CANCELLED"}
                if ext in (".glb", ".gltf") and (any(pair) or len(new_arms) > 1):
                    paired_arms = new_arms
                else:
                    work_arm = new_arms[0]
                cleanup_objs = [o for o in bpy.data.objects if o not in before_objs]
                clip_stem = src_path.stem
            else:
                work_arm = context.active_object if (
                    context.active_object is not None and context.active_object.type == "ARMATURE"
                ) else next((o for o in scene.objects if o.type == "ARMATURE"), None)
                if work_arm is None:
                    self.report({"ERROR"}, "Select an Armature or choose an FBX/BVH file")
                    return {"CANCELLED"}
                cleanup_objs = []
                clip_stem = work_arm.name

            try:
                if paired_arms:
                    try:
                        scene_data = _paired_quick_pack(scene, paired_arms, *pair, clip_stem, self.pack_id.strip())
                        out_dir = _resolve_export_dir(context, default_leaf=f"quickpack-{scene_data.scene_id}")
                        manifest_path, _ = write_export_bundle(scene_data, out_dir)
                    except ValueError as exc:
                        self.report({"ERROR"}, str(exc))
                        return {"CANCELLED"}
                    _sync_export_dir(context, out_dir)
                    ok, msg = run_backlot_lint(manifest_path, cli_override)
                    self.report({"INFO" if ok else "WARNING"}, f"Paired take {pair[2]} -> {manifest_path} (lint={'OK' if ok else msg[:80]})")
                    return {"FINISHED"}

                all_names = [b.name for b in work_arm.data.bones]
                existing = set(all_names)
                for bone in list(work_arm.data.bones):
                    mapped = _remap_bone_name(bone.name, all_names)
                    if mapped != bone.name and mapped not in existing:
                        existing.discard(bone.name)
                        bone.name = mapped
                        existing.add(mapped)

                action = work_arm.animation_data.action if work_arm.animation_data else None
                if action is not None:
                    _assign_action_with_slot(work_arm, action)
                    fr = getattr(action, "frame_range", None)
                    if fr is not None and len(fr) >= 2 and float(fr[1]) >= float(fr[0]):
                        start_f = int(math.floor(float(fr[0])))
                        end_f = int(math.ceil(float(fr[1])))
                    else:
                        start_f, end_f = int(scene.frame_start), int(scene.frame_end)
                else:
                    start_f, end_f = int(scene.frame_start), int(scene.frame_end)

                end_f = max(start_f, end_f)
                clip_slug = re.sub(r"[^a-z0-9_]+", "_", clip_stem.lower()).strip("_") or "quick_clip"
                dur_sec = max(1, end_f - start_f) / float(fps)
                tmp_node = NodeData(
                    id=clip_slug,
                    start_frame=start_f,
                    end_frame=end_f,
                    duration_sec=dur_sec,
                    looping=False,
                )
                _rm, bclips, _cs, _pr, _sr = _extract_node_frame_data_single_pass(
                    scene=scene,
                    armatures_by_role={"initiator": work_arm},
                    node=tmp_node,
                    fps=fps,
                )
                clip = bclips["initiator"]
                resolved_pack_id = self.pack_id.strip() or f"quickpack.{clip_slug.replace('_', '-')}"
                scene_data, meta = build_quick_pack_scene_data(
                    clip=clip,
                    pack_id=resolved_pack_id,
                    pack_name=f"Quick Pack ({clip_stem})",
                    scene_id=clip_slug,
                    display_name=clip_stem.replace("_", " ").title(),
                    bones=[b.name for b in work_arm.data.bones],
                )
                out_dir = _resolve_export_dir(context, default_leaf=f"quickpack-{clip_slug}")
                manifest_path, _report_path = write_export_bundle(scene_data, out_dir)
                _sync_export_dir(context, out_dir)
                ok, msg = run_backlot_lint(manifest_path, cli_override)
                self.report(
                    {"INFO" if ok else "WARNING"},
                    f"Quick-Pack -> {manifest_path} (loop={meta['looping']}, foot_markers={meta['foot_markers_added']}, lint={'OK' if ok else msg[:80]})",
                )
                return {"FINISHED"}
            finally:
                for obj in cleanup_objs:
                    try:
                        bpy.data.objects.remove(obj, do_unlink=True)
                    except Exception:
                        pass

    class BACKLOT_OT_export_body_profile(bpy.types.Operator):
        bl_idname = "backlot.export_body_profile"
        bl_label = "Export body_profile.toml"
        bl_description = (
            "Measure the selected character mesh along canonical SKEL_* bones (95th-percentile "
            "anterior/posterior/lateral thicknesses in mm), auto-classify @role:aux.* bones, "
            "and write a lint-clean body_profile.toml"
        )

        body_id: bpy.props.StringProperty(  # type: ignore
            name="Body ID",
            description="Dot-namespaced body profile ID (e.g. acme.athletic-v1)",
            default="",
        )
        refit_mode: bpy.props.EnumProperty(  # type: ignore
            name="Default Garment Refit",
            items=[
                ("natural", "Natural", "Natural unrestrained silhouette"),
                ("compressed", "Compressed", "Tight supportive / compression fit"),
                ("squished", "Squished", "Snug form-fitting wrap"),
                ("rigid_armor", "RigidArmor", "Hard armor shell"),
            ],
            default="natural",
        )

        def execute(self, context: Any) -> set:
            scene = context.scene
            mesh_obj = None
            arm_obj = None
            active = context.active_object
            if active is not None and active.type == "MESH":
                mesh_obj = active
                if active.parent is not None and active.parent.type == "ARMATURE":
                    arm_obj = active.parent
            elif active is not None and active.type == "ARMATURE":
                arm_obj = active
                mesh_obj = next(
                    (o for o in scene.objects if o.type == "MESH" and o.parent == arm_obj),
                    None,
                )
            if mesh_obj is None:
                mesh_obj = next((o for o in context.selected_objects if o.type == "MESH"), None)
            if mesh_obj is None:
                self.report({"ERROR"}, "Select a character Mesh (or its parent Armature) to calibrate")
                return {"CANCELLED"}
            if arm_obj is None:
                for mod in getattr(mesh_obj, "modifiers", ()):
                    if getattr(mod, "type", "") == "ARMATURE" and getattr(mod, "object", None) is not None:
                        arm_obj = mod.object
                        break
            if arm_obj is None:
                arm_obj = next((o for o in scene.objects if o.type == "ARMATURE"), None)

            depsgraph = context.evaluated_depsgraph_get()
            depsgraph.update()
            mesh_eval = mesh_obj.evaluated_get(depsgraph)
            eval_data = mesh_eval.to_mesh()
            try:
                mw = mesh_eval.matrix_world
                verts = [
                    (float((mw @ v.co).x), float((mw @ v.co).y), float((mw @ v.co).z))
                    for v in eval_data.vertices
                ]
            finally:
                mesh_eval.to_mesh_clear()

            bone_positions: Dict[str, Tuple[float, float, float]] = {}
            bone_names: List[str] = []
            if arm_obj is not None:
                arm_eval = arm_obj.evaluated_get(depsgraph)
                bone_names = [b.name for b in arm_obj.data.bones]
                for pbone in arm_eval.pose.bones:
                    pos = (arm_eval.matrix_world @ pbone.matrix).to_translation()
                    bone_positions[pbone.name] = (float(pos.x), float(pos.y), float(pos.z))

            resolved_id = self.body_id.strip() or f"custom.{mesh_obj.name.lower()}"
            profile = measure_mesh_body_profile_pure(
                vertices=verts,
                bone_positions=bone_positions,
                bone_names=bone_names,
                body_id=resolved_id,
                name=mesh_obj.name,
                default_refit_mode=self.refit_mode,
            )
            toml_text = format_body_profile_toml(profile)
            out_dir = _resolve_export_dir(context, default_leaf="backlot-body-profiles")
            out_dir.mkdir(parents=True, exist_ok=True)
            slug = profile["body"]["id"].replace(".", "_")
            out_path = out_dir / f"{slug}_body_profile.toml"
            out_path.write_text(toml_text, encoding="utf-8")

            prefs = _get_addon_prefs(context)
            cli_override = getattr(prefs, "backlot_cli_path", None) or None
            ok, msg = run_backlot_lint(out_path, cli_override)
            m = profile["metrics_mm"]
            self.report(
                {"INFO" if ok else "WARNING"},
                f"Wrote {out_path} (chest={m['chest_anterior_mm']}/{m['chest_posterior_mm']}mm, "
                f"pelvis={m['pelvis_anterior_mm']}/{m['pelvis_posterior_mm']}mm, "
                f"aux={len(profile['aux_bones'])}, lint={'OK' if ok else msg[:80]})",
            )
            return {"FINISHED"}

    class BACKLOT_OT_preflight_check(bpy.types.Operator):
        bl_idname = "backlot.preflight_check"
        bl_label = "Preflight Check (1-Click)"
        bl_description = (
            "Validate armature scale/rot, spine/root completeness, socket parent-bone orientation, "
            ".bsdf bounds, and foot-floor height before exporting"
        )

        def execute(self, context: Any) -> set:
            scene = context.scene
            depsgraph = context.evaluated_depsgraph_get()
            depsgraph.update()

            armatures_info: List[Dict[str, Any]] = []
            for obj in scene.objects:
                if obj.type != "ARMATURE" or "backlot_role" not in obj:
                    continue
                arm_eval = obj.evaluated_get(depsgraph)
                rot_q, scale = _mat_decompose_quat_scale_xyzw(arm_eval.matrix_world)
                rot_deg = _quat_to_euler_xyz_deg(rot_q)
                foot_zs: List[float] = []
                for fb_name in ("SKEL_L_Foot", "SKEL_R_Foot"):
                    pb = _find_pose_bone_canonical(arm_eval, fb_name)
                    if pb is not None:
                        foot_zs.append(float((arm_eval.matrix_world @ pb.matrix).to_translation().z))
                armatures_info.append(
                    {
                        "name": obj.name,
                        "role": str(obj["backlot_role"]),
                        "scale": scale,
                        "rotation_deg": rot_deg,
                        "bones": [b.name for b in obj.data.bones],
                        "foot_min_z": min(foot_zs) if foot_zs else None,
                    }
                )

            sockets_info: List[Dict[str, Any]] = []
            for obj in scene.objects:
                if obj.type != "EMPTY":
                    continue
                sname = parse_socket_empty_name(obj.name)
                if sname is None:
                    continue
                pbone = (
                    str(obj.parent_bone).strip()
                    if getattr(obj, "parent_type", None) == "BONE" and getattr(obj, "parent_bone", "")
                    else str(obj.get("backlot_parent_bone", "")).strip()
                )
                rot_e = getattr(obj, "rotation_euler", None)
                srot = (
                    (math.degrees(float(rot_e.x)), math.degrees(float(rot_e.y)), math.degrees(float(rot_e.z)))
                    if rot_e is not None
                    else (0.0, 0.0, 0.0)
                )
                sockets_info.append(
                    {
                        "name": sname,
                        "parent_bone": pbone,
                        "kind": str(obj.get("backlot_socket_kind", "point")),
                        "rotation_deg": srot,
                        "entry_radius_m": obj.get("entry_radius_m", obj.get("backlot_entry_radius_m")),
                        "min_depth_m": obj.get("min_depth_m", obj.get("backlot_min_depth_m")),
                        "max_depth_m": obj.get("max_depth_m", obj.get("backlot_max_depth_m")),
                        "sdf_path": obj.get("sdf_path", obj.get("backlot_sdf_path")),
                        "anchor_landmark": obj.get("anchor_landmark", obj.get("backlot_anchor_landmark")),
                        "grasp_archetype": obj.get("grasp_archetype", obj.get("backlot_grasp_archetype")),
                    }
                )

            base_dir = str(getattr(scene, "backlot_export_dir", "") or "").strip() or None
            calib, role_arms = _collect_scene_calibration_and_arms(scene)
            preflight_clips: List[BclipData] = []
            calib_export_data: Optional[Dict[str, Any]] = None
            if role_arms:
                try:
                    extracted = extract_from_blender_scene(scene)
                    preflight_clips = [c for n in extracted.nodes for c in n.bclips.values()]
                    if calib is not None:
                        calib_export_data = _collect_blender_calibration_export_data(
                            scene, role_arms, sockets=extracted.sockets, clips=preflight_clips, calibration=calib
                        )
                except Exception:
                    if calib is not None:
                        calib_export_data = _collect_blender_calibration_export_data(
                            scene, role_arms, calibration=calib
                        )

            result = run_preflight_checks_pure(
                {
                    "unit_scale": float(scene.unit_settings.scale_length),
                    "fps": int(scene.render.fps),
                    "armatures": armatures_info,
                    "sockets": sockets_info,
                    "base_dir": base_dir,
                    "clips": preflight_clips,
                    "calibration": calib,
                    "calibration_export_data": calib_export_data,
                }
            )
            for issue in result["issues"]:
                print(
                    f"[Backlot Preflight] {issue['severity'].upper()} {issue['code']} "
                    f"({issue['target']}): {issue['message']} -> Fix: {issue['hint']}"
                )
            parity = result.get("calibration_parity")
            parity_tag = ""
            if isinstance(parity, dict):
                parity_tag = f" | parity {parity['max_pos_err_mm']:.2f}mm/{parity['max_rot_err_deg']:.2f}deg"
            if result["ok"] and result["warning_count"] == 0:
                self.report({"INFO"}, f"Backlot Preflight OK: 0 errors, 0 warnings{parity_tag} — ready to export!")
            elif result["ok"]:
                top = result["issues"][0]
                self.report(
                    {"WARNING"},
                    f"Preflight passed with {result['warning_count']} warning(s){parity_tag}: {top['message']} ({top['hint']})",
                )
            else:
                first_err = next(i for i in result["issues"] if i["severity"] == "error")
                self.report(
                    {"ERROR"},
                    f"Preflight failed ({result['error_count']} error(s)){parity_tag}: {first_err['message']} -> {first_err['hint']}",
                )
            return {"FINISHED"}

    _CORRIDOR_GIZMO_HANDLE: Any = None

    def _collect_scene_gizmo_data(scene: Any) -> Dict[str, Any]:
        corridors: List[Dict[str, Any]] = []
        landmarks: List[Dict[str, Any]] = []
        prop_previews: List[Dict[str, Any]] = []
        for obj in getattr(scene, "objects", ()):
            mw = obj.matrix_world
            pos = mw.to_translation()
            q = mw.to_quaternion()
            pos_t = (float(pos.x), float(pos.y), float(pos.z))
            rot_t = (float(q.x), float(q.y), float(q.z), float(q.w))
            if obj.type == "EMPTY":
                sname = parse_socket_empty_name(obj.name)
                if sname is not None:
                    kind = str(obj.get("backlot_socket_kind", "point")).strip().lower()
                    if kind == "corridor" or obj.get("entry_radius_x_m") is not None or obj.get("entry_radius_m") is not None:
                        raw_bend = obj.get("curve_bend_deg", obj.get("backlot_curve_bend_deg"))
                        bend_val = (
                            (float(raw_bend[0]), float(raw_bend[1]) if len(raw_bend) > 1 else 0.0)
                            if isinstance(raw_bend, (list, tuple)) and len(raw_bend) >= 1
                            else (0.0, 0.0)
                        )
                        raw_ko = obj.get("keep_out_normal_local", obj.get("backlot_keep_out_normal_local"))
                        ko_norm = (
                            (float(raw_ko[0]), float(raw_ko[1]), float(raw_ko[2]))
                            if isinstance(raw_ko, (list, tuple)) and len(raw_ko) >= 3
                            else None
                        )
                        raw_wps = obj.get("depth_waypoints", obj.get("backlot_depth_waypoints"))
                        wps: List[Any] = []
                        if isinstance(raw_wps, str) and raw_wps.strip().startswith("["):
                            try:
                                wps = json.loads(raw_wps)
                            except Exception:
                                wps = []
                        elif isinstance(raw_wps, (list, tuple)):
                            wps = list(raw_wps)
                        corridors.append(
                            {
                                "name": sname,
                                "world_pos": pos_t,
                                "world_rot_xyzw": rot_t,
                                "entry_radius_m": obj.get("entry_radius_m", obj.get("backlot_entry_radius_m")),
                                "entry_radius_x_m": obj.get("entry_radius_x_m", obj.get("backlot_entry_radius_x_m")),
                                "entry_radius_z_m": obj.get("entry_radius_z_m", obj.get("backlot_entry_radius_z_m")),
                                "funnel_depth_m": obj.get("funnel_depth_m", obj.get("backlot_funnel_depth_m")),
                                "funnel_flare_ratio": obj.get("funnel_flare_ratio", obj.get("backlot_funnel_flare_ratio")),
                                "min_depth_m": obj.get("min_depth_m", obj.get("backlot_min_depth_m")),
                                "max_depth_m": obj.get("max_depth_m", obj.get("backlot_max_depth_m")),
                                "curve_bend_deg": bend_val,
                                "depth_waypoints": wps,
                                "keep_out_normal_local": ko_norm,
                                "keep_out_clearance_m": obj.get("keep_out_clearance_m", obj.get("backlot_keep_out_clearance_m")),
                            }
                        )
                elif obj.name.startswith("LANDMARK_") or obj.get("backlot_landmark_id") or obj.get("backlot_custom_landmark_id"):
                    out_n = _quat_rotate_vec(rot_t, (0.0, -1.0, 0.0))
                    landmarks.append({"name": obj.name, "world_pos": pos_t, "outward_normal": out_n})
            if obj.name.startswith("PROP_PREVIEW_"):
                dims = getattr(obj, "dimensions", None)
                axis_len = max(0.06, float(max(dims)) * 0.5) if dims is not None and len(dims) == 3 else 0.08
                prop_previews.append(
                    {"name": obj.name, "world_pos": pos_t, "world_rot_xyzw": rot_t, "length_m": axis_len}
                )
        return {"corridors": corridors, "landmarks": landmarks, "prop_previews": prop_previews}

    def _draw_corridor_gizmos_callback() -> None:
        try:
            import gpu  # type: ignore
            from gpu_extras.batch import batch_for_shader  # type: ignore
        except ImportError:
            return
        scene = getattr(bpy.context, "scene", None)
        if scene is None:
            return
        batches = build_corridor_gizmo_batches(_collect_scene_gizmo_data(scene))
        if not batches:
            return
        try:
            shader = gpu.shader.from_builtin("UNIFORM_COLOR")
        except Exception:
            shader = gpu.shader.from_builtin("3D_UNIFORM_COLOR")
        gpu.state.blend_set("ALPHA")
        gpu.state.line_width_set(2.0)
        try:
            for item in batches:
                batch = batch_for_shader(shader, "LINES", {"pos": item["vertices"]})
                shader.bind()
                shader.uniform_float("color", item["color"])
                batch.draw(shader)
        finally:
            gpu.state.line_width_set(1.0)
            gpu.state.blend_set("NONE")

    def _disable_corridor_gizmos() -> bool:
        global _CORRIDOR_GIZMO_HANDLE
        if _CORRIDOR_GIZMO_HANDLE is not None:
            try:
                bpy.types.SpaceView3D.draw_handler_remove(_CORRIDOR_GIZMO_HANDLE, "WINDOW")
            except Exception:
                pass
            _CORRIDOR_GIZMO_HANDLE = None
            return True
        return False

    class BACKLOT_OT_build_control_rig(bpy.types.Operator):
        bl_idname = "backlot.build_control_rig"
        bl_label = "Build IK/FK Control Rig"
        bl_description = (
            "Layer non-deforming CTRL_* IK/FK hands/feet, poles, foot-roll pivots, chest/head aim, "
            "finger curl drivers, and PROP_PREVIEW socket toggle onto the active calibrated armature"
        )
        bl_options = {"REGISTER", "UNDO"}

        def execute(self, context: Any) -> set:
            arm_obj = context.active_object
            if arm_obj is None or arm_obj.type != "ARMATURE":
                arm_obj = next(
                    (o for o in context.scene.objects if o.type == "ARMATURE" and "backlot_role" in o),
                    None,
                )
            if arm_obj is None:
                self.report({"ERROR"}, "Select a Backlot Armature first")
                return {"CANCELLED"}
            try:
                this_dir = str(Path(__file__).resolve().parent)
                if this_dir not in sys.path:
                    sys.path.insert(0, this_dir)
                import create_starter_rig as csr  # type: ignore

                calib = _resolve_armature_calibration(arm_obj, scene=context.scene)
                summary = csr.build_calibrated_control_rig(arm_obj, calibration_dict=calib)
                self.report(
                    {"INFO"},
                    f"Layered control rig on '{arm_obj.name}': {summary['control_bone_count']} CTRL_* bones, "
                    f"{summary['constraints_added']} constraints ({summary['deform_bone_count']} deform bones untouched)",
                )
                return {"FINISHED"}
            except Exception as exc:
                self.report({"ERROR"}, f"Failed to build control rig: {exc}")
                return {"CANCELLED"}

    class BACKLOT_OT_pull_live_calibration(bpy.types.Operator):
        bl_idname = "backlot.pull_live_calibration"
        bl_label = "Pull Live Calibration (IPC)"
        bl_description = (
            "1-click TCP JSON-RPC pull of rig_calibration.json from live Backlot bridge (127.0.0.1:7879) "
            "and optionally build the engine-true 62-bone calibrated armature"
        )
        bl_options = {"REGISTER", "UNDO"}

        host: bpy.props.StringProperty(name="Host", default=DEFAULT_LIVE_IPC_HOST)  # type: ignore
        port: bpy.props.IntProperty(name="Port", default=DEFAULT_LIVE_IPC_PORT, min=1024, max=65535)  # type: ignore
        actor_raw: bpy.props.IntProperty(name="Actor Handle (0=Player)", default=0, min=0)  # type: ignore
        build_rig: bpy.props.BoolProperty(name="Build Calibrated Rig", default=True)  # type: ignore

        def execute(self, context: Any) -> set:
            out_dir = _resolve_export_dir(context, default_leaf="backlot-calibration")
            out_path = out_dir / "rig_calibration.json"
            try:
                calib = pull_live_rig_calibration(
                    host=self.host,
                    port=int(self.port),
                    actor_raw=int(self.actor_raw),
                    out_path=out_path,
                    timeout_sec=DEFAULT_LIVE_IPC_TIMEOUT_SEC,
                )
            except (ConnectionError, TimeoutError, OSError) as exc:
                self.report({"WARNING"}, str(exc))
                return {"CANCELLED"}
            except Exception as exc:
                self.report({"ERROR"}, f"Pull Live Calibration failed: {exc}")
                return {"CANCELLED"}

            context.scene["backlot_calibration_path"] = str(out_path)
            context.scene["backlot_calibration_profile"] = str(calib.get("engine_profile", "unknown"))

            arm_note = ""
            if self.build_rig:
                this_dir = str(Path(__file__).resolve().parent)
                if this_dir not in sys.path:
                    sys.path.insert(0, this_dir)
                import create_starter_rig as csr  # type: ignore

                arm_obj = csr.build_calibrated_rig(calib)
                arm_obj["backlot_calibration_path"] = str(out_path)
                arm_note = f", built '{arm_obj.name}' ({len(arm_obj.data.bones)} bones)"
            elif context.active_object is not None and context.active_object.type == "ARMATURE":
                context.active_object["backlot_calibration_path"] = str(out_path)
                context.active_object["backlot_calibration_json"] = json.dumps(calib)
                context.active_object["backlot_calibration_profile"] = str(calib.get("engine_profile", "unknown"))

            self.report(
                {"INFO"},
                f"Pulled live calibration '{calib.get('engine_profile')}' ({len(calib.get('bones', []))} bones) -> {out_path}{arm_note}",
            )
            return {"FINISHED"}

    class BACKLOT_OT_toggle_corridor_gizmos(bpy.types.Operator):
        bl_idname = "backlot.toggle_corridor_gizmos"
        bl_label = "Toggle Corridor & Landmark Gizmos"
        bl_description = (
            "Toggle lightweight 3D viewport overlay rendering elliptical corridor openings, flared funnels, "
            "Hermite depth waypoints, keep-out clearance cones, LANDMARK_* arrows, and PROP_PREVIEW_* vectors"
        )

        def execute(self, context: Any) -> set:
            global _CORRIDOR_GIZMO_HANDLE
            if _CORRIDOR_GIZMO_HANDLE is not None:
                _disable_corridor_gizmos()
                msg = "Backlot Corridor/Landmark Gizmos OFF"
            else:
                _CORRIDOR_GIZMO_HANDLE = bpy.types.SpaceView3D.draw_handler_add(
                    _draw_corridor_gizmos_callback, (), "WINDOW", "POST_VIEW"
                )
                msg = "Backlot Corridor/Landmark Gizmos ON"
            for window in getattr(context.window_manager, "windows", ()):
                for area in getattr(window.screen, "areas", ()):
                    if area.type == "VIEW_3D":
                        area.tag_redraw()
            self.report({"INFO"}, msg)
            return {"FINISHED"}

    class BACKLOT_OT_live_hot_reload(bpy.types.Operator):
        bl_idname = "backlot.live_hot_reload"
        bl_label = "Push & Live Hot-Reload (IPC)"
        bl_description = (
            "1-click pack export (with calibration parity & loop-seam checks) + TCP HotReloadPacks trigger on 127.0.0.1:7879"
        )

        host: bpy.props.StringProperty(name="Host", default=DEFAULT_LIVE_IPC_HOST)  # type: ignore
        port: bpy.props.IntProperty(name="Port", default=DEFAULT_LIVE_IPC_PORT, min=1024, max=65535)  # type: ignore

        def execute(self, context: Any) -> set:
            try:
                out_dir = _resolve_export_dir(context, default_leaf="backlot-export")
                data = extract_from_blender_scene(context.scene)
                calib, arms = _collect_scene_calibration_and_arms(context.scene)
                all_clips = [c for n in data.nodes for c in n.bclips.values()]
                calib_export = (
                    _collect_blender_calibration_export_data(
                        context.scene, arms, sockets=data.sockets, clips=all_clips, calibration=calib
                    )
                    if calib is not None
                    else None
                )
                manifest_path, _report_path = write_export_bundle(
                    data, out_dir, calibration=calib, calibration_export_data=calib_export
                )
                _sync_export_dir(context, out_dir)
            except Exception as exc:
                self.report({"ERROR"}, f"Pack export failed: {exc}")
                return {"CANCELLED"}

            try:
                ack = trigger_live_hot_reload(
                    host=self.host,
                    port=int(self.port),
                    timeout_sec=DEFAULT_LIVE_IPC_TIMEOUT_SEC,
                )
                self.report(
                    {"INFO" if ack.get("ok") else "WARNING"},
                    f"Exported {manifest_path.name} & live hot-reload: {ack.get('message', 'OK')}",
                )
            except (ConnectionError, TimeoutError, OSError) as exc:
                self.report(
                    {"WARNING"},
                    f"Exported {manifest_path} (live bridge offline at {self.host}:{self.port}: {exc})",
                )
            except Exception as exc:
                self.report({"WARNING"}, f"Exported {manifest_path} (hot-reload error: {exc})")
            return {"FINISHED"}

    class VIEW3D_PT_backlot_export(bpy.types.Panel):
        bl_label = "Backlot Scene Pack"
        bl_idname = "VIEW3D_PT_backlot_export"
        bl_space_type = "VIEW_3D"
        bl_region_type = "UI"
        bl_category = "Backlot"

        def draw(self, context: Any) -> None:
            layout = self.layout
            scene = context.scene

            # 1. Authoring Tools (1-Click)
            author_box = layout.box()
            author_box.label(text="1. Authoring Tools (1-Click)", icon="TOOL_SETTINGS")
            author_col = author_box.column(align=True)
            author_col.operator("backlot.pull_live_calibration", text="Pull Live Calibration (IPC)", icon="IMPORT")
            author_col.operator("backlot.build_control_rig", text="Build IK/FK Control Rig", icon="CON_KINEMATIC")
            author_col.operator(
                "backlot.toggle_corridor_gizmos",
                text="Hide Corridor Gizmos" if _CORRIDOR_GIZMO_HANDLE is not None else "Show Corridor Gizmos",
                icon="HIDE_OFF" if _CORRIDOR_GIZMO_HANDLE is not None else "GIZMO",
            )
            author_col.separator()
            author_col.operator("backlot.setup_role", text="Setup Actor Role", icon="ARMATURE_DATA")
            author_col.operator("backlot.import_animation", text="Retarget & Bake (FBX/BVH/Rigify/DAZ)", icon="IMPORT")
            author_col.operator("backlot.quick_pack_from_fbx", text="Quick-Pack FBX/BVH (1-Click)", icon="PACKAGE")
            author_col.operator("backlot.export_body_profile", text="Export body_profile.toml", icon="MESH_DATA")
            author_col.operator("backlot.add_contact_pin", text="Add Contact Pin", icon="EMPTY_AXIS")
            author_col.operator("backlot.add_socket", text="Add Mesh Socket", icon="EMPTY_ARROWS")
            author_col.operator("backlot.bake_local_sdf", text="Bake Local SDF", icon="MOD_SOLIDIFY")
            author_col.operator("backlot.set_contact_anchor", text="Set Contact Anchor", icon="LINKED")
            author_col.operator("backlot.mark_node", text="Mark Node", icon="MARKER_HLT")
            author_col.operator("backlot.add_window", text="Add Action Window", icon="TIME")
            author_col.operator("backlot.add_keyframe", text="Add Event Keyframe", icon="KEYFRAME_HLT")

            # 2. Export & Live Studio
            export_box = layout.box()
            export_box.label(text="2. Export & Live Studio", icon="EXPORT")
            export_box.prop(scene, "backlot_export_dir", text="Dir")
            export_col = export_box.column(align=True)
            export_col.operator("backlot.preflight_check", text="Preflight Check (1-Click)", icon="CHECKMARK")
            export_op = export_col.operator("export_scene.backlot_pack", text="Export & Lint Pack", icon="EXPORT")
            export_op.use_scene_dir = True
            export_col.operator("backlot.live_hot_reload", text="Push & Live Hot-Reload (IPC)", icon="FILE_REFRESH")
            export_col.operator("backlot.preview_studio", text="Preview in Backlot Studio", icon="PLAY")
            export_col.operator("backlot.import_studio_nudges", text="Import Studio Nudges", icon="IMPORT")
            if _STUDIO_PROC is not None and _STUDIO_PROC.poll() is None:
                export_col.operator("backlot.stop_studio", text=f"Stop Studio (:{_STUDIO_PORT})", icon="CANCEL")

            # 3. Scene Summary
            summary_box = layout.box()
            summary_box.label(text="3. Scene Summary", icon="INFO")
            role_names = _collect_scene_roles(scene)
            sorted_markers = sorted(scene.timeline_markers, key=lambda m: m.frame)
            node_ids = [
                m.name.split(":")[1]
                for m in sorted_markers
                if m.name.startswith("node:") and len(m.name.split(":")) >= 2
            ]
            pin_count = sum(1 for o in scene.objects if o.type == "EMPTY" and o.name.startswith("IKPIN_"))
            socket_count = sum(
                1 for o in scene.objects if o.type == "EMPTY" and parse_socket_empty_name(o.name) is not None
            )
            win_count = sum(1 for m in sorted_markers if m.name.startswith("win:"))
            kf_count = sum(1 for m in sorted_markers if m.name.startswith("kf:"))

            roles_text = ", ".join(role_names[:4]) + ("..." if len(role_names) > 4 else "") if role_names else "None"
            nodes_text = ", ".join(node_ids[:4]) + ("..." if len(node_ids) > 4 else "") if node_ids else "Auto (main_loop)"
            summary_box.label(text=f"Armatures ({len(role_names)}): {roles_text}", icon="ARMATURE_DATA")
            summary_box.label(text=f"Nodes ({len(node_ids)}): {nodes_text}", icon="MARKER_HLT")
            summary_box.label(
                text=f"IK Pins: {pin_count}  |  Sockets: {socket_count}  |  Win: {win_count}  |  KF: {kf_count}",
                icon="CONSTRAINT",
            )
            scale_ok = abs(float(scene.unit_settings.scale_length) - 1.0) <= 1e-4
            fps_ok = int(scene.render.fps) in (24, 30, 60)
            summary_box.label(
                text=f"FPS: {scene.render.fps}  |  Scale: {scene.unit_settings.scale_length:.2f}m",
                icon="CHECKMARK" if (scale_ok and fps_ok) else "ERROR",
            )

    def menu_func_export(self: Any, _context: Any) -> None:
        self.layout.operator(EXPORT_SCENE_OT_backlot_pack.bl_idname, text="Backlot Scene Pack (manifest.toml)")

    classes = (
        BacklotAddonPreferences,
        BACKLOT_OT_pull_live_calibration,
        BACKLOT_OT_build_control_rig,
        BACKLOT_OT_toggle_corridor_gizmos,
        BACKLOT_OT_live_hot_reload,
        BACKLOT_OT_setup_role,
        BACKLOT_OT_import_animation,
        BACKLOT_OT_quick_pack_from_fbx,
        BACKLOT_OT_export_body_profile,
        BACKLOT_OT_preflight_check,
        BACKLOT_OT_add_contact_pin,
        BACKLOT_OT_add_socket,
        BACKLOT_OT_bake_local_sdf,
        BACKLOT_OT_set_contact_anchor,
        BACKLOT_OT_mark_node,
        BACKLOT_OT_add_window,
        BACKLOT_OT_add_keyframe,
        BACKLOT_OT_import_studio_nudges,
        EXPORT_SCENE_OT_backlot_pack,
        BACKLOT_OT_preview_studio,
        BACKLOT_OT_stop_studio,
        VIEW3D_PT_backlot_export,
    )
    _CLASSES = classes

    def register() -> None:
        bpy.types.Scene.backlot_export_dir = bpy.props.StringProperty(
            name="Export Directory",
            description="Target directory for Backlot manifest.toml export and Studio nudge sync",
            subtype="DIR_PATH",
            default="",
        )
        for cls in classes:
            bpy.utils.register_class(cls)
        bpy.types.TOPBAR_MT_file_export.append(menu_func_export)

    def unregister() -> None:
        _disable_corridor_gizmos()
        _stop_studio_process()
        try:
            bpy.types.TOPBAR_MT_file_export.remove(menu_func_export)
        except Exception:
            pass
        for cls in reversed(classes):
            bpy.utils.unregister_class(cls)
        if hasattr(bpy.types.Scene, "backlot_export_dir"):
            del bpy.types.Scene.backlot_export_dir


def _build_demo_bsdf_bytes() -> bytes:
    """Build and verify a deterministic 16x16x16 sphere `.bsdf` v1 buffer (4,136 bytes)."""
    return bake_sdf_from_sampler(
        dims=(16, 16, 16),
        voxel_size_mm=10.0,
        origin_local=(-0.075, -0.075, -0.075),
        parent_bone_id=0,
        sampler_fn=lambda p: math.sqrt(p[0] * p[0] + p[1] * p[1] + p[2] * p[2]) - 0.05,
    )


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Backlot Blender-to-manifest.toml exporter")
    parser.add_argument("--demo-export", type=Path, help="Write a validated demo pack to OUT_DIR")
    parser.add_argument("--convert-bvh", type=Path, help="Convert a BVH file into a verified .bclip + starter manifest.toml")
    parser.add_argument("--out", type=Path, default=None, help="Output directory for --convert-bvh")
    parser.add_argument(
        "--up-axis",
        type=str,
        choices=("auto", "y", "z"),
        default="auto",
        help="Override BVH up-axis conversion for --convert-bvh (default: auto)",
    )
    parser.add_argument(
        "--unit-scale",
        type=float,
        default=None,
        help="Override BVH unit scale to meters for --convert-bvh (e.g. 0.01 for cm, default: auto)",
    )
    parser.add_argument("--test-bsdf", action="store_true", help="Run standalone .bsdf v1 serialization & verification checks")
    parser.add_argument("--lint", action="store_true", help="Run backlot-cli lint automatically after export")
    parser.add_argument("--lint-bin", type=str, default=None, help="Optional path to backlot-cli binary")
    args = parser.parse_args(argv)

    if args.convert_bvh:
        out_dir = args.out if args.out is not None else args.convert_bvh.parent / f"{args.convert_bvh.stem}_pack"
        bclip_path, manifest_path, info = convert_bvh_file_to_pack(
            args.convert_bvh, out_dir, up_axis=args.up_axis, unit_scale=args.unit_scale
        )
        print(
            f"[backlot-export] converted {args.convert_bvh} -> {bclip_path} "
            f"({info['bone_count']} bones, {info['frame_count']} frames @ {info['fps']} fps, "
            f"checksum={info['checksum_fnv1a64']:#018x})"
        )
        print(f"[backlot-export] wrote {manifest_path}")
        if args.lint or args.lint_bin:
            ok, output = run_backlot_lint(manifest_path, args.lint_bin)
            print(output)
            return 0 if ok else 1
        return 0

    if args.test_bsdf:
        bsdf_bytes = _build_demo_bsdf_bytes()
        info = verify_bsdf_bytes(bsdf_bytes)
        assert info["byte_size"] == 4136, f"Expected 4136 bytes, got {info['byte_size']}"
        print(
            f"[backlot-export] bsdf self-test OK: {info['dims']} -> {info['byte_size']} bytes, "
            f"checksum={info['checksum_fnv1a64']:#018x}"
        )
        if not args.demo_export:
            return 0

    if args.demo_export:
        manifest_path, report_path = write_export_bundle(build_demo_scene(), args.demo_export)
        bsdf_path = args.demo_export / "sdfs" / "demo_sphere.bsdf"
        bsdf_path.parent.mkdir(parents=True, exist_ok=True)
        bsdf_bytes = _build_demo_bsdf_bytes()
        bsdf_info = verify_bsdf_bytes(bsdf_bytes)
        bsdf_path.write_bytes(bsdf_bytes)
        print(f"[backlot-export] wrote {manifest_path}")
        print(f"[backlot-export] wrote {report_path}")
        print(f"[backlot-export] wrote {bsdf_path} ({bsdf_info['byte_size']} bytes, verified)")
        if args.lint or args.lint_bin:
            ok, output = run_backlot_lint(manifest_path, args.lint_bin)
            print(output)
            return 0 if ok else 1
        return 0

    parser.print_help()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
