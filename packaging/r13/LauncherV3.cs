// Conventional local self-extracting launcher: ZIP + manifest, no installer services.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

internal static partial class PortableLauncher
{
    private const string ManifestResource = "FragLight.Manifest.txt";
    private const string PayloadResource = "FragLight.Payload.zip";

    private sealed class Entry
    {
        public string Name;
        public long Length;
        public string Sha256;
    }

    private sealed class Manifest
    {
        public string Version;
        public string App;
        public string ArchiveHash;
        public bool SupportsCacheCheck;
        public bool SupportsArchiveBulkCheck;
        public readonly Dictionary<string, Entry> Files =
            new Dictionary<string, Entry>(StringComparer.OrdinalIgnoreCase);
        public readonly HashSet<string> Directories =
            new HashSet<string>(StringComparer.OrdinalIgnoreCase);
    }

    private static void Require(bool ok, string error)
    {
        if (!ok) throw new InvalidDataException(error);
    }

    private static bool IsHexHash(string value)
    {
        return value != null && Regex.IsMatch(value, "^[0-9a-f]{64}$", RegexOptions.CultureInvariant);
    }

    private static string Hex(byte[] bytes)
    {
        var s = new StringBuilder(bytes.Length * 2);
        foreach (byte value in bytes) s.Append(value.ToString("x2", CultureInfo.InvariantCulture));
        return s.ToString();
    }

    private static string Hash(Stream stream)
    {
        using (var sha = SHA256.Create()) return Hex(sha.ComputeHash(stream));
    }

    private static string FileHash(string path)
    {
        using (var input = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read))
            return Hash(input);
    }

    // ZIP/manifest paths use forward slashes only. Reject Win32 normalization,
    // device names, ADS, separators/control chars, absolute roots and traversal.
    private static string SafeName(string name)
    {
        Require(!String.IsNullOrEmpty(name) && name.Length <= 200 && !name.Contains("\\") &&
            !name.StartsWith("/", StringComparison.Ordinal), "Invalid package path.");
        foreach (var part in name.Split('/'))
        {
            Require(part.Length > 0 && part.Length <= 150 && part != "." && part != ".." &&
                !part.EndsWith(".", StringComparison.Ordinal) && !part.EndsWith(" ", StringComparison.Ordinal) &&
                part.IndexOfAny(Path.GetInvalidFileNameChars()) < 0 && !part.Any(Char.IsControl),
                "Unsafe package path: " + name);
            string baseName = part.Split('.')[0].TrimEnd(' ').ToUpperInvariant();
            Require(!Regex.IsMatch(baseName, "^(CON|PRN|AUX|NUL|COM[1-9\u00b9\u00b2\u00b3]|LPT[1-9\u00b9\u00b2\u00b3]|CONIN\\$|CONOUT\\$)$"),
                "Reserved package path: " + name);
        }
        return name;
    }

    private static string FullUnder(string root, string relative)
    {
        SafeName(relative);
        root = Path.GetFullPath(root).TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar;
        string path = Path.GetFullPath(Path.Combine(root, relative.Replace('/', Path.DirectorySeparatorChar)));
        Require(path.StartsWith(root, StringComparison.OrdinalIgnoreCase), "Package path escapes its folder.");
        return path;
    }

    private static void CheckPlain(string path, bool directory)
    {
        var attr = File.GetAttributes(path);
        Require((attr & FileAttributes.ReparsePoint) == 0, "Links or junctions not allowed: " + path);
        Require(((attr & FileAttributes.Directory) != 0) == directory, "Unexpected file type: " + path);
    }

    private static bool Exists(string path)
    {
        // File.Exists/Directory.Exists hide attributes on some dangling links.
        try { File.GetAttributes(path); return true; }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
    }

    private static string Header(StreamReader reader, string key)
    {
        string line = reader.ReadLine();
        Require(line != null && line.StartsWith(key + "\t", StringComparison.Ordinal),
            "Invalid package manifest header.");
        string value = line.Substring(key.Length + 1);
        Require(!value.Contains("\t"), "Invalid manifest field.");
        return value;
    }

    private static Stream Resource(string name)
    {
        Stream s = Assembly.GetExecutingAssembly().GetManifestResourceStream(name);
        Require(s != null && s.CanSeek, "Missing or unreadable embedded resource.");
        return s;
    }

    private static Manifest ReadManifest()
    {
        var m = new Manifest();
        using (var r = new StreamReader(Resource(ManifestResource), new UTF8Encoding(false, true)))
        {
            Require(r.ReadLine() == "FRAGLIGHT-PORTABLE-V3", "Unsupported portable manifest.");
            m.Version = Header(r, "version");
            Require(Regex.IsMatch(m.Version, "^[A-Za-z0-9][A-Za-z0-9._-]{0,40}$") && !m.Version.EndsWith("."),
                "Invalid package version.");
            m.App = SafeName(Header(r, "app"));
            Require(!m.App.Contains("/") && m.App.EndsWith(".exe", StringComparison.OrdinalIgnoreCase),
                "The package's application must be a root executable.");
            m.ArchiveHash = Header(r, "archiveSha256");
            Require(IsHexHash(m.ArchiveHash), "Invalid archive digest.");
            string cacheCheck = Header(r, "cacheCheck");
            Require(cacheCheck == "0" || cacheCheck == "1", "Invalid diagnostic capability.");
            m.SupportsCacheCheck = cacheCheck == "1";
            string archiveBulkCheck = Header(r, "archiveBulkCheck");
            Require(archiveBulkCheck == "0" || archiveBulkCheck == "1", "Invalid archive diagnostic capability.");
            m.SupportsArchiveBulkCheck = archiveBulkCheck == "1";
            int count;
            Require(Int32.TryParse(Header(r, "files"), NumberStyles.None, CultureInfo.InvariantCulture, out count) &&
                count > 0 && count <= 20000, "Invalid manifest file count.");
            long sum = 0;
            for (int i = 0; i < count; i++)
            {
                string line = r.ReadLine();
                Require(line != null, "Truncated package manifest.");
                string[] columns = line.Split('\t');
                Require(columns.Length == 3 && IsHexHash(columns[0]), "Invalid manifest entry.");
                long length;
                Require(Int64.TryParse(columns[1], NumberStyles.None, CultureInfo.InvariantCulture, out length) &&
                    length >= 0 && length <= 2L * 1024 * 1024 * 1024, "Invalid entry size.");
                sum = checked(sum + length);
                Require(sum <= 4L * 1024 * 1024 * 1024, "Package file size exceeds safety limit.");
                string name = SafeName(columns[2]);
                Require(!m.Files.ContainsKey(name), "Duplicate package file: " + name);
                m.Files.Add(name, new Entry { Name = name, Length = length, Sha256 = columns[0] });
                int slash = name.LastIndexOf('/');
                while (slash > 0)
                {
                    m.Directories.Add(name.Substring(0, slash));
                    slash = name.LastIndexOf('/', slash - 1);
                }
            }
            Require(r.ReadLine() == null && m.Files.ContainsKey(m.App), "Invalid manifest app or trailing entries.");
            foreach (string dir in m.Directories)
                Require(!m.Files.ContainsKey(dir), "File/directory conflict in manifest.");
        }
        return m;
    }

    private static void EnsureParents(string root, string name)
    {
        string[] pieces = name.Split('/');
        string current = root;
        for (int i = 0; i < pieces.Length - 1; i++)
        {
            current = Path.Combine(current, pieces[i]);
            if (!Exists(current)) Directory.CreateDirectory(current);
            CheckPlain(current, true);
        }
    }

    private static void VerifyFile(string path, Entry entry)
    {
        CheckPlain(path, false);
        Require(new FileInfo(path).Length == entry.Length && FileHash(path) == entry.Sha256,
            "File digest mismatch: " + entry.Name);
    }

    // Only the exact declared files/directories are accepted. Walk without
    // following links, including when validating a cache created previously.
    private static void VerifyTree(string root, Manifest manifest)
    {
        CheckPlain(root, true);
        var found = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var dirs = new Stack<string>();
        dirs.Push("");
        while (dirs.Count != 0)
        {
            string rel = dirs.Pop();
            string dir = rel.Length == 0 ? root : FullUnder(root, rel);
            CheckPlain(dir, true);
            foreach (string item in Directory.GetFileSystemEntries(dir))
            {
                string name = rel.Length == 0 ? Path.GetFileName(item) : rel + "/" + Path.GetFileName(item);
                SafeName(name);
                var attr = File.GetAttributes(item);
                Require((attr & FileAttributes.ReparsePoint) == 0, "Unsafe link in cached package: " + name);
                if ((attr & FileAttributes.Directory) != 0)
                {
                    Require(manifest.Directories.Contains(name), "Unexpected cached directory: " + name);
                    dirs.Push(name);
                }
                else
                {
                    Entry entry;
                    Require(manifest.Files.TryGetValue(name, out entry) && found.Add(name),
                        "Unexpected cached file: " + name);
                    Require(String.Equals(name, entry.Name, StringComparison.Ordinal), "Changed file name casing: " + name);
                    VerifyFile(item, entry);
                }
            }
        }
        Require(found.Count == manifest.Files.Count, "Package cache is incomplete.");
    }

    private static void Extract(Stream zipStream, string temp, Manifest manifest)
    {
        CheckPlain(temp, true);
        zipStream.Position = 0;
        using (var zip = new ZipArchive(zipStream, ZipArchiveMode.Read, true))
        {
            Require(zip.Entries.Count == manifest.Files.Count, "ZIP and manifest file counts differ.");
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var z in zip.Entries)
            {
                string name = SafeName(z.FullName);
                int unixType = (z.ExternalAttributes >> 16) & 0xF000;
                int windowsFlags = z.ExternalAttributes & 0xffff;
                Require((unixType == 0 || unixType == 0x8000) &&
                    (windowsFlags & ((int)FileAttributes.Directory | (int)FileAttributes.ReparsePoint)) == 0,
                    "Non-regular ZIP entry: " + name);
                Entry entry;
                Require(manifest.Files.TryGetValue(name, out entry) && seen.Add(name) &&
                    name == entry.Name && z.Length == entry.Length, "Unlisted or malformed ZIP entry: " + name);
                EnsureParents(temp, name);
                string dest = FullUnder(temp, name);
                long total = 0;
                using (var input = z.Open())
                using (var output = new FileStream(dest, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                using (var sha = SHA256.Create())
                {
                    byte[] buffer = new byte[128 * 1024];
                    int n;
                    while ((n = input.Read(buffer, 0, buffer.Length)) != 0)
                    {
                        total = checked(total + n);
                        Require(total <= entry.Length, "ZIP entry exceeded declared size: " + name);
                        sha.TransformBlock(buffer, 0, n, buffer, 0);
                        output.Write(buffer, 0, n);
                    }
                    sha.TransformFinalBlock(new byte[0], 0, 0);
                    Require(total == entry.Length && Hex(sha.Hash) == entry.Sha256, "Extracted digest mismatch: " + name);
                    output.Flush(true);
                }
            }
        }
        VerifyTree(temp, manifest);
    }

    private static void RemoveOwnTemp(string path, string root)
    {
        // Only a freshly-created, known temp sibling may be removed; never
        // recursively delete an old cache or follow a reparse point.
        try
        {
            Require(Path.GetFullPath(path).StartsWith(Path.GetFullPath(root) + Path.DirectorySeparatorChar,
                StringComparison.OrdinalIgnoreCase) && Path.GetFileName(path).StartsWith("tmp-", StringComparison.Ordinal),
                "Not a portable staging directory.");
            if (!Exists(path)) return;
            CheckPlain(path, true);
            var pending = new Stack<string>(); pending.Push(path);
            var order = new List<string>();
            while (pending.Count > 0)
            {
                string dir = pending.Pop();
                CheckPlain(dir, true);
                order.Add(dir);
                foreach (string item in Directory.GetFileSystemEntries(dir))
                {
                    var attr = File.GetAttributes(item);
                    Require((attr & FileAttributes.ReparsePoint) == 0, "Leaving unsafe temporary directory.");
                    if ((attr & FileAttributes.Directory) != 0) pending.Push(item);
                }
            }
            for (int i = order.Count - 1; i >= 0; i--)
            {
                CheckPlain(order[i], true);
                foreach (string file in Directory.GetFiles(order[i]))
                {
                    CheckPlain(file, false);
                    File.Delete(file);
                }
                Directory.Delete(order[i], false);
            }
        }
        catch { /* Leave a damaged temp tree rather than deleting unrelated data. */ }
    }

    private static string Prepare(Manifest manifest)
    {
        string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
        Require(!String.IsNullOrEmpty(local), "LocalAppData is unavailable.");
        string root = Path.Combine(Path.GetFullPath(local), "FragLightPortable");
        if (!Exists(root)) Directory.CreateDirectory(root);
        CheckPlain(root, true);
        string target = FullUnder(root, manifest.Version + "-" + manifest.ArchiveHash);
        bool acquired = false;
        using (var gate = new Mutex(false, "Local\\FragLightPortable-" + manifest.ArchiveHash))
        {
            try
            {
                try { acquired = gate.WaitOne(TimeSpan.FromMinutes(5)); }
                catch (AbandonedMutexException) { acquired = true; }
                Require(acquired, "Another FragLight launcher is preparing this version.");
                using (Stream zip = Resource(PayloadResource))
                {
                    Require(Hash(zip) == manifest.ArchiveHash, "Embedded archive failed integrity verification.");
                    if (Exists(target))
                    {
                        CheckPlain(target, true);
                        // Never overwrite or remove a suspect cache: the user can
                        // inspect/rename it and rerun. This avoids data loss.
                        try { VerifyTree(target, manifest); }
                        catch (Exception e) {
                            throw new InvalidDataException("Cached package failed validation. Rename this folder and rerun: " + target + "\n" + e.Message, e);
                        }
                        return target;
                    }
                    string temp = FullUnder(root, "tmp-" + Guid.NewGuid().ToString("N"));
                    Require(!Exists(temp), "Temporary extraction path already exists.");
                    Directory.CreateDirectory(temp);
                    try
                    {
                        Extract(zip, temp, manifest);
                        CheckPlain(root, true);
                        Require(!Exists(target), "Another process created the destination during extraction.");
                        Directory.Move(temp, target); // same-volume atomic promotion
                        VerifyTree(target, manifest);
                        return target;
                    }
                    finally { RemoveOwnTemp(temp, root); }
                }
            }
            finally { if (acquired) gate.ReleaseMutex(); }
        }
    }

    // .NET Framework ProcessStartInfo takes the Windows argv string rather than
    // an ArgumentList. Quote every forwarded arg according to Win32 argv rules.
    private static string QuoteArg(string arg)
    {
        var result = new StringBuilder("\"");
        int slashes = 0;
        foreach (char c in arg)
        {
            if (c == '\\') { slashes++; continue; }
            if (c == '"')
            {
                result.Append('\\', slashes * 2 + 1);
                result.Append('"');
            }
            else
            {
                result.Append('\\', slashes);
                result.Append(c);
            }
            slashes = 0;
        }
        result.Append('\\', slashes * 2); result.Append('"');
        return result.ToString();
    }

    private static int Launch(string dir, Manifest manifest, string[] args, bool diagnosis)
    {
        string app = FullUnder(dir, manifest.App);
        VerifyFile(app, manifest.Files[manifest.App]);
        if (diagnosis && ((args[0] == "--check-demo" && args.Length == 3) ||
                          ((args[0] == "--check-demo-cache" || args[0] == "--check-archive-bulk") && args.Length == 4)))
        {
            // Preserve caller-relative demo/report paths while the real app
            // uses its own extracted directory as working directory.
            for (int i = 1; i < args.Length; i++) args[i] = Path.GetFullPath(args[i]);
        }
        var start = new ProcessStartInfo
        {
            FileName = app,
            Arguments = String.Join(" ", args.Select(QuoteArg)),
            WorkingDirectory = dir,
            UseShellExecute = false,
            CreateNoWindow = diagnosis,
        };
        ClearUpdateEnv(start);
        UpdateSession update = diagnosis ? null : TryCreateUpdateSession(manifest, start);
        using (var child = Process.Start(start))
        {
            Require(child != null, "Could not start the validated FragLight application.");
            if (update != null) return WaitForUpdateAwareChild(child, update, manifest);
            if (!diagnosis) return 0;
            child.WaitForExit();
            return child.ExitCode;
        }
    }

    [STAThread]
    public static int Main(string[] args)
    {
        if (args.Length != 0 && args[0] == "--apply-verified-update") return RunUpdateHelper(args);
        bool extractOnly = args.Length > 0 && args[0] == "--extract-only";
        bool cacheDiagnosis = args.Length > 0 && args[0] == "--check-demo-cache";
        bool archiveDiagnosis = args.Length > 0 && args[0] == "--check-archive-bulk";
        bool smokeUi = args.Length > 0 && args[0] == "--smoke-ui";
        bool diagnosis = args.Length > 0 && (args[0] == "--check-demo" || cacheDiagnosis || archiveDiagnosis || smokeUi);
        // Unknown/unsupported diagnostic-like switches must be rejected
        // headlessly, never forwarded to an older normal UI by accident.
        bool checkLike = args.Length > 0 && args[0].StartsWith("--check-", StringComparison.OrdinalIgnoreCase);
        try
        {
            Require(!extractOnly || args.Length == 1, "--extract-only does not accept other arguments.");
            // QA-only GUI follows the accepted native smoke command. Require
            // a dedicated test settings path before launching the native app.
            if (smokeUi)
            {
                Require(args.Length == 1, "--smoke-ui takes no additional arguments.");
                string data = Environment.GetEnvironmentVariable("CLIPFORGE_DATA");
                Require(!String.IsNullOrEmpty(data) && Path.IsPathRooted(data) &&
                    Path.GetFileName(Path.GetFullPath(data).TrimEnd(Path.DirectorySeparatorChar)).StartsWith("fraglight-r13-ui-smoke-", StringComparison.Ordinal),
                    "--smoke-ui requires a dedicated fraglight-r13-ui-smoke-* data directory.");
            }
            Require(!checkLike || diagnosis, "Unsupported portable diagnostic switch.");
            var manifest = ReadManifest();
            Require(!cacheDiagnosis || manifest.SupportsCacheCheck, "This release does not support --check-demo-cache.");
            Require(!archiveDiagnosis || manifest.SupportsArchiveBulkCheck, "This release does not support --check-archive-bulk.");
            string dir = Prepare(manifest);
            if (extractOnly) { Console.WriteLine(dir); return 0; }
            return Launch(dir, manifest, args, diagnosis);
        }
        catch (Exception e)
        {
            string message = "FragLight Portable: " + e.Message;
            if (extractOnly || diagnosis || checkLike) Console.Error.WriteLine(message);
            else MessageBox.Show(message, "FragLight Portable", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
    }
}
