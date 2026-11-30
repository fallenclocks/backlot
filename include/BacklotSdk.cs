// Ergonomic C# (.NET 8 NativeAOT) wrapper matching Backlot C-ABI v0.9 (`plugin_sdk.h`).

using System;
using System.Runtime.InteropServices;
using System.Text;

namespace Backlot.Sdk
{
    public static class BacklotAbi
    {
        public const ushort AbiMajor = 0;
        public const ushort AbiMinor = 9;
        public const uint SdkOk = 0;
        public const uint HookPassThrough = 0;
        public const uint HookHandled = 1;

        public const uint HookOnSceneStart = 0;
        public const uint HookOnSceneEnd = 1;
        public const uint HookOnInputOverride = 2;
        public const uint HookOnTick1Hz = 3;
        public const uint HookOnL2Prompt = 4;
        public const uint HookOnPromptSelected = 5;
        public const uint HookOnRadialSelected = 6;
        public const uint HookOnMenuAction = 7;
        public const uint HookOnCustomEvent = 8;
        public const uint HookOnWitnessAlert = 9;
        public const uint HookOnPreDeath = 10;
        public const uint HookOnConsequenceResolve = 11;
        public const uint HookOnHandoff = 12;
        public const uint HookOnGameTimer = 13;
        public const uint HookOnHotkey = 14;
        public const uint HookOnTickSim = 15;
        public const uint HookOnFrame = 16;
        public const uint HookOnGarmentStateChanged = 17;
        public const uint HookOnApproachFailed = 18;
        public const uint HookOnStateChanged = 19;
        public const uint HookOnRegionChanged = 20;
        public const uint HookOnTimeSkip = 21;
        public const uint HookOnConsoleCommand = 22;
        public const uint HookOnScenePreparing = 23;
        public const uint HookOnSceneNodeEntering = 24;
        public const uint HookOnOutfitChanged = 25;
        public const uint HookOnItemEquipped = 26;
        public const uint HookOnEntityStreamedIn = 27;
        public const uint HookOnCombatStateChanged = 28;
        public const uint HookOnActorWeaponChanged = 29;
        public const uint HookOnFallLanded = 30;
        public const uint HookOnRagdollChanged = 31;
        public const uint HookOnMenuOpen = 32;
        public const uint HookOnChoiceResolved = 33;
        public const uint HookOnQteFinished = 34;

        public static ulong Fnv1a64(string text)
        {
            ulong h = 0xcbf29ce484222325UL;
            foreach (byte b in Encoding.UTF8.GetBytes(text))
            {
                h ^= b;
                h *= 0x00000100000001b3UL;
            }
            return h;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaPluginInfo
    {
        public ushort AbiMajor;
        public ushort AbiMinor;
        public uint StructSize;
        public ulong PluginIdHash;
        public IntPtr NameUtf8;
        public nuint NameLen;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaHookEvent
    {
        public uint Kind;
        public uint Pad;
        public ulong Tick;
        public ulong SceneHandle;
        public ulong ActorHandle;
        public ulong ParamHash;

        public readonly float DeltaSec => (float)(ParamHash * 1e-6);
        public readonly float DeltaMs => (float)(ParamHash * 1e-3);
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaHotkeyDesc
    {
        public ulong ActionIdHash;
        public uint DefaultVk;
        public uint Modifiers;
        public IntPtr LabelUtf8;
        public nuint LabelLen;
        public uint AllowConflict;
        public uint Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    public unsafe struct GtaHostApiVTable
    {
        public ushort AbiMajor;
        public ushort AbiMinor;
        public uint StructSize;
        public IntPtr HostCtx;
        public delegate* unmanaged[Cdecl]<IntPtr, byte*, nuint, ulong> InternStr;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, uint, float*, uint> GetCoreMeter;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, uint> QueueAbortScene;
        public delegate* unmanaged[Cdecl]<IntPtr, byte*, nuint, nuint, void> FreeBytes;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> RegisterPrompt;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> RegisterRadialEntry;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> SetHudMeter;
        public delegate* unmanaged[Cdecl]<IntPtr, uint, int, delegate* unmanaged[Cdecl]<IntPtr, GtaHookEvent*, uint>, IntPtr, uint> RegisterHook;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> QueueTriggerScene;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, IntPtr, uint> QueryActor;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong, float*, uint> GetCustomMeter;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong> GetWorldTick;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> RegisterMenuTab;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> RegisterMenuItem;
        public delegate* unmanaged[Cdecl]<IntPtr, byte*, nuint, byte*, nuint, nuint*, uint> GetConfigStr;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong*, uint> ResolveAddressId;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong*, uint> ResolveNativeHash;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaHotkeyDesc*, uint> RegisterHotkey;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, byte, int> SetScenePhaseWarp;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, float, int> SetSpringBoneScale;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, byte, byte, int> SetGarmentState;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong, float*, int> GetContactTelemetry;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, uint, IntPtr*, uint> QueryInterface;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong, IntPtr, uint> GetContactTelemetryV1;
        public delegate* unmanaged[Cdecl]<IntPtr, IntPtr, uint> GetHookPayload;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaBoneTransformV1
    {
        public float PosX, PosY, PosZ;
        public float RotX, RotY, RotZ, RotW;
        public float ScaleX, ScaleY, ScaleZ;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaBonePoseOverrideV1
    {
        public ushort BoneId;
        public ushort Flags;
        public float Weight;
        public float TransX, TransY, TransZ;
        public float RotX, RotY, RotZ, RotW;
        public float ScaleX, ScaleY, ScaleZ;
    }
}
