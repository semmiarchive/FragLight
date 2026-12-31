// R11: explicit, authenticated local handoff for the one outer portable EXE.
// This wrapper never performs network requests, never modifies the extracted
// app cache, never accepts a caller-selected target executable, and never starts
// a downloaded executable. The native app verifies its GitHub asset metadata.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

internal static partial class PortableLauncher
{
    private const string UpdateRepo = "semmiarchive/FragLight";
    private const string UpdateProduct = "FragLight Custom ReShade";
    private const long UpdateMaxBytes = 512L * 1024 * 1024;
    private static readonly string[] UpdateEnv = {
        "FRAGLIGHT_SELF_UPDATE_EXE", "FRAGLIGHT_SELF_UPDATE_PARENT_PID",
        "FRAGLIGHT_SELF_UPDATE_REQUEST", "FRAGLIGHT_SELF_UPDATE_NONCE"
    };
    private sealed class UpdateSession
    {
        public string Dir, Nonce, Outer;
        public string Request { get { return Path.Combine(Dir, "request.tsv"); } }
        public string Ack { get { return Path.Combine(Dir, "ack.tsv"); } }
        public string Commit { get { return Path.Combine(Dir, "commit.tsv"); } }
        public string Candidate { get { return Path.Combine(Dir, "candidate.exe"); } }
    }
    private sealed class PendingUpdate
    {
        public string Tag, Sha256;
        public long Size;
    }

    private static string LocalAbsolute(string value)
    {
        Require(!String.IsNullOrEmpty(value), "Missing local update path.");
        // Rust canonicalize on Windows may return the local extended-path form.
        // UNC paths, arbitrary device namespaces and alternate streams are denied.
        if (value.StartsWith(@"\\?\", StringComparison.Ordinal)) value = value.Substring(4);
        value = value.Replace('/', '\\');
        Require(Regex.IsMatch(value, @"^[A-Za-z]:\\") && !value.Any(Char.IsControl), "Update path is not a local drive path.");
        foreach (string part in value.Substring(3).Split('\\')) if (part.Length != 0) SafeName(part);
        string full = Path.GetFullPath(value);
        Require(Regex.IsMatch(full, @"^[A-Za-z]:\\"), "Invalid local update path.");
        return full;
    }
    private static void CheckPathChain(string path, bool directory)
    {
        path = LocalAbsolute(path);
        CheckPlain(path, directory);
        DirectoryInfo parent = Directory.GetParent(path);
        while (parent != null)
        {
            CheckPlain(parent.FullName, true);
            parent = parent.Parent;
        }
    }
    private static bool SamePath(string a, string b)
    {
        return String.Equals(LocalAbsolute(a), LocalAbsolute(b), StringComparison.OrdinalIgnoreCase);
    }
    private static bool UnderPath(string path, string root)
    {
        return LocalAbsolute(path).StartsWith(LocalAbsolute(root).TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase);
    }
    private static string PortableRoot()
    {
        string local = LocalAbsolute(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
        CheckPathChain(local, true);
        return Path.Combine(local, "FragLightPortable");
    }
    private static string UpdateRoot(bool create)
    {
        string portable = PortableRoot(); CheckPathChain(portable, true);
        string root = Path.Combine(portable, "updates");
        if (create && !Exists(root)) Directory.CreateDirectory(root);
        CheckPathChain(root, true);
        return root;
    }
    private static string RandomToken()
    {
        byte[] raw = new byte[32];
        using (var rng = RandomNumberGenerator.Create()) rng.GetBytes(raw);
        return Hex(raw);
    }
    private static string CurrentOuter()
    {
        string outer = LocalAbsolute(Assembly.GetExecutingAssembly().Location);
        CheckPathChain(outer, false);
        Require(Path.GetExtension(outer).Equals(".exe", StringComparison.OrdinalIgnoreCase) && !UnderPath(outer, PortableRoot()),
            "Self-update is only available for the outer portable EXE, not its extracted cache.");
        return outer;
    }
    private static void ClearUpdateEnv(ProcessStartInfo start)
    {
        foreach (string name in UpdateEnv) start.EnvironmentVariables.Remove(name);
    }
    private static UpdateSession TryCreateUpdateSession(Manifest manifest, ProcessStartInfo start)
    {
        ClearUpdateEnv(start);
        try
        {
            // A custom/isolated profile may use the manual save fallback. The
            // normal production staging root is fixed, never supplied by a caller.
            if (!String.IsNullOrEmpty(Environment.GetEnvironmentVariable("CLIPFORGE_DATA"))) return null;
            string outer = CurrentOuter();
            var info = FileVersionInfo.GetVersionInfo(outer);
            Require(info.ProductName == UpdateProduct && info.ProductVersion == manifest.Version, "Not the released FragLight outer launcher.");
            string root = UpdateRoot(true);
            string dir = Path.Combine(root, "session-" + Guid.NewGuid().ToString("N"));
            Require(!Exists(dir), "Update session already exists.");
            Directory.CreateDirectory(dir); CheckPathChain(dir, true);
            var s = new UpdateSession { Dir = dir, Nonce = RandomToken(), Outer = outer };
            start.EnvironmentVariables[UpdateEnv[0]] = s.Outer;
            start.EnvironmentVariables[UpdateEnv[1]] = Process.GetCurrentProcess().Id.ToString(CultureInfo.InvariantCulture);
            start.EnvironmentVariables[UpdateEnv[2]] = s.Request;
            start.EnvironmentVariables[UpdateEnv[3]] = s.Nonce;
            return s;
        }
        catch { ClearUpdateEnv(start); return null; } // Ordinary startup remains available.
    }

    private static Version ParseReleaseTag(string tag)
    {
        var match = Regex.Match(tag ?? "", @"^v(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})\.(0|[1-9][0-9]{0,8})-R([1-9][0-9]{0,8})$", RegexOptions.CultureInvariant);
        Require(match.Success, "Invalid FragLight release tag.");
        return new Version(Int32.Parse(match.Groups[1].Value, CultureInfo.InvariantCulture),
            Int32.Parse(match.Groups[2].Value, CultureInfo.InvariantCulture),
            Int32.Parse(match.Groups[3].Value, CultureInfo.InvariantCulture),
            Int32.Parse(match.Groups[4].Value, CultureInfo.InvariantCulture));
    }
    private static long ParseSize(string raw)
    {
        long n; Require(Int64.TryParse(raw, NumberStyles.None, CultureInfo.InvariantCulture, out n) && n >= 4096 && n <= UpdateMaxBytes,
            "Invalid update size."); return n;
    }
    private static void ValidateRelease(PendingUpdate p, Manifest manifest)
    {
        Require(ParseReleaseTag(p.Tag).CompareTo(ParseReleaseTag("v" + manifest.Version)) > 0, "Update is not newer than this launcher.");
        Require(IsHexHash(p.Sha256) && p.Size >= 4096 && p.Size <= UpdateMaxBytes, "Invalid verified update metadata.");
    }
    private static string ExpectedStageAsset(string raw, string tag)
    {
        string local = LocalAbsolute(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData));
        string root = Path.Combine(local, "clipforge-custom-resolution", "updates-r11");
        string path = LocalAbsolute(raw);
        CheckPathChain(root, true); CheckPathChain(path, false);
        string dir = Path.GetDirectoryName(path);
        Require(Path.GetFileName(path) == "asset.exe" && SamePath(Path.GetDirectoryName(dir), root), "Update is outside the verified staging folder.");
        Require(Regex.IsMatch(Path.GetFileName(dir), "^update-" + Regex.Escape(tag) + @"-[0-9]{1,39}-(?:[0-9]|1[0-5])$", RegexOptions.CultureInvariant),
            "Invalid verified update stage name.");
        return path;
    }
    private static StreamReader PacketReader(string path)
    {
        CheckPathChain(path, false);
        Require(new FileInfo(path).Length <= 16 * 1024, "Update packet is too large.");
        return new StreamReader(new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read), new UTF8Encoding(false, true));
    }
    private static void WriteNewText(string path, string text)
    {
        CheckPathChain(Path.GetDirectoryName(path), true);
        using (var f = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.Read))
        {
            byte[] data = new UTF8Encoding(false, true).GetBytes(text);
            f.Write(data, 0, data.Length); f.Flush(true);
        }
    }
    private static bool TokenFile(string path, string label, string nonce)
    {
        if (!Exists(path)) return false;
        try
        {
            using (var r = PacketReader(path)) return r.ReadLine() == label + "\t" + nonce && r.ReadLine() == null;
        }
        catch { return false; }
    }
    private static void VerifyExact(string path, long size, string digest)
    {
        CheckPathChain(path, false);
        Require(new FileInfo(path).Length == size && FileHash(path) == digest, "Verified update bytes changed.");
    }
    private static void VerifyCandidate(string path, PendingUpdate p, Manifest manifest)
    {
        ValidateRelease(p, manifest); VerifyExact(path, p.Size, p.Sha256);
        using (var f = File.OpenRead(path)) Require(f.ReadByte() == 'M' && f.ReadByte() == 'Z', "Update is not a Windows EXE.");
        var info = FileVersionInfo.GetVersionInfo(path);
        Require(info.ProductName == UpdateProduct && info.ProductVersion == p.Tag.Substring(1) &&
            info.FileVersion == ParseReleaseTag(p.Tag).ToString(), "Update executable metadata does not match the release.");
    }
    private static void CopyExact(string src, string dst, long size, string digest)
    {
        VerifyExact(src, size, digest); CheckPathChain(Path.GetDirectoryName(dst), true);
        bool created = false;
        try
        {
            using (var input = new FileStream(src, FileMode.Open, FileAccess.Read, FileShare.Read))
            using (var output = new FileStream(dst, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                created = true; byte[] buf = new byte[128 * 1024]; long total = 0; int n;
                while ((n = input.Read(buf, 0, buf.Length)) != 0)
                {
                    total = checked(total + n); Require(total <= size, "Update source grew during copying."); output.Write(buf, 0, n);
                }
                Require(total == size, "Update source changed during copying."); output.Flush(true);
            }
            VerifyExact(dst, size, digest);
        }
        catch
        {
            // No recursive deletion and no deletion of a pre-existing path.
            if (created && Exists(dst)) try { CheckPathChain(dst, false); File.Delete(dst); } catch { }
            throw;
        }
    }
    private static PendingUpdate AcceptRequest(UpdateSession session, Manifest manifest)
    {
        PendingUpdate p; string raw;
        using (var r = PacketReader(session.Request))
        {
            Require(r.ReadLine() == "FRAGLIGHT-UPDATE-V1", "Invalid update handoff protocol.");
            Require(Header(r, "nonce") == session.Nonce, "Incorrect update session token.");
            Require(Header(r, "repo") == UpdateRepo, "Incorrect update repository.");
            string tag = Header(r, "tag"); ParseReleaseTag(tag);
            Require(Header(r, "asset") == "FragLight.Custom.ReShade." + tag.Substring(1) + ".exe", "Incorrect update asset name.");
            p = new PendingUpdate { Tag = tag, Sha256 = Header(r, "sha256"), Size = ParseSize(Header(r, "size")) };
            raw = Header(r, "path"); Require(r.ReadLine() == null, "Unexpected update packet fields.");
        }
        ValidateRelease(p, manifest);
        string src = ExpectedStageAsset(raw, p.Tag);
        VerifyCandidate(src, p, manifest);
        CopyExact(src, session.Candidate, p.Size, p.Sha256);
        VerifyCandidate(session.Candidate, p, manifest);
        return p;
    }
    private static string SafeError(Exception e)
    {
        string s = (e.Message ?? "Invalid verified update.").Replace('\t', ' ').Replace('\r', ' ').Replace('\n', ' ');
        return s.Length <= 300 ? s : s.Substring(0, 300);
    }
    private static int WaitForUpdateAwareChild(Process child, UpdateSession session, Manifest manifest)
    {
        PendingUpdate pending = null; bool responded = false;
        while (!child.WaitForExit(200))
        {
            if (!responded && Exists(session.Request))
            {
                responded = true;
                try
                {
                    pending = AcceptRequest(session, manifest);
                    WriteNewText(session.Ack, "OK\t" + session.Nonce + "\n");
                }
                catch (Exception e)
                {
                    pending = null;
                    try { WriteNewText(session.Ack, "ERROR\t" + session.Nonce + "\t" + SafeError(e) + "\n"); }
                    catch { /* The native UI reports timeout, never a successful install. */ }
                }
            }
        }
        if (child.ExitCode == 0 && pending != null && TokenFile(session.Commit, "COMMIT", session.Nonce))
            StartUpdateHelper(session, pending, manifest);
        else if (!responded)
        {
            // This is only the empty session directory we just created, never
            // recursively delete an old cache or user data.
            try { CheckPathChain(session.Dir, true); Directory.Delete(session.Dir, false); } catch { }
        }
        return child.ExitCode;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct ProcessEntry
    {
        public uint Size, Usage, Id;
        public UIntPtr DefaultHeap;
        public uint ModuleId, Threads, ParentId;
        public int Priority;
        public uint Flags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string Name;
    }
    [DllImport("kernel32.dll", SetLastError = true)] private static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint processId);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)] private static extern bool Process32FirstW(IntPtr snapshot, ref ProcessEntry process);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)] private static extern bool Process32NextW(IntPtr snapshot, ref ProcessEntry process);
    [DllImport("kernel32.dll", SetLastError = true)] private static extern bool CloseHandle(IntPtr handle);
    private static int ParentProcessId()
    {
        IntPtr snapshot = CreateToolhelp32Snapshot(2, 0); // TH32CS_SNAPPROCESS
        Require(snapshot != new IntPtr(-1), "Cannot verify update helper parent.");
        try
        {
            var entry = new ProcessEntry { Size = (uint)Marshal.SizeOf(typeof(ProcessEntry)) };
            int self = Process.GetCurrentProcess().Id;
            if (Process32FirstW(snapshot, ref entry))
                do { if (entry.Id == self) return checked((int)entry.ParentId); } while (Process32NextW(snapshot, ref entry));
            throw new InvalidDataException("Cannot verify update helper parent.");
        }
        finally { CloseHandle(snapshot); }
    }
    private static void StartUpdateHelper(UpdateSession session, PendingUpdate pending, Manifest manifest)
    {
        Require(SamePath(CurrentOuter(), session.Outer), "The outer launcher changed.");
        VerifyCandidate(session.Candidate, pending, manifest);
        long oldSize = new FileInfo(session.Outer).Length; string oldSha = FileHash(session.Outer);
        string helper = Path.Combine(session.Dir, "helper.exe");
        CopyExact(session.Outer, helper, oldSize, oldSha);
        using (var me = Process.GetCurrentProcess())
        {
            string packet = String.Join("\n", new[] {"FRAGLIGHT-INSTALL-V1", "nonce\t" + session.Nonce,
                "pid\t" + me.Id.ToString(CultureInfo.InvariantCulture), "started\t" + me.StartTime.ToUniversalTime().Ticks.ToString(CultureInfo.InvariantCulture),
                "target\t" + session.Outer, "oldSha256\t" + oldSha, "oldSize\t" + oldSize.ToString(CultureInfo.InvariantCulture),
                "tag\t" + pending.Tag, "sha256\t" + pending.Sha256, "size\t" + pending.Size.ToString(CultureInfo.InvariantCulture)}) + "\n";
            WriteNewText(Path.Combine(session.Dir, "install.tsv"), packet);
        }
        var start = new ProcessStartInfo { FileName = helper, WorkingDirectory = session.Dir, UseShellExecute = false, CreateNoWindow = true,
            Arguments = String.Join(" ", new[]{"--apply-verified-update", session.Nonce, pending.Sha256, oldSha}.Select(QuoteArg)) };
        ClearUpdateEnv(start);
        using (var helperProcess = Process.Start(start))
        {
            Require(helperProcess != null, "Cannot start the trusted update helper.");
            string ready = Path.Combine(session.Dir, "helper-ready.tsv");
            var timer = Stopwatch.StartNew();
            while (timer.Elapsed < TimeSpan.FromSeconds(20) && !helperProcess.HasExited)
            {
                if (TokenFile(ready, "READY", session.Nonce))
                {
                    // The helper has verified our actual process identity and
                    // exact old target. This final token lets us exit cleanly.
                    WriteNewText(Path.Combine(session.Dir, "parent-release.tsv"), "RELEASE\t" + session.Nonce + "\n");
                    return;
                }
                Thread.Sleep(100);
            }
            throw new InvalidDataException("Update helper did not verify the handoff. The current EXE was left unchanged.");
        }
    }
    private static void InstallVerified(string target, string candidate, PendingUpdate p, string oldSha, long oldSize, Manifest manifest)
    {
        Require(Path.GetExtension(target).Equals(".exe", StringComparison.OrdinalIgnoreCase) && !UnderPath(target, PortableRoot()), "Refusing to update an extracted app/cache.");
        VerifyExact(target, oldSize, oldSha); VerifyCandidate(candidate, p, manifest);
        string dir = Path.GetDirectoryName(target); CheckPathChain(dir, true);
        string nonce = Guid.NewGuid().ToString("N");
        string temporary = Path.Combine(dir, ".fraglight-update-" + nonce + ".tmp");
        string backup = target + ".previous-" + oldSha.Substring(0, 12) + "-" + nonce.Substring(0, 8) + ".bak";
        Require(!Exists(temporary) && !Exists(backup), "Update backup or staging file already exists.");
        bool copied = false;
        try
        {
            // Temporary candidate and backup share the target volume. Windows
            // File.Replace atomically preserves the exact previous executable.
            CopyExact(candidate, temporary, p.Size, p.Sha256); copied = true;
            VerifyExact(target, oldSize, oldSha); CheckPathChain(dir, true);
            Require(!Exists(backup), "Update backup already exists.");
            File.Replace(temporary, target, backup, false);
            VerifyExact(target, p.Size, p.Sha256); VerifyExact(backup, oldSize, oldSha);
        }
        finally
        {
            if (copied && Exists(temporary))
                try { CheckPathChain(temporary, false); File.Delete(temporary); } catch { }
        }
        // No automatic execution of the downloaded app. The user can reopen
        // the updated outer EXE; the recoverable previous binary stays adjacent.
        MessageBox.Show("FragLight updated to " + p.Tag.Substring(1) + ".\nOpen the updated EXE again.\nPrevious version backup:\n" + backup,
            "FragLight", MessageBoxButtons.OK, MessageBoxIcon.Information);
    }
    private static int RunUpdateHelper(string[] args)
    {
        bool authenticated = false;
        try
        {
            Require(args.Length == 4 && IsHexHash(args[1]) && IsHexHash(args[2]) && IsHexHash(args[3]), "Invalid update helper arguments.");
            string self = LocalAbsolute(Assembly.GetExecutingAssembly().Location); CheckPathChain(self, false);
            string dir = Path.GetDirectoryName(self), root = UpdateRoot(false);
            Require(Path.GetFileName(self) == "helper.exe" && SamePath(Path.GetDirectoryName(dir), root) &&
                Regex.IsMatch(Path.GetFileName(dir), "^session-[0-9a-f]{32}$"), "Update helper must be a copy in its own authenticated session.");
            string nonce, target, oldSha; long oldSize, started; int pid; PendingUpdate p;
            using (var r = PacketReader(Path.Combine(dir, "install.tsv")))
            {
                Require(r.ReadLine() == "FRAGLIGHT-INSTALL-V1", "Invalid install handoff.");
                nonce = Header(r, "nonce"); Require(nonce == args[1], "Incorrect install token.");
                Require(Int32.TryParse(Header(r, "pid"), NumberStyles.None, CultureInfo.InvariantCulture, out pid) && pid > 0, "Invalid parent PID.");
                Require(Int64.TryParse(Header(r, "started"), NumberStyles.None, CultureInfo.InvariantCulture, out started) && started > 0, "Invalid parent start time.");
                target = LocalAbsolute(Header(r, "target")); oldSha = Header(r, "oldSha256"); oldSize = ParseSize(Header(r, "oldSize"));
                p = new PendingUpdate { Tag = Header(r, "tag"), Sha256 = Header(r, "sha256"), Size = ParseSize(Header(r, "size")) };
                Require(r.ReadLine() == null && p.Sha256 == args[2] && oldSha == args[3], "Install metadata changed.");
            }
            Require(ParentProcessId() == pid, "Update helper was not launched by the trusted outer launcher.");
            Require(Path.GetExtension(target).Equals(".exe", StringComparison.OrdinalIgnoreCase) && !UnderPath(target, PortableRoot()), "Invalid outer update target.");
            using (var parent = Process.GetProcessById(pid))
            {
                Require(parent.StartTime.ToUniversalTime().Ticks == started && SamePath(parent.MainModule.FileName, target) && !parent.HasExited,
                    "Update parent identity no longer matches the original launcher.");
                // The old outer EXE must be bit-for-bit this trusted helper.
                VerifyExact(self, oldSize, oldSha); VerifyExact(target, oldSize, oldSha);
                var manifest = ReadManifest();
                var info = FileVersionInfo.GetVersionInfo(target);
                Require(info.ProductName == UpdateProduct && info.ProductVersion == manifest.Version, "The target is not the original released launcher.");
                string candidate = Path.Combine(dir, "candidate.exe"); VerifyCandidate(candidate, p, manifest);
                Require(TokenFile(Path.Combine(dir, "commit.tsv"), "COMMIT", nonce), "Native update was not committed.");
                authenticated = true;
                WriteNewText(Path.Combine(dir, "helper-ready.tsv"), "READY\t" + nonce + "\n");
                var timer = Stopwatch.StartNew();
                string release = Path.Combine(dir, "parent-release.tsv");
                while (!TokenFile(release, "RELEASE", nonce) && timer.Elapsed < TimeSpan.FromSeconds(20) && !parent.HasExited) Thread.Sleep(100);
                Require(TokenFile(release, "RELEASE", nonce), "The original launcher did not release its update handoff.");
                Require(parent.WaitForExit(30000), "The original launcher is still running; update cancelled.");
                InstallVerified(target, candidate, p, oldSha, oldSize, manifest);
                return 0;
            }
        }
        catch (Exception e)
        {
            string message = "FragLight update was not completed. The old EXE or its backup is retained.\n" + SafeError(e);
            if (authenticated) MessageBox.Show(message, "FragLight", MessageBoxButtons.OK, MessageBoxIcon.Error);
            else Console.Error.WriteLine(message);
            return 1;
        }
    }
}
