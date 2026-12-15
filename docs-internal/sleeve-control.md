# Left sleeve control for #82

Run from the repository root with Python 3.11+ and a fresh output directory.

```powershell
python tools/dev/sleeve_control.py .cache/sleeve-control
python tools/dev/test_sleeve_control.py
```

The original shoulder-to-wrist garment has a raised dorsal tab on the left
cuff. Its only material uses an opaque red/cyan BC1 checker. The versioned
`control.json` identifies the mesh and diffuse map by filename and SHA-256.
Keep the generated files local. This is offline builder input only. The
numeric bend test exercises the exported palette and weights. Native asset
conversion, actor isolation and retail rendering still require separate proof.
