"""Child process adapter for a separately installed, user-selected HKX reader.

Only plain JSON crosses the process boundary. The reader is trusted local
Python code, not a sandboxed service.
"""

import json
import sys


def main(directory, skeleton_path, motion_path):
    sys.path.insert(0, directory)
    import anim_skyrim

    skeleton = anim_skyrim.load_skyrim_skeleton(skeleton_path)
    animation = anim_skyrim.load_skyrim_animation(motion_path)
    if skeleton is None or animation is None:
        raise ValueError("reader returned no skeleton or motion")
    json.dump({
        "skeleton": {key: getattr(skeleton, key) for key in
                     ("name", "bones", "parents", "reference_pose")},
        "animation": {key: getattr(animation, key) for key in
                      ("original_skeleton_name", "blend_hint", "num_frames", "num_tracks",
                       "duration", "frame_duration", "bone_names", "tracks")},
    }, sys.stdout, default=vars, allow_nan=False, separators=(",", ":"))


if __name__ == "__main__":
    main(*sys.argv[1:])
