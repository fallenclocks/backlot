# Single-entry RSC8 texture experiment

**offline-only**. This Python 3.9+ tool builds a private structural test resource.
It does not register, mount, deploy, or render anything. A round trip proves
the layout and retained bytes only. Retail acceptance remains unverified.
Keep templates, generated files and private reports outside the repository.

Use an existing private output directory and a unique lowercase name starting
with `bl_`. Supply a local template YTD or a ZIP containing one YTD or two
byte-identical copies. The reader never extracts ZIP paths. For example, with
environment variables pointing to local inputs, run

```powershell
python -B tools/dev/rsc8_texture.py inspect $env:BACKLOT_RSC8_TEMPLATE
python -B tools/dev/rsc8_texture.py build $env:BACKLOT_RSC8_TEMPLATE --name bl_checker --out-dir $env:BACKLOT_RSC8_OUT
python -B tools/dev/rsc8_texture.py build $env:BACKLOT_RSC8_TEMPLATE --name bl_ube --out-dir $env:BACKLOT_RSC8_OUT --dds "$env:BACKLOT_PRIVATE_SETS/UBE/hands-diffuse.dds"
python -B tools/dev/test_rsc8_texture.py -v
```

The template profile is RSC8 version 2 with 336 system bytes and 393,216
graphics bytes after raw DEFLATE. Only this observed flag combination is
supported. The single dictionary entry has a padded 32-byte name slot, a
lowercase JOAAT hash and a BC3 descriptor. Eight consecutive row-major mips
from 512 square through 4 square occupy 349,520 bytes. The last 43,696 bytes
must be zero. Comparing each level's mean RGB565 block colors with the prior
level's 2 by 2 block averages gave mean absolute errors of 1.11 to 1.67 on
a 255 scale in the local template. The builder rejects inconsistent chains.

With no DDS the tool generates an asymmetric opaque BC3 checker. For a square
DX10 BC7 input it copies the eight matching mips verbatim and sets the DXGI
byte to 98 for UNORM or 99 for sRGB. No resize, recoloring or block encoding
is needed. The JSON includes source hashes, output name/hash, format, byte
length, and each mip's offset, length and SHA-256. The tool parses and checks
the result before exclusive creation and inspects it again after writing.
Name checks cover the source entry and local YTD filenames, not a retail
registry.

The private test runs only with both template and body-set variables set.
The local run accepted UBE hands (8192 square) and HIMBO0-TNG and HIMBO1-TNG
feet (4096 square). Both HIMBO hand files are 2048 by 1024 and lack the
required square mips. They are rejected without writing output. A rectangular
resource needs a separately validated native layout.

