$code = @"
using System;
using System.IO;
using System.Collections.Generic;

public struct Q {
    public float X, Y, Z, W;
    public Q(float x, float y, float z, float w) { X = x; Y = y; Z = z; W = w; }
    public static Q Identity { get { return new Q(0, 0, 0, 1); } }
    public static Q FromAxisAngle(float ax, float ay, float az, float deg) {
        float rad = deg * (float)Math.PI / 180f;
        float half = rad * 0.5f;
        float s = (float)Math.Sin(half);
        float c = (float)Math.Cos(half);
        return Normalize(new Q(ax * s, ay * s, az * s, c));
    }
    public static Q Mul(Q a, Q b) {
        return Normalize(new Q(
            a.W*b.X + a.X*b.W + a.Y*b.Z - a.Z*b.Y,
            a.W*b.Y - a.X*b.Z + a.Y*b.W + a.Z*b.X,
            a.W*b.Z + a.X*b.Y - a.Y*b.X + a.Z*b.W,
            a.W*b.W - a.X*b.X - a.Y*b.Y - a.Z*b.Z
        ));
    }
    public static Q Normalize(Q q) {
        float l = (float)Math.Sqrt(q.X*q.X + q.Y*q.Y + q.Z*q.Z + q.W*q.W);
        if (l < 1e-8f) return Identity;
        return new Q(q.X/l, q.Y/l, q.Z/l, q.W/l);
    }
}

public static class FlossBclipGen {
    static short QHalfMm(float m) {
        float v = (float)Math.Round(m * 2000f);
        if (v > 32767f) v = 32767f;
        if (v < -32767f) v = -32767f;
        return (short)v;
    }
    static short QQuat(float c) {
        float v = (float)Math.Round(c * 32767f);
        if (v > 32767f) v = 32767f;
        if (v < -32767f) v = -32767f;
        return (short)v;
    }
    static ulong Fnv1a64(byte[] data) {
        ulong h = 0xcbf29ce484222325UL;
        foreach (byte b in data) {
            h ^= b;
            h *= 0x00000100000001b3UL;
        }
        return h;
    }
    static float Cos(float x) { return (float)Math.Cos(x); }
    static float Sin(float x) { return (float)Math.Sin(x); }

    public static void Generate(string outPath) {
        // Canonical Backlot z_up_rh (+X=Left, -Y=Forward, +Z=Up).
        // Authentic 4-beat Floss cycle: 96 frames @ 60fps = 1.600s seamless loop (~150 BPM).
        const ushort fps = 60;
        const uint frames = 96;
        const uint durationMs = 1600;
        const ushort flags = 1; // LOOPING

        // Canonical bone IDs (rage9_biped_v1) — omit SKEL_ROOT so Arthur keeps his exact gameplay facing!
        // SKEL_Pelvis translation is automatically propagated to sibling SKEL_Spine_Root by Backlot's RAGE 8 adapter.
        ushort[] boneIds = new ushort[] {
            11816, // SKEL_Pelvis      (hasT + hasR)
            23553, // SKEL_Spine0      (hasR)
            24817, // SKEL_Spine2      (hasR)
            31086, // SKEL_Head        (hasR)
            45509, // SKEL_L_UpperArm  (hasR)
            61163, // SKEL_L_Forearm   (hasR)
            40269, // SKEL_R_UpperArm  (hasR)
            28252, // SKEL_R_Forearm   (hasR)
            58271, // SKEL_L_Thigh     (hasR)
            63931, // SKEL_L_Calf      (hasR)
            51826, // SKEL_R_Thigh     (hasR)
            36864, // SKEL_R_Calf      (hasR)
        };

        var pelvisT = new float[frames][];
        var rots = new Q[boneIds.Length][];
        for (int b = 0; b < boneIds.Length; b++) rots[b] = new Q[frames];

        for (int f = 0; f < frames; f++) {
            float u = (float)f / frames; // [0, 1)
            float w1 = 2f * (float)Math.PI * u;      // 1 cycle per 4 beats (front/back arm swap)
            float w2 = 4f * (float)Math.PI * u;      // 2 cycles per 4 beats (left-right hip/arm swing!)
            float w4 = 8f * (float)Math.PI * u;      // 4 beats (subtle knee bounce!)

            // Smooth sinusoidal swing (no angular velocity spikes!)
            float swing = Cos(w2);
            // Smooth front/back clearance per arm: switches ONLY when that arm is swung far out to its own side!
            float frontBackL = Cos(w1);
            float frontBackR = Sin(w1);
            float bounce = 0.5f * (1f - Cos(w4));

            // 0) SKEL_Pelvis: lateral hip sway +/- 0.11m + rhythmic tilt & yaw (rest-relative delta!)
            pelvisT[f] = new float[] { 0.11f * swing, 0.0f, -0.022f * bounce };
            Q pelvY = Q.FromAxisAngle(0, 1, 0, -10f * swing);
            Q pelvZ = Q.FromAxisAngle(0, 0, 1, -12f * swing);
            rots[0][f] = Q.Mul(pelvZ, pelvY);

            // 1) SKEL_Spine0: keep shoulders wide & level while hips whip underneath!
            rots[1][f] = Q.Mul(
                Q.FromAxisAngle(0, 0, 1, 9f * swing),
                Q.FromAxisAngle(0, 1, 0, 8f * swing)
            );

            // 2) SKEL_Spine2: subtle counter-twist
            rots[2][f] = Q.Mul(
                Q.FromAxisAngle(0, 0, 1, 3f * swing),
                Q.FromAxisAngle(0, 1, 0, 3f * swing)
            );

            // 3) SKEL_Head: keep head level & facing forward with rhythmic bob
            rots[3][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, 4f * bounce),
                Q.FromAxisAngle(0, 1, 0, -4f * swing)
            );

            // 4) SKEL_L_UpperArm:
            //    Straight arm hanging down (-48 deg) swinging wide (+/-26 deg);
            //    +/-34 deg front/back clearance + live self-collision capsule keeps coat/gunbelt 100% clear!
            float lArmY = -48f - 26f * swing;
            float lArmX = 34f * frontBackL;
            rots[4][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, lArmX),
                Q.FromAxisAngle(0, 1, 0, lArmY)
            );

            // 5) SKEL_L_Forearm: keep natural wrist/elbow roll (no twisted hands!)
            rots[5][f] = Q.Identity;

            // 6) SKEL_R_UpperArm:
            float rArmY = 48f - 26f * swing;
            float rArmX = 34f * frontBackR;
            rots[6][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, rArmX),
                Q.FromAxisAngle(0, 1, 0, rArmY)
            );

            // 7) SKEL_R_Forearm: keep natural wrist/elbow roll (no twisted hands!)
            rots[7][f] = Q.Identity;

            // 8..11) Thighs & Calves: counter-angle thighs as pelvis shifts laterally + natural forward knee bend
            // (In z_up_rh with +X=Left, -Y=Forward, +Z=Up: -X bends thigh forward, +X bends calf backward!)
            float kneeBend = 14f + 10f * bounce;
            rots[8][f] = Q.Mul(
                Q.FromAxisAngle(0, 1, 0, 12f * swing),
                Q.FromAxisAngle(1, 0, 0, -0.55f * kneeBend)
            );
            rots[9][f] = Q.FromAxisAngle(1, 0, 0, kneeBend);

            rots[10][f] = Q.Mul(
                Q.FromAxisAngle(0, 1, 0, 12f * swing),
                Q.FromAxisAngle(1, 0, 0, -0.55f * kneeBend)
            );
            rots[11][f] = Q.FromAxisAngle(1, 0, 0, kneeBend);
        }

        using (var ms = new MemoryStream())
        using (var bw = new BinaryWriter(ms)) {
            bw.Write(new byte[] { (byte)'B', (byte)'C', (byte)'L', (byte)'P' });
            bw.Write((ushort)1);              // version
            bw.Write(flags);                  // LOOPING
            bw.Write(fps);
            bw.Write((ushort)boneIds.Length);
            bw.Write(frames);
            bw.Write((ushort)0);              // markers
            bw.Write((ushort)0);              // reserved
            bw.Write(durationMs);
            bw.Write(0xF1055DA0C11B0005UL); // clip_id_hash

            // Track table (Pelvis T+R, others R-only)
            for (int b = 0; b < boneIds.Length; b++) {
                bw.Write(boneIds[b]);
                bw.Write((ushort)(b == 0 ? 3 : 2));
            }

            // Track payloads
            for (int b = 0; b < boneIds.Length; b++) {
                if (b == 0) {
                    for (int f = 0; f < frames; f++) {
                        bw.Write(QHalfMm(pelvisT[f][0]));
                        bw.Write(QHalfMm(pelvisT[f][1]));
                        bw.Write(QHalfMm(pelvisT[f][2]));
                    }
                }
                for (int f = 0; f < frames; f++) {
                    Q q = rots[b][f];
                    bw.Write(QQuat(q.X));
                    bw.Write(QQuat(q.Y));
                    bw.Write(QQuat(q.Z));
                    bw.Write(QQuat(q.W));
                }
            }

            byte[] payload = ms.ToArray();
            ulong checksum = Fnv1a64(payload);
            byte[] finalBytes = new byte[payload.Length + 8];
            Buffer.BlockCopy(payload, 0, finalBytes, 0, payload.Length);
            Buffer.BlockCopy(BitConverter.GetBytes(checksum), 0, finalBytes, payload.Length, 8);
            File.WriteAllBytes(outPath, finalBytes);
            Console.WriteLine("Wrote {0} ({1} bytes, {2} bones, {3} frames @ {4}fps)", outPath, finalBytes.Length, boneIds.Length, frames, fps);
        }
    }
}
"@
Add-Type -TypeDefinition $code
[FlossBclipGen]::Generate("c:\dev\backlot\showcase\phase1-pocs\floss-emote\packs\backlot.poc.floss\clips\backlot_floss_initiator.bclip")
