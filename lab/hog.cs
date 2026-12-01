// Lab load generator, compiled by cat.ps1 into C:\autoheal-lab\autoheal-lab-hog.exe (windowless).
//   hog cpu <minutes>          busy-loops one thread per logical CPU
//   hog mem <minutes> <MB>     keeps <MB> of incompressible memory resident
//   hog lock <minutes> <file>  holds <file> open with no sharing
// Always exits by itself after <minutes>, so a forgotten restore can't leave the fault active for long.
using System;
using System.Collections.Generic;
using System.Threading;

public static class Hog {
    public static void Main(string[] a) {
        DateTime end = DateTime.UtcNow.AddMinutes(int.Parse(a[1]));
        if (a[0] == "lock") {   // hog lock <minutes> <file>: holds a printer's port file so the spooler can't write the job
            using (var f = new System.IO.FileStream(a[2], System.IO.FileMode.Open, System.IO.FileAccess.Read, System.IO.FileShare.None))
                while (DateTime.UtcNow < end) Thread.Sleep(1000);
            return;
        }
        if (a[0] == "cpu") {
            for (int i = 0; i < Environment.ProcessorCount; i++)
                new Thread(() => { while (DateTime.UtcNow < end) { } }) { IsBackground = true }.Start();
            while (DateTime.UtcNow < end) Thread.Sleep(1000);
            return;
        }
        // Random content: Windows memory compression would otherwise shrink zero/constant pages to nothing.
        var tpl = new byte[1 << 20]; new Random(42).NextBytes(tpl);
        var blocks = new List<byte[]>();
        for (long i = 0; i < long.Parse(a[2]); i++) { var b = new byte[1 << 20]; Buffer.BlockCopy(tpl, 0, b, 0, b.Length); blocks.Add(b); }
        // Touch every page regularly so the memory manager keeps it in the working set instead of paging it out.
        while (DateTime.UtcNow < end) {
            foreach (var b in blocks) for (int j = 0; j < b.Length; j += 4096) b[j]++;
            Thread.Sleep(2000);
        }
    }
}
