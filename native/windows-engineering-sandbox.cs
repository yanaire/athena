using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;

[assembly: System.Runtime.Versioning.TargetFramework(".NETFramework,Version=v4.8")]

// Compiled into the trusted host directory. All three creation attributes are
// mandatory. Killing this helper at any point closes the sole job handle.
internal static unsafe class AthenaWindowsEngineeringSandbox
{
    const uint KILL_ON_JOB_CLOSE = 0x2000;
    const int SECURITY_CAPABILITIES = 0x20009, HANDLE_LIST = 0x20002, JOB_LIST = 0x2000d;
    const int ALL_APPLICATION_PACKAGES_POLICY = 0x2000f;
    const uint CREATE_SUSPENDED = 4, EXTENDED_STARTUPINFO_PRESENT = 0x80000,
        CREATE_UNICODE_ENVIRONMENT = 0x400, CREATE_NO_WINDOW = 0x08000000;
    const uint DISABLE_MAX_PRIVILEGE = 1, TOKEN_QUERY = 8;
    const uint READ_CONTROL = 0x20000, WRITE_DAC = 0x40000, FILE_READ_ATTRIBUTES = 0x80;
    const uint DACL_SECURITY_INFORMATION = 4;
    const int Rejected = 125;

    [StructLayout(LayoutKind.Sequential)]
    struct BasicLimits {
        public long ProcessTime, JobTime;
        public uint Flags;
        public UIntPtr MinimumWorkingSet, MaximumWorkingSet;
        public uint ActiveProcesses;
        public UIntPtr Affinity;
        public uint Priority, Scheduling;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ExtendedLimits {
        public BasicLimits Basic;
        public fixed ulong IoCounters[6];
        public UIntPtr ProcessMemory, JobMemory, PeakProcess, PeakJob;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct Capabilities {
        public IntPtr Sid, CapabilityArray;
        public uint Count, Reserved;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct Startup {
        public uint Size;
        public IntPtr Reserved, Desktop, Title;
        public uint X, Y, Width, Height, Columns, Rows, Fill, Flags;
        public ushort Show, ReservedSize;
        public IntPtr ReservedBytes, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupEx { public Startup Startup; public IntPtr Attributes; }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo { public IntPtr Process, Thread; public uint Pid, Tid; }
    [StructLayout(LayoutKind.Sequential)]
    struct FileInfoNative {
        public uint Attributes;
        public fixed uint Times[6];
        public uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
    }

    [DllImport("kernel32")] static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32")] static extern IntPtr GetStdHandle(int number);
    [DllImport("kernel32")] static extern bool DuplicateHandle(IntPtr source, IntPtr original,
        IntPtr target, out IntPtr copy, uint access, bool inherit, uint options);
    [DllImport("kernel32")] static extern IntPtr CreateJobObjectW(IntPtr security, IntPtr name);
    [DllImport("kernel32")] static extern bool SetInformationJobObject(IntPtr job, int kind, ref ExtendedLimits limits, uint size);
    [DllImport("kernel32")] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool member);
    [DllImport("kernel32")] static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, uint flags, ref UIntPtr size);
    [DllImport("kernel32")] static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, IntPtr key, void* value, UIntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32")] static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32")] static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32")] static extern uint WaitForSingleObject(IntPtr handle, uint timeout);
    [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("advapi32")] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32")] static extern bool CreateRestrictedToken(IntPtr token, uint flags, uint disableCount, IntPtr disabled,
        uint deleteCount, IntPtr deleted, uint restrictCount, IntPtr restricted, out IntPtr result);
    [DllImport("advapi32")] static extern bool GetTokenInformation(IntPtr token, int kind, void* buffer, uint length, out uint size);
    [DllImport("advapi32")] static extern bool EqualSid(IntPtr left, IntPtr right);
    [DllImport("advapi32")] static extern IntPtr FreeSid(IntPtr sid);
    [DllImport("userenv", CharSet = CharSet.Unicode, ExactSpelling = true)]
    static extern int DeriveAppContainerSidFromAppContainerName(string name, out IntPtr sid);
    [DllImport("advapi32", CharSet = CharSet.Unicode, ExactSpelling = true)]
    static extern bool CreateProcessAsUserW(IntPtr token, string application, StringBuilder command,
        IntPtr processSecurity, IntPtr threadSecurity, bool inherit, uint flags, char* environment,
        string work, ref StartupEx startup, out ProcessInfo process);
    [DllImport("kernel32", CharSet = CharSet.Unicode, ExactSpelling = true)]
    static extern IntPtr CreateFileW(string path, uint access, uint sharing, IntPtr security,
        uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32")] static extern bool GetFileInformationByHandle(IntPtr handle, out FileInfoNative info);
    [DllImport("advapi32")] static extern bool GetKernelObjectSecurity(IntPtr handle, uint sections, byte[] buffer, uint length, out uint needed);
    [DllImport("advapi32")] static extern bool SetKernelObjectSecurity(IntPtr handle, uint sections, byte[] descriptor);

    static void Require(bool ok) { if (!ok) throw new InvalidOperationException(); }

    // The Rust launcher supplies absolute local paths, including verbatim drive paths.
    static string LocalPath(string value) {
        if (value.StartsWith(@"\\?\", StringComparison.Ordinal)) value = value.Substring(4);
        Require(value.Length > 3 && Char.IsLetter(value[0]) && value[1] == ':' && value[2] == '\\'
            && value.IndexOf(':', 2) < 0);
        return Path.GetFullPath(value).TrimEnd('\\');
    }

    // A single-use SID never receives permissions on the executable or its parents.
    // Pin the physical ancestors against rename. Change DACLs by handle only and
    // reject junctions and multiply-linked files before granting staging access.
    static void PreparePath(string path, SecurityIdentifier sid, Stack<IntPtr> handles, bool grant, bool directory) {
        IntPtr file = CreateFileW(path, FILE_READ_ATTRIBUTES | (grant ? READ_CONTROL | WRITE_DAC : 0),
            3, IntPtr.Zero, 3, 0x02200000 /* BACKUP_SEMANTICS | OPEN_REPARSE_POINT */, IntPtr.Zero);
        Require(file != new IntPtr(-1));
        handles.Push(file);
        FileInfoNative info;
        Require(GetFileInformationByHandle(file, out info) && (info.Attributes & 0x400) == 0
            && ((info.Attributes & 0x10) != 0) == directory && (directory || info.Links == 1));
        if (!grant) return;
        uint needed;
        GetKernelObjectSecurity(file, DACL_SECURITY_INFORMATION, null, 0, out needed);
        Require(needed > 0 && needed <= 65536);
        byte[] bytes = new byte[needed];
        Require(GetKernelObjectSecurity(file, DACL_SECURITY_INFORMATION, bytes, needed, out needed));
        var acl = directory ? (FileSystemSecurity)new DirectorySecurity() : new FileSecurity();
        acl.SetSecurityDescriptorBinaryForm(bytes, AccessControlSections.Access);
        var inheritance = directory ? InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit : InheritanceFlags.None;
        acl.AddAccessRule(new FileSystemAccessRule(sid, FileSystemRights.Modify, inheritance,
            PropagationFlags.None, AccessControlType.Allow));
        Require(SetKernelObjectSecurity(file, DACL_SECURITY_INFORMATION, acl.GetSecurityDescriptorBinaryForm()));
    }

    static void PrepareWork(string work, IntPtr package, Stack<IntPtr> handles) {
        var sid = new SecurityIdentifier(package);
        var ancestors = new Stack<DirectoryInfo>();
        for (var parent = Directory.GetParent(work); parent != null; parent = parent.Parent) ancestors.Push(parent);
        Require(ancestors.Count > 0);
        foreach (var parent in ancestors) PreparePath(parent.FullName, sid, handles, false, true);
        var directories = new Stack<string>();
        directories.Push(work);
        PreparePath(work, sid, handles, true, true);
        while (directories.Count > 0) {
            foreach (var path in Directory.EnumerateFileSystemEntries(directories.Pop())) {
                Require(handles.Count < 4096);
                bool directory = (File.GetAttributes(path) & FileAttributes.Directory) != 0;
                PreparePath(path, sid, handles, true, directory);
                if (directory) directories.Push(path);
            }
        }
    }

    // Quote each argv element according to the Windows C runtime rules.
    static string Quote(string value) {
        var result = new StringBuilder("\"");
        int slashes = 0;
        foreach (char c in value) {
            if (c == '\\') { slashes++; continue; }
            result.Append('\\', c == '"' ? 2 * slashes + 1 : slashes).Append(c);
            slashes = 0;
        }
        return result.Append('\\', slashes * 2).Append('"').ToString();
    }

    static void Attribute(IntPtr list, int key, void* value, int size) {
        Require(UpdateProcThreadAttribute(list, 0, new IntPtr(key), value, (UIntPtr)size, IntPtr.Zero, IntPtr.Zero));
    }

    static int Run(string[] args) {
        Require(args.Length >= 4 && args[0] == "run-v1" && args[3] == "--");
        string work = LocalPath(args[1]), program = LocalPath(args[2]);
        Require(String.Equals(Path.GetExtension(program), ".exe", StringComparison.OrdinalIgnoreCase));
        var command = new StringBuilder(Quote(program));
        for (int i = 4; i < args.Length; i++) command.Append(' ').Append(Quote(args[i]));
        Require(command.Length < 32767);
        IntPtr package = IntPtr.Zero, list = IntPtr.Zero;
        bool initialized = false;
        var handles = new Stack<IntPtr>();
        try {
            Require(DeriveAppContainerSidFromAppContainerName("Athena.Engineering." + Guid.NewGuid().ToString("N"), out package) == 0);
            PrepareWork(work, package, handles);
            IntPtr current = GetCurrentProcess(), primary, restricted;
            Require(OpenProcessToken(current, 0x008b /* ADJUST_DEFAULT | QUERY | DUPLICATE | ASSIGN_PRIMARY */, out primary));
            handles.Push(primary);
            Require(CreateRestrictedToken(primary, DISABLE_MAX_PRIVILEGE, 0, IntPtr.Zero, 0, IntPtr.Zero, 0, IntPtr.Zero, out restricted));
            handles.Push(restricted);

            IntPtr job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
            Require(job != IntPtr.Zero);
            handles.Push(job);
            var limits = new ExtendedLimits();
            limits.Basic.Flags = KILL_ON_JOB_CLOSE;
            Require(SetInformationJobObject(job, 9, ref limits, (uint)sizeof(ExtendedLimits)));

            UIntPtr size = UIntPtr.Zero;
            InitializeProcThreadAttributeList(IntPtr.Zero, 4, 0, ref size);
            Require(size.ToUInt64() > 0 && size.ToUInt64() < 65536);
            list = Marshal.AllocHGlobal((int)size.ToUInt64());
            Require(InitializeProcThreadAttributeList(list, 4, 0, ref size));
            initialized = true;
            var caps = new Capabilities { Sid = package };
            Attribute(list, SECURITY_CAPABILITIES, &caps, sizeof(Capabilities));
            uint optOut = 1; // Less-privileged AppContainer, zero network or filesystem capabilities.
            Attribute(list, ALL_APPLICATION_PACKAGES_POLICY, &optOut, sizeof(uint));
            Attribute(list, JOB_LIST, &job, IntPtr.Size);
            IntPtr* pipes = stackalloc IntPtr[3];
            for (int i = 0; i < 3; i++) {
                IntPtr copy;
                Require(DuplicateHandle(current, GetStdHandle(-10 - i), current, out copy, 0, true, 2));
                handles.Push(copy);
                pipes[i] = copy;
            }
            Attribute(list, HANDLE_LIST, pipes, 3 * IntPtr.Size);

            var startup = new StartupEx();
            startup.Attributes = list;
            startup.Startup.Size = (uint)sizeof(StartupEx);
            startup.Startup.Flags = 0x100; // STARTF_USESTDHANDLES
            startup.Startup.Input = pipes[0]; startup.Startup.Output = pipes[1]; startup.Startup.Error = pipes[2];
            string system = Environment.SystemDirectory;
            string env = "PATH=" + system + "\0SystemRoot=" + Directory.GetParent(system).FullName
                + "\0TEMP=" + work + "\0TMP=" + work + "\0\0";
            ProcessInfo child;
            fixed (char* environment = env.ToCharArray()) {
                Require(CreateProcessAsUserW(restricted, program, command, IntPtr.Zero, IntPtr.Zero, true,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
                    environment, work, ref startup, out child));
            }
            handles.Push(child.Process); handles.Push(child.Thread);
            bool member;
            Require(IsProcessInJob(child.Process, job, out member) && member);
            IntPtr actualToken;
            Require(OpenProcessToken(child.Process, TOKEN_QUERY, out actualToken));
            handles.Push(actualToken);
            uint actualSize;
            byte* actualPackage = stackalloc byte[256];
            Require(GetTokenInformation(actualToken, 31 /* TokenAppContainerSid */, actualPackage, 256, out actualSize)
                && *(IntPtr*)actualPackage != IntPtr.Zero && EqualSid(*(IntPtr*)actualPackage, package));
            Require(ResumeThread(child.Thread) == 1);
            Require(WaitForSingleObject(child.Process, UInt32.MaxValue) == 0);
            uint exitCode;
            Require(GetExitCodeProcess(child.Process, out exitCode));
            return unchecked((int)exitCode);
        } finally {
            if (initialized) DeleteProcThreadAttributeList(list);
            if (list != IntPtr.Zero) Marshal.FreeHGlobal(list);
            while (handles.Count > 0) CloseHandle(handles.Pop());
            if (package != IntPtr.Zero) FreeSid(package);
        }
    }

    static int Main(string[] args) {
        try {
            if (args.Length == 1 && args[0] == "--version") {
                Console.Write("athena-windows-engineering-sandbox/1 .NETFramework/4.8");
                return 0;
            }
            return Run(args);
        } catch (Exception) {
            Console.Error.Write("ATHENA_ENGINEERING_SANDBOX_REJECTED");
            return Rejected;
        }
    }
}
