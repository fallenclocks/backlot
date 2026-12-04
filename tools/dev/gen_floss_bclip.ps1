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
    public static Q Conjugate(Q q) {
        return new Q(-q.X, -q.Y, -q.Z, q.W);
    }
    public static float Dot(Q a, Q b) {
        return a.X*b.X + a.Y*b.Y + a.Z*b.Z + a.W*b.W;
    }
    public static Q Neg(Q q) {
        return new Q(-q.X, -q.Y, -q.Z, -q.W);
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
    static float Tanh(float x) { return (float)Math.Tanh(x); }

    public static void Generate(string outPath) {
        // Canonical Backlot z_up_rh (+X=Left, -Y=Forward, +Z=Up).
        // Authentic 4-beat Backpack Kid Floss cycle: 96 frames @ 60fps = 1.600s seamless loop (~150 BPM).
        // Verified RDR2 crSkeletonData conjugation (canonical_quat_to_rage_obj_delta / canonical_vec_to_rage_obj_delta):
        //   - At whip = +1: pelvisT.x = -0.140 -> delta_obj.x = +0.140 (+X_rest) while BOTH arms whip to -X_rest
        //     (true contralateral hip-vs-arm opposition!).
        //   - At whip = -1: pelvisT.x = +0.140 -> delta_obj.x = -0.140 (-X_rest) while BOTH arms whip to +X_rest.
        const ushort fps = 60;
        const uint frames = 96;
        const uint durationMs = 1600;
        const ushort flags = 1; // LOOPING

        // All 21 canonical rage9_biped_v1 bones (omitting SKEL_ROOT so Arthur keeps his exact gameplay facing!).
        // SKEL_Pelvis translation is automatically propagated to sibling SKEL_Spine_Root by Backlot's RAGE 8 adapter.
        ushort[] boneIds = new ushort[] {
            11816, // 0:  SKEL_Pelvis      (hasT + hasR)
            23553, // 1:  SKEL_Spine0      (hasR)
            24816, // 2:  SKEL_Spine1      (hasR)
            24817, // 3:  SKEL_Spine2      (hasR)
            24818, // 4:  SKEL_Spine3      (hasR)
            39317, // 5:  SKEL_Neck_1      (hasR)
            31086, // 6:  SKEL_Head        (hasR)
            64729, // 7:  SKEL_L_Clavicle  (hasR)
            45509, // 8:  SKEL_L_UpperArm  (hasR)
            61163, // 9:  SKEL_L_Forearm   (hasR)
            18905, // 10: SKEL_L_Hand      (hasR)
            10706, // 11: SKEL_R_Clavicle  (hasR)
            40269, // 12: SKEL_R_UpperArm  (hasR)
            28252, // 13: SKEL_R_Forearm   (hasR)
            57005, // 14: SKEL_R_Hand      (hasR)
            58271, // 15: SKEL_L_Thigh     (hasR)
            63931, // 16: SKEL_L_Calf      (hasR)
            14201, // 17: SKEL_L_Foot      (hasR)
            51826, // 18: SKEL_R_Thigh     (hasR)
            36864, // 19: SKEL_R_Calf      (hasR)
            52301, // 20: SKEL_R_Foot      (hasR)
        };

        var pelvisT = new float[frames][];
        var rots = new Q[boneIds.Length][];
        for (int b = 0; b < boneIds.Length; b++) rots[b] = new Q[frames];

        float tanhNorm = Tanh(1.55f);

        for (int f = 0; f < frames; f++) {
            float u = (float)f / frames;             // [0, 1)
            float w1 = 2f * (float)Math.PI * u;      // 1 cycle per 4 beats (front/back arm swap)
            float w2 = 4f * (float)Math.PI * u;      // 2 cycles per 4 beats (left-right hip/arm whip)
            float w4 = 8f * (float)Math.PI * u;      // 4 beats (rhythmic knee bounce)

            // Crisp C-infinity Backpack Kid whip timing (snappy beat hit instead of mushy sine).
            float whip = Tanh(1.55f * Cos(w2)) / tanhNorm;
            // Front/back clearance per arm: switches ONLY when that arm is swung far outside to its own side!
            float frontBackL = Cos(w1);
            float frontBackR = Sin(w1);
            // 4-beat rhythmic knee bounce [0, 1].
            float bounce = 0.5f * (1f - Cos(w4));

            // 0) SKEL_Pelvis: true contralateral lateral hip push (-0.140 * whip -> delta_obj.x = +0.140 * whip),
            //    athletic drop (-3.6..-5.8 cm) for comfortable knee-bend slack, crisp pop tilt & lead yaw.
            pelvisT[f] = new float[] { -0.140f * whip, 0.0f, -0.036f - 0.022f * bounce };
            Q pelvY = Q.FromAxisAngle(0, 1, 0, -9f * whip);
            Q pelvZ = Q.FromAxisAngle(0, 0, 1, 11f * whip);
            Q pelvQ = Q.Mul(pelvZ, pelvY);
            rots[0][f] = pelvQ;

            // 1..4) SKEL_Spine0..3: authentic torso isolation S-curve!
            //    Spine0 & Spine1 counter pelvis tilt & yaw so the ribcage stays centered & square;
            //    Spine2 & Spine3 re-level shoulders cleanly (cumulative Y = 0 deg, Z = 0 deg) with +2 deg chest groove.
            rots[1][f] = Q.Mul(
                Q.FromAxisAngle(0, 0, 1, -6f * whip),
                Q.FromAxisAngle(0, 1, 0, 7f * whip)
            );
            rots[2][f] = Q.Mul(
                Q.FromAxisAngle(0, 0, 1, -4f * whip),
                Q.FromAxisAngle(0, 1, 0, 5f * whip)
            );
            rots[3][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, 1.0f * bounce),
                Q.Mul(
                    Q.FromAxisAngle(0, 0, 1, -1.0f * whip),
                    Q.FromAxisAngle(0, 1, 0, -2.0f * whip)
                )
            );
            rots[4][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, 1.0f * bounce),
                Q.FromAxisAngle(0, 1, 0, -1.0f * whip)
            );

            // 5..6) SKEL_Neck_1 & SKEL_Head: deadpan, level, straight-ahead gaze with subtle +3.5 deg total beat nod.
            rots[5][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, 0.5f * bounce),
                Q.FromAxisAngle(0, 1, 0, 0.5f * whip)
            );
            rots[6][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, 1.0f * bounce),
                Q.FromAxisAngle(0, 1, 0, -0.5f * whip)
            );

            // 7..10) Left Arm: subtle athletic clavicle follow-through, snappy straight-arm whip across midline,
            //        tiny 5 deg inward forearm micro-bend (zero wrist twist), steady neutral hand.
            rots[7][f] = Q.Mul(
                Q.FromAxisAngle(0, 0, 1, 3.0f * frontBackL),
                Q.FromAxisAngle(0, 1, 0, -3.5f * whip)
            );
            float lArmY = -72f - 34f * whip;
            float lArmX = 36f * frontBackL;
            // Apply rotY (hang + lateral whip) first, THEN rotX (clean front/back clearance without distorting hang plane).
            rots[8][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, lArmX),
                Q.FromAxisAngle(0, 1, 0, lArmY)
            );
            rots[9][f] = Q.FromAxisAngle(0, 1, 0, -5f);
            rots[10][f] = Q.Identity;

            // 11..14) Right Arm: mirror athletic clavicle, snappy straight-arm whip, 5 deg inward micro-bend, steady hand.
            rots[11][f] = Q.Mul(
                Q.FromAxisAngle(0, 0, 1, -3.0f * frontBackR),
                Q.FromAxisAngle(0, 1, 0, -3.5f * whip)
            );
            float rArmY = 72f - 34f * whip;
            float rArmX = 36f * frontBackR;
            rots[12][f] = Q.Mul(
                Q.FromAxisAngle(1, 0, 0, rArmX),
                Q.FromAxisAngle(0, 1, 0, rArmY)
            );
            rots[13][f] = Q.FromAxisAngle(0, 1, 0, 5f);
            rots[14][f] = Q.Identity;

            // 15..20) Legs: wide shoulder-width stance (+/-9.5 deg abduction) + exact pelvis-sway cancellation (-9.2 * whip)
            //         + athletic knee flex (18..25 deg) + slight outward dance turnout (+/-7 deg) + flush flat-boot ankles!
            //         Thighs conjugate out parent pelvQ so world thigh roll/yaw never double-counts pelvis tilt/twist.
            float kneeBend = 18f + 7f * bounce;
            float thighX = -0.55f * kneeBend;
            float lThighY = 9.5f - 9.2f * whip;
            float rThighY = -9.5f - 9.2f * whip;

            Q pelvInv = Q.Conjugate(pelvQ);

            Q lThighWorld = Q.Mul(
                Q.FromAxisAngle(0, 1, 0, lThighY),
                Q.Mul(
                    Q.FromAxisAngle(0, 0, 1, 7f),
                    Q.FromAxisAngle(1, 0, 0, thighX)
                )
            );
            rots[15][f] = Q.Mul(pelvInv, lThighWorld);
            Q lCalfLocal = Q.FromAxisAngle(1, 0, 0, kneeBend);
            rots[16][f] = lCalfLocal;
            Q lCalfWorld = Q.Mul(lThighWorld, lCalfLocal);
            rots[17][f] = Q.Mul(Q.Conjugate(lCalfWorld), Q.FromAxisAngle(0, 0, 1, 7f));

            Q rThighWorld = Q.Mul(
                Q.FromAxisAngle(0, 1, 0, rThighY),
                Q.Mul(
                    Q.FromAxisAngle(0, 0, 1, -7f),
                    Q.FromAxisAngle(1, 0, 0, thighX)
                )
            );
            rots[18][f] = Q.Mul(pelvInv, rThighWorld);
            Q rCalfLocal = Q.FromAxisAngle(1, 0, 0, kneeBend);
            rots[19][f] = rCalfLocal;
            Q rCalfWorld = Q.Mul(rThighWorld, rCalfLocal);
            rots[20][f] = Q.Mul(Q.Conjugate(rCalfWorld), Q.FromAxisAngle(0, 0, 1, -7f));

            // Keep every track in a continuous quaternion hemisphere for smooth SLERP & seamless 95 -> 0 wrap.
            if (f > 0) {
                for (int b = 0; b < boneIds.Length; b++) {
                    if (Q.Dot(rots[b][f - 1], rots[b][f]) < 0f) {
                        rots[b][f] = Q.Neg(rots[b][f]);
                    }
                }
            }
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
