// Starter C# (.NET 8 NativeAOT / P/Invoke) plugin targeting `plugin_sdk.h`.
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
    }

    public static class EntryPoints
    {
        private const ushort AbiMajor = 0;
        private const ushort AbiMinor = 1;
        private static readonly byte[] NameBytes = Encoding.UTF8.GetBytes("acme.sample-csharp-plugin");
        private static readonly GCHandle NamePin = GCHandle.Alloc(NameBytes, GCHandleType.Pinned);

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
            return 0; // GTA_SDK_OK
        }
    }
}
