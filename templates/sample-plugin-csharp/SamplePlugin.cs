// Starter C# (.NET 8 NativeAOT / P/Invoke) plugin targeting `include/BacklotSdk.cs` + `plugin_sdk.h` (C-ABI v0.6).
// Compile with NativeAOT `PublishAot=true` to export unmanaged C-ABI entry points.

using System;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

namespace Acme.SamplePlugin
{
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
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaPromptDesc
    {
        public ulong IdHash;
        public ulong SceneHash;
        public IntPtr LabelUtf8;
        public nuint LabelLen;
        public IntPtr InputHintUtf8;
        public nuint InputHintLen;
        public int Priority;
        public int Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaRadialEntryDesc
    {
        public ulong IdHash;
        public ulong CategoryHash;
        public ulong ActionHash;
        public IntPtr LabelUtf8;
        public nuint LabelLen;
        public int Priority;
        public int Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaHudMeterDesc
    {
        public ulong IdHash;
        public ulong MeterKeyHash;
        public IntPtr LabelUtf8;
        public nuint LabelLen;
        public float ValueNorm;
        public uint Visible;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaTriggerSceneDesc
    {
        public ulong SceneHash;
        public IntPtr ActorHandles;
        public nuint ActorCount;
        public ulong AnchorHash;
    }

    [StructLayout(LayoutKind.Sequential)]
    public unsafe struct GtaActorQuerySnapshot
    {
        public ulong ActorHandle;
        public float HealthNorm;
        public float StaminaNorm;
        public uint InScene;
        public uint Flags;
        public ulong RegionHash;
        public fixed float PosXyz[3];
        public uint Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaMenuTabDesc
    {
        public ulong TabIdHash;
        public IntPtr TitleUtf8;
        public nuint TitleLen;
        public int Priority;
        public int Pad;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct GtaMenuItemDesc
    {
        public ulong ItemIdHash;
        public ulong TabIdHash;
        public IntPtr LabelUtf8;
        public nuint LabelLen;
        public uint Kind;
        public uint DefaultBool;
        public float DefaultF32;
        public float MinF32;
        public float MaxF32;
        public float StepF32;
        public int Priority;
        public int Pad;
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
        public delegate* unmanaged[Cdecl]<IntPtr, GtaPromptDesc*, uint> RegisterPrompt;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaRadialEntryDesc*, uint> RegisterRadialEntry;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaHudMeterDesc*, uint> SetHudMeter;
        public delegate* unmanaged[Cdecl]<IntPtr, uint, int, delegate* unmanaged[Cdecl]<IntPtr, GtaHookEvent*, uint>, IntPtr, uint> RegisterHook;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaTriggerSceneDesc*, uint> QueueTriggerScene;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, GtaActorQuerySnapshot*, uint> QueryActor;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong, float*, uint> GetCustomMeter;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong> GetWorldTick;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaMenuTabDesc*, uint> RegisterMenuTab;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaMenuItemDesc*, uint> RegisterMenuItem;
        public delegate* unmanaged[Cdecl]<IntPtr, byte*, nuint, byte*, nuint, nuint*, uint> GetConfigStr;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong*, uint> ResolveAddressId;
        public delegate* unmanaged[Cdecl]<IntPtr, ulong, ulong*, uint> ResolveNativeHash;
        public delegate* unmanaged[Cdecl]<IntPtr, GtaHotkeyDesc*, uint> RegisterHotkey;
    }

    public static class EntryPoints
    {
        private const ushort AbiMajor = 0;
        private const ushort AbiMinor = 6;
        private const uint HookOnPromptSelected = 5;
        private static readonly byte[] NameBytes = Encoding.UTF8.GetBytes("acme.sample-csharp-plugin");
        private static readonly GCHandle NamePin = GCHandle.Alloc(NameBytes, GCHandleType.Pinned);

        private static unsafe ulong Intern(GtaHostApiVTable* host, string text)
        {
            byte[] utf8 = Encoding.UTF8.GetBytes(text);
            fixed (byte* ptr = utf8)
            {
                return host->InternStr(host->HostCtx, ptr, (nuint)utf8.Length);
            }
        }

        [UnmanagedCallersOnly(CallConvs = new[] { typeof(CallConvCdecl) })]
        private static unsafe uint OnPromptSelected(IntPtr userCtx, GtaHookEvent* ev)
        {
            return 0; // GTA_HOOK_PASS_THROUGH
        }

        [UnmanagedCallersOnly(EntryPoint = "plugin_query_info", CallConvs = new[] { typeof(CallConvCdecl) })]
        public static unsafe uint QueryInfo(GtaPluginInfo* outInfo, nuint outSize)
        {
            if (outInfo == null) return 1; // GTA_SDK_INVALID_HANDLE
            if (outSize < (nuint)sizeof(GtaPluginInfo)) return 2; // GTA_SDK_BUFFER_TOO_SMALL
            *outInfo = new GtaPluginInfo
            {
                AbiMajor = AbiMajor,
                AbiMinor = AbiMinor,
                StructSize = (uint)sizeof(GtaPluginInfo),
                PluginIdHash = 0xfa85_6be1_3415_dab1UL,
                NameUtf8 = NamePin.AddrOfPinnedObject(),
                NameLen = (nuint)NameBytes.Length
            };
            return 0; // GTA_SDK_OK
        }

        [UnmanagedCallersOnly(EntryPoint = "plugin_init", CallConvs = new[] { typeof(CallConvCdecl) })]
        public static unsafe uint Init(GtaHostApiVTable* host)
        {
            if (host == null) return 1; // GTA_SDK_INVALID_HANDLE
            if (host->AbiMajor != AbiMajor || host->StructSize < (uint)sizeof(GtaHostApiVTable))
            {
                return 3; // GTA_SDK_ABI_MISMATCH
            }

            byte[] promptLabel = Encoding.UTF8.GetBytes("Friendly Greeting");
            byte[] promptHint = Encoding.UTF8.GetBytes("E");
            fixed (byte* labelPtr = promptLabel)
            fixed (byte* hintPtr = promptHint)
            {
                var prompt = new GtaPromptDesc
                {
                    IdHash = Intern(host, "acme.csharp.prompt.greet"),
                    SceneHash = Intern(host, "scene:greeting"),
                    LabelUtf8 = (IntPtr)labelPtr,
                    LabelLen = (nuint)promptLabel.Length,
                    InputHintUtf8 = (IntPtr)hintPtr,
                    InputHintLen = (nuint)promptHint.Length,
                    Priority = 10,
                    Pad = 0
                };
                uint s = host->RegisterPrompt(host->HostCtx, &prompt);
                if (s != 0) return s;
            }

            byte[] radialLabel = Encoding.UTF8.GetBytes("Wave Hello");
            fixed (byte* radialPtr = radialLabel)
            {
                var radial = new GtaRadialEntryDesc
                {
                    IdHash = Intern(host, "acme.csharp.radial.wave"),
                    CategoryHash = Intern(host, "social"),
                    ActionHash = Intern(host, "action:wave"),
                    LabelUtf8 = (IntPtr)radialPtr,
                    LabelLen = (nuint)radialLabel.Length,
                    Priority = 10,
                    Pad = 0
                };
                uint s = host->RegisterRadialEntry(host->HostCtx, &radial);
                if (s != 0) return s;
            }

            byte[] meterLabel = Encoding.UTF8.GetBytes("Composure");
            fixed (byte* meterPtr = meterLabel)
            {
                var meter = new GtaHudMeterDesc
                {
                    IdHash = Intern(host, "acme.csharp.meter.composure"),
                    MeterKeyHash = Intern(host, "needs:composure"),
                    LabelUtf8 = (IntPtr)meterPtr,
                    LabelLen = (nuint)meterLabel.Length,
                    ValueNorm = 0.85f,
                    Visible = 1
                };
                uint s = host->SetHudMeter(host->HostCtx, &meter);
                if (s != 0) return s;
            }

            ulong tabId = Intern(host, "acme.csharp.tab");
            byte[] tabTitle = Encoding.UTF8.GetBytes("Sample C# Plugin");
            fixed (byte* tabPtr = tabTitle)
            {
                var tab = new GtaMenuTabDesc
                {
                    TabIdHash = tabId,
                    TitleUtf8 = (IntPtr)tabPtr,
                    TitleLen = (nuint)tabTitle.Length,
                    Priority = 10,
                    Pad = 0
                };
                uint s = host->RegisterMenuTab(host->HostCtx, &tab);
                if (s != 0) return s;
            }

            byte[] itemLabel = Encoding.UTF8.GetBytes("Enable Greeting");
            fixed (byte* itemPtr = itemLabel)
            {
                var item = new GtaMenuItemDesc
                {
                    ItemIdHash = Intern(host, "acme.csharp.item.enable"),
                    TabIdHash = tabId,
                    LabelUtf8 = (IntPtr)itemPtr,
                    LabelLen = (nuint)itemLabel.Length,
                    Kind = 1,
                    DefaultBool = 1,
                    Priority = 10,
                    Pad = 0
                };
                uint s = host->RegisterMenuItem(host->HostCtx, &item);
                if (s != 0) return s;
            }

            return host->RegisterHook(host->HostCtx, HookOnPromptSelected, 10, &OnPromptSelected, IntPtr.Zero);
        }

        [UnmanagedCallersOnly(EntryPoint = "plugin_shutdown", CallConvs = new[] { typeof(CallConvCdecl) })]
        public static void Shutdown()
        {
        }
    }
}
