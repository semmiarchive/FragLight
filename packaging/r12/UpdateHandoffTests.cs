// Offline guard tests. These never create an install packet, replace an EXE,
// download an asset, start a game, or invoke the update helper's install path.
using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;

internal static class UpdateHandoffTests
{
    private static Type Owner = typeof(PortableLauncher);
    private static int Count;
    private static object Call(string method, params object[] arguments)
    {
        return Owner.GetMethod(method, BindingFlags.NonPublic | BindingFlags.Static).Invoke(null, arguments);
    }
    private static void Good(bool yes, string name)
    {
        if (!yes) throw new Exception(name);
        Count++;
    }
    private static void Reject(string name, Action fn)
    {
        try { fn(); } catch (TargetInvocationException) { Count++; return; }
        throw new Exception("Unexpectedly accepted " + name);
    }
    private static object New(string name)
    {
        return Activator.CreateInstance(Owner.GetNestedType(name, BindingFlags.NonPublic), true);
    }
    private static void Set(object o, string field, object value)
    {
        o.GetType().GetField(field, BindingFlags.Instance | BindingFlags.Public).SetValue(o, value);
    }
    public static int Main(string[] args)
    {
        Good((Version)Call("ParseReleaseTag", "v0.32.3-R13") == new Version(0,32,3,13), "Version parser");
        foreach (var tag in new[]{"0.32.2-R12", "v00.32.2-R12", "v0.32.2-R0", "v0.32.3-R13-extra", "v0.32.3-R13\t", "v0.32.2-R012"})
            Reject("invalid tag", () => Call("ParseReleaseTag", tag));
        Good((string)Call("LocalAbsolute", @"\\?\C:\Users\Fixture\Desktop\FragLight.exe") == @"C:\Users\Fixture\Desktop\FragLight.exe", "Local canonical path");
        foreach (var path in new[]{@"..\x.exe", @"C:\Users\..\x.exe", @"\\server\share\x.exe", @"\\?\UNC\server\share\x.exe", @"C:\x.exe:stream", @"C:\x.\a.exe", @"C:\CON\a.exe", "C:\\bad\tname\\x.exe"})
            Reject("invalid local path", () => Call("LocalAbsolute", path));
        var manifest = New("Manifest"); Set(manifest, "Version", "0.32.2-R12");
        var pending = New("PendingUpdate"); Set(pending, "Tag", "v0.32.3-R13"); Set(pending, "Sha256", new string('a',64)); Set(pending, "Size", 8192L);
        Call("ValidateRelease", pending, manifest); Good(true, "New release");
        Set(pending,"Tag","v0.32.2-R12"); Reject("same release",()=>Call("ValidateRelease",pending,manifest));
        Set(pending,"Tag","v0.32.1-R11"); Reject("old release",()=>Call("ValidateRelease",pending,manifest));
        Set(pending,"Tag","v0.32.3-R13"); Set(pending,"Sha256","bad"); Reject("bad hash",()=>Call("ValidateRelease",pending,manifest));
        Set(pending,"Sha256",new string('a',64));Set(pending,"Size",(long)513*1024*1024); Reject("oversize",()=>Call("ValidateRelease",pending,manifest));
        Good((int)Call("ParentProcessId") == Int32.Parse(args[0]), "Actual OS parent PID");
        Console.WriteLine("R12 local update handoff guard tests: " + Count + " PASS (no replacement or launch)"); return 0;
    }
}
