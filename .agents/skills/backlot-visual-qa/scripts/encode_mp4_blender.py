"""Zero-dependency H.264 MP4 encoder using Blender's bundled Video Sequence Editor (VSE)."""

import glob
import os
import sys
import bpy


def main() -> None:
    argv = sys.argv
    if "--" not in argv:
        raise SystemExit("Usage: blender --background --python encode_mp4_blender.py -- <frames_dir> <out_mp4> <fps>")
    args = argv[argv.index("--") + 1 :]
    if len(args) < 3:
        raise SystemExit("Expected 3 arguments: <frames_dir> <out_mp4> <fps>")
    frames_dir = os.path.abspath(args[0])
    out_mp4 = os.path.abspath(args[1])
    fps = int(float(args[2]))

    frames = sorted(glob.glob(os.path.join(frames_dir, "frame_*.png")))
    if not frames:
        raise SystemExit(f"No frame_*.png files found in {frames_dir}")

    # Probe image dimensions from first frame
    img0 = bpy.data.images.load(frames[0])
    w, h = img0.size[0], img0.size[1]
    bpy.data.images.remove(img0)
    # H.264 requires even dimensions
    w = max(2, w - (w % 2))
    h = max(2, h - (h % 2))

    scene = bpy.context.scene
    scene.sequence_editor_clear()
    seq = scene.sequence_editor_create()

    strip = seq.strips.new_image(
        name="CapturedFrames",
        filepath=frames[0],
        channel=1,
        frame_start=1,
    ) if hasattr(seq, "strips") else seq.sequences.new_image(
        name="CapturedFrames",
        filepath=frames[0],
        channel=1,
        frame_start=1,
    )
    for fp in frames[1:]:
        strip.elements.append(os.path.basename(fp))

    scene.frame_start = 1
    scene.frame_end = len(frames)
    r = scene.render
    r.resolution_x = w
    r.resolution_y = h
    r.resolution_percentage = 100
    r.fps = fps
    r.use_sequencer = True
    if hasattr(r.image_settings, "media_type"):
        r.image_settings.media_type = 'VIDEO'
    else:
        r.image_settings.file_format = 'FFMPEG'
    r.ffmpeg.format = 'MPEG4'
    r.ffmpeg.codec = 'H264'
    r.ffmpeg.constant_rate_factor = 'MEDIUM'
    os.makedirs(os.path.dirname(os.path.abspath(out_mp4)), exist_ok=True)
    r.filepath = out_mp4
    bpy.ops.render.render(animation=True)
    print(f"ENCODED_MP4={out_mp4} FRAMES={len(frames)} SIZE={os.path.getsize(out_mp4)}")


if __name__ == "__main__":
    main()
