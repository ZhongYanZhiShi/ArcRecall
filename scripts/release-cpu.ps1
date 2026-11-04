# Only the child release process and its descendants are affected.
function Select-ReleaseCpuMask {
    param([object[]]$Cores, [long]$AllowedMask)
    if (!$Cores -or @($Cores | Where-Object { $_.Group -ne 0 -or $_.Index -ge 63 }).Count) { return 0L }
    $classes = @($Cores | Select-Object -ExpandProperty Efficiency -Unique | Sort-Object)
    if ($classes.Count -lt 2) { return 0L }
    [long]$mask = 0
    foreach ($core in $Cores) {
        if ($core.Efficiency -eq $classes[0]) { $mask = $mask -bor (1L -shl $core.Index) }
    }
    return ($mask -band $AllowedMask)
}

function Initialize-ReleaseCpu {
    $mode = $env:ARC_RELEASE_CPU
    if (!$mode) { $mode = 'auto' }
    if ($mode -notin @('auto', 'default', 'efficiency')) { throw 'ARC_RELEASE_CPU 必须是 auto、default 或 efficiency。' }
    if ($mode -eq 'default') { return }
    try {
        if ($mode -eq 'auto') {
            $name = (Get-CimInstance Win32_Processor -ErrorAction Stop | Select-Object -First 1).Name
            # Workaround validated on a 14900K; do not impose it on all machines.
            if ($name -notmatch 'Intel.*i[579]-(13|14)\d{3}K(?:F|S)?\b') { return }
        }
        if (-not ('ArcRecall.ReleaseCpuTopology' -as [type])) {
            Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
namespace ArcRecall {
  public class ReleaseCpuCore { public int Group; public int Index; public int Efficiency; }
  public static class ReleaseCpuTopology {
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool GetSystemCpuSetInformation(IntPtr p, uint size, out uint required, IntPtr process, uint flags);
    public static ReleaseCpuCore[] Read() {
      uint size;
      GetSystemCpuSetInformation(IntPtr.Zero, 0, out size, IntPtr.Zero, 0);
      if (size == 0) throw new InvalidOperationException("CPU topology unavailable");
      var p = Marshal.AllocHGlobal(checked((int)size));
      try {
        if (!GetSystemCpuSetInformation(p, size, out size, IntPtr.Zero, 0))
          throw new System.ComponentModel.Win32Exception();
        var cores = new List<ReleaseCpuCore>();
        for (int offset = 0; offset < size;) {
          var q = IntPtr.Add(p, offset);
          int length = Marshal.ReadInt32(q);
          if (length < 20 || length > size - offset) throw new InvalidOperationException("Invalid CPU topology");
          if (Marshal.ReadInt32(q, 4) == 0) cores.Add(new ReleaseCpuCore {
            Group = Marshal.ReadInt16(q, 12), Index = Marshal.ReadByte(q, 14), Efficiency = Marshal.ReadByte(q, 18)
          });
          offset += length;
        }
        return cores.ToArray();
      } finally { Marshal.FreeHGlobal(p); }
    }
  }
}
'@
        }
        $process = [System.Diagnostics.Process]::GetCurrentProcess()
        $mask = Select-ReleaseCpuMask -Cores ([ArcRecall.ReleaseCpuTopology]::Read()) -AllowedMask $process.ProcessorAffinity.ToInt64()
        if (!$mask) { throw '未找到当前进程可用的单组能效核心。' }
        $process.ProcessorAffinity = [IntPtr]$mask
        if (!$env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '4' }
        Write-Host ('发布构建使用能效核心（进程掩码 0x{0:X}），Cargo 并发 {1}。' -f $mask, $env:CARGO_BUILD_JOBS)
    } catch {
        if ($mode -eq 'efficiency') { throw }
        Write-Warning "无法自动选择发布核心，沿用原设置：$($_.Exception.Message)"
    }
}
