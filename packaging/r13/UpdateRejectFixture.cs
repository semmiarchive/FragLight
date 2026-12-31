// Harmless test native: submits a deliberately wrong-repository request.
// This never stages a candidate, commits an update, or starts a game.
using System;
using System.Diagnostics;
using System.IO;
using System.Text;
using System.Threading;
internal static class UpdateRejectFixture
{
    public static int Main(string[] args)
    {
        try
        {
            if(args.Length!=1)return 2;
            string action=Environment.GetEnvironmentVariable("FRAGLIGHT_SELF_UPDATE_REQUEST");
            string nonce=Environment.GetEnvironmentVariable("FRAGLIGHT_SELF_UPDATE_NONCE");
            string outer=Environment.GetEnvironmentVariable("FRAGLIGHT_SELF_UPDATE_EXE");
            int pid=Int32.Parse(Environment.GetEnvironmentVariable("FRAGLIGHT_SELF_UPDATE_PARENT_PID"));
            using(var parent=Process.GetProcessById(pid))if(!String.Equals(parent.MainModule.FileName,outer,StringComparison.OrdinalIgnoreCase))return 3;
            string packet="FRAGLIGHT-UPDATE-V1\nnonce\t"+nonce+"\nrepo\tother/NotFragLight\ntag\tv0.32.2-R12\nasset\tFragLight.Custom.ReShade.0.32.2-R12.exe\nsha256\t"+new string('a',64)+"\nsize\t4096\npath\tC:\\not-a-candidate.exe\n";
            string temp=Path.Combine(Path.GetDirectoryName(action),"request.tmp");
            using(var f=new FileStream(temp,FileMode.CreateNew,FileAccess.Write,FileShare.None)){byte[] b=new UTF8Encoding(false).GetBytes(packet);f.Write(b,0,b.Length);f.Flush(true);}File.Move(temp,action);
            string ack=Path.Combine(Path.GetDirectoryName(action),"ack.tsv");
            var timer=Stopwatch.StartNew();while(!File.Exists(ack)&&timer.Elapsed<TimeSpan.FromSeconds(15))Thread.Sleep(100);
            if(!File.Exists(ack))return 4;
            string result=File.ReadAllText(ack);if(!result.StartsWith("ERROR\t"+nonce+"\tIncorrect update repository."))return 5;
            if(File.Exists(Path.Combine(Path.GetDirectoryName(action),"commit.tsv"))||File.Exists(Path.Combine(Path.GetDirectoryName(action),"candidate.exe")))return 6;
            File.WriteAllText(args[0],"PASS: live wrapper identity, nonce, exact repo rejection; no staged candidate or commit.",new UTF8Encoding(false));return 0;
        }catch{return 9;}
    }
}
