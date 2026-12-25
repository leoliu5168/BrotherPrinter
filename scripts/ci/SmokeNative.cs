// The Windows calls that smoke-windows.ps1 needs. Compiled by Add-Type when the script runs.
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace Smoke
{
    public class Window
    {
        public IntPtr Handle;
        public string Title;
        public string Class;
        public int Width;
        public int Height;
        public override string ToString() { return $"\"{Title}\" ({Class}, {Width}x{Height})"; }
    }

    public static class Native
    {
        delegate bool EnumProc(IntPtr hwnd, IntPtr param);

        [StructLayout(LayoutKind.Sequential)]
        struct Rect { public int Left, Top, Right, Bottom; }

        // PROCESS_MEMORY_COUNTERS_EX2
        [StructLayout(LayoutKind.Sequential)]
        public struct Memory
        {
            public uint Size, PageFaults;
            public UIntPtr PeakWorkingSet, WorkingSet, PeakPagedPool, PagedPool, PeakNonPagedPool, NonPagedPool;
            public UIntPtr Pagefile, PeakPagefile, Private, PrivateWorkingSet;
            public ulong SharedCommit;
        }

        // DEVMODEW
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        public struct DisplayMode
        {
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Device;
            public ushort SpecVersion, DriverVersion, Size, DriverExtra;
            public uint Fields;
            public int X, Y;
            public uint Orientation, FixedOutput;
            public short Color, Duplex, YResolution, TrueType, Collate;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Form;
            public ushort LogPixels;
            public uint BitsPerPixel, Width, Height, Flags, Frequency;
            public uint IcmMethod, IcmIntent, Media, Dither, Reserved1, Reserved2, PanningWidth, PanningHeight;
        }

        [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr param);
        [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
        [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder text, int max);
        [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
        [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
        [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
        [DllImport("user32.dll")] static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr w, IntPtr l);
        [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint message, IntPtr w, IntPtr l, uint flags, uint timeout, out IntPtr result);
        [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
        [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hwnd);
        [DllImport("user32.dll")] static extern bool SetProcessDPIAware();
        [DllImport("user32.dll")] static extern int GetSystemMetrics(int index);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool EnumDisplaySettings(string device, int index, ref DisplayMode mode);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettings(ref DisplayMode mode, uint flags);
        [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
        [DllImport("kernel32.dll", SetLastError = true)] static extern bool K32GetProcessMemoryInfo(IntPtr process, out Memory memory, uint size);

        static Native() { SetProcessDPIAware(); }

        /// Visible top-level windows of one process.
        public static List<Window> Windows(int pid)
        {
            var found = new List<Window>();
            EnumWindows((hwnd, _) =>
            {
                GetWindowThreadProcessId(hwnd, out uint owner);
                if (owner != pid || !IsWindowVisible(hwnd)) return true;
                var title = new StringBuilder(256);
                var name = new StringBuilder(256);
                GetWindowText(hwnd, title, title.Capacity);
                GetClassName(hwnd, name, name.Capacity);
                GetWindowRect(hwnd, out Rect r);
                found.Add(new Window { Handle = hwnd, Title = title.ToString(), Class = name.ToString(), Width = r.Right - r.Left, Height = r.Bottom - r.Top });
                return true;
            }, IntPtr.Zero);
            return found;
        }

        /// The first real window (not a message box). Null after the time is up or when the process ends.
        public static Window WaitForWindow(Process process, int timeoutMs)
        {
            var clock = Stopwatch.StartNew();
            while (clock.ElapsedMilliseconds < timeoutMs && !process.HasExited)
            {
                foreach (var w in Windows(process.Id))
                    if (w.Class != "#32770" && w.Title.Length > 0 && w.Width >= 200 && w.Height >= 200) return w;
                Thread.Sleep(5);
            }
            return null;
        }

        /// Asks the window's thread for an answer again and again; returns the longest wait in ms.
        public static long LongestStall(IntPtr hwnd, int durationMs)
        {
            var all = Stopwatch.StartNew();
            long worst = 0;
            while (all.ElapsedMilliseconds < durationMs)
            {
                var one = Stopwatch.StartNew();
                SendMessageTimeout(hwnd, 0, IntPtr.Zero, IntPtr.Zero, 0, 10000, out _);
                worst = Math.Max(worst, one.ElapsedMilliseconds);
                Thread.Sleep(20);
            }
            return worst;
        }

        /// What only this process keeps in memory, in bytes. Throws where Windows is too old for it.
        public static long PrivateWorkingSet(int pid)
        {
            IntPtr process = OpenProcess(0x1000 /* QUERY_LIMITED_INFORMATION */, false, pid);
            if (process == IntPtr.Zero) throw new Win32Exception();
            try
            {
                uint size = (uint)Marshal.SizeOf<Memory>();
                if (!K32GetProcessMemoryInfo(process, out Memory memory, size)) throw new Win32Exception();
                return (long)memory.PrivateWorkingSet;
            }
            finally { CloseHandle(process); }
        }

        const uint SysCommand = 0x112;
        public static void Minimise(IntPtr hwnd) { PostMessage(hwnd, SysCommand, (IntPtr)0xF020, IntPtr.Zero); }
        public static void Restore(IntPtr hwnd) { PostMessage(hwnd, SysCommand, (IntPtr)0xF120, IntPtr.Zero); }
        public static void Close(IntPtr hwnd) { PostMessage(hwnd, 0x10, IntPtr.Zero, IntPtr.Zero); }
        public static bool IsMinimised(IntPtr hwnd) { return IsIconic(hwnd); }

        public static void BringToFront(IntPtr hwnd)
        {
            const uint keep = 0x1 | 0x2 | 0x10; // no size, no move, do not activate
            SetWindowPos(hwnd, (IntPtr)(-1), 0, 0, 0, 0, keep);
            SetWindowPos(hwnd, (IntPtr)(-2), 0, 0, 0, 0, keep);
            SetForegroundWindow(hwnd);
        }

        public static int[] ScreenSize() { return new[] { GetSystemMetrics(0), GetSystemMetrics(1) }; }

        public static int[] ClientSize(IntPtr hwnd)
        {
            GetClientRect(hwnd, out Rect r);
            return new[] { r.Right, r.Bottom };
        }

        /// Paints the inside of the window, WebView2 included, even when something covers it.
        public static bool PaintClient(IntPtr hwnd, IntPtr dc) { return PrintWindow(hwnd, dc, 1 | 2); }

        /// The largest mode up to 1920x1080: the runner starts at 1024x768, smaller than our window.
        public static void EnlargeScreen()
        {
            var best = new DisplayMode();
            for (int i = 0; ; i++)
            {
                var mode = new DisplayMode { Size = (ushort)Marshal.SizeOf<DisplayMode>() };
                if (!EnumDisplaySettings(null, i, ref mode)) break;
                if (mode.Width <= 1920 && mode.Height <= 1080 && mode.Width * mode.Height > best.Width * best.Height) best = mode;
            }
            if (best.Width > GetSystemMetrics(0)) ChangeDisplaySettings(ref best, 0);
        }
    }
}
