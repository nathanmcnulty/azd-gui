#Requires -Version 7.6
# Disposable branch supervisor. Only the two detached parents supply test inputs.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$guiCommit = 'fbc6152417aa429c7cf398ea117b8bea5275b60e'
$guiTree = '7391d971b29b4eaf1d106ed951c0ea5883f14369'
$guiHash = '11a79ff3ef03d5e4d03ca60bc8e3ca3502b681366caa3327d95ef79794986c71'
$pimCommit = '558036d82caa8d8fea9c41f151df7cdd0e039c47'
$pimTree = '652ecd86ccbfbb65c31246119f4f52a8acaaf539'
$pimHash = '2a64ece0acdf14114aedeabdf3cab062523c93dc3f95f431bf1e1201283b9b6c'
$pimSupervisor = 'e3ffbe376f38785ecef36d567ae38855c18c1be6'
$lockHash = '8d26d257b916edb43878ab47fb3e7005b808a3e4110c898677e4e4d5621d7a57'
$packages = [ordered]@{
    pwsh = '02fe458be20493fbdf43f61ea20610b811ee6c738ab1676c61b9cfcd1a33c860'
    cargo = 'bd6c2b719654a4e8320e6423cf01362972c893bc5f72f905d45847a537333fb9'
    rustc = '16600415241e4559f87a48761a63ed269d769ea8c44d3c019c9b8eabb3c5f80a'
    'rust-std' = 'af8f332cafe924b0bbdb4d44bf68190d218a35dcbb5beddfb9ef0cb7fda11087'
}
$cases = 'legacy','oversize','weak','redirect','abort','decline','create','replace'
$utf8 = [Text.UTF8Encoding]::new($false,$true)

function Get-Hash([byte[]]$Bytes) {
    [Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($Bytes))
}

function Get-Digest([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Invoke-LocalGit {
    & $git @args
    if ($LASTEXITCODE -ne 0) { throw 'Git verification failed.' }
}

function Assert-Source($Repo,$Commit,$Tree,$Count,$Hash) {
    if (-not $Commit.Equals((Invoke-LocalGit -C $Repo rev-parse HEAD)) -or
        -not $Tree.Equals((Invoke-LocalGit -C $Repo rev-parse 'HEAD^{tree}')) -or
        (Invoke-LocalGit -C $Repo status --porcelain --untracked-files=all --ignored)) {
        throw 'Unexpected checkout.'
    }
    $files = @(Invoke-LocalGit -C $Repo ls-tree -r --name-only HEAD)
    if ($files.Count -ne $Count) { throw 'Incomplete source inventory.' }
    # Hash the byte inventory in Git order, independently of filters and index flags.
    $manifest = [Text.StringBuilder]::new()
    foreach ($file in $files) {
        $path = Join-Path $Repo $file
        if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) { throw 'Redirected source.' }
        $locks.Add([IO.File]::Open($path,'Open','Read','Read'))
        $null = $manifest.Append("$(Get-Digest $path)  $file`n")
    }
    if (-not $Hash.Equals((Get-Hash $utf8.GetBytes($manifest.ToString())))) { throw 'Source byte drift.' }
}

function Assert-Inputs {
    Assert-Source $gui $guiCommit $guiTree 408 $guiHash
    Assert-Source $pim $pimCommit $pimTree 84 $pimHash
    if (-not $lockHash.Equals((Get-Digest "$crate/Cargo.lock"))) { throw 'Unexpected dependency lock.' }
}

function Get-VerifiedFile($Url,$Path,$Hash) {
    if ([IO.Path]::Exists($Path)) { throw 'Stale package.' }
    Invoke-WebRequest -Uri $Url -OutFile $Path -MaximumRedirection 5 -TimeoutSec 120
    if (-not $Hash.Equals((Get-Digest $Path))) { throw 'Unexpected package bytes.' }
}

function Expand-Tar($Path,$Destination,[int]$Strip) {
    & $tar -xzf $Path -C $Destination "--strip-components=$Strip"
    if ($LASTEXITCODE) { throw 'Archive extraction failed.' }
}

function Install-Tools {
    $zip = Join-Path $root 'pwsh.zip'
    Get-VerifiedFile 'https://github.com/PowerShell/PowerShell/releases/download/v7.6.6/PowerShell-7.6.6-win-x64.zip' $zip $packages.pwsh
    [IO.Compression.ZipFile]::ExtractToDirectory($zip,$runtime)
    $null = [IO.Directory]::CreateDirectory($rust)
    foreach ($part in 'rustc','rust-std','cargo') {
        $name = "$part-1.94.0-x86_64-pc-windows-msvc.tar.gz"
        $path = Join-Path $root $name
        Get-VerifiedFile "https://static.rust-lang.org/dist/2026-03-05/$name" $path $packages[$part]
        Expand-Tar $path $rust 2
    }
}

function Install-Crates {
    # Only this exact Cargo.lock v4 layout is accepted. No resolver or registry
    # client runs online. Verify all 65 archives before exposing them to Cargo.
    $vendor = Join-Path $root 'vendor'
    $null = [IO.Directory]::CreateDirectory($vendor)
    $null = [IO.Directory]::CreateDirectory($cargoHome)
    $pattern = '(?m)^name = "([a-zA-Z0-9_-]+)"\nversion = "([0-9a-z.+-]+)"\nsource = "registry\+https://github\.com/rust-lang/crates\.io-index"\nchecksum = "([0-9a-f]{64})"$'
    $entries = [regex]::Matches([IO.File]::ReadAllText("$crate/Cargo.lock"),$pattern)
    if ($entries.Count -ne 65) { throw 'Unexpected locked package list.' }
    foreach ($entry in $entries) {
        $name = $entry.Groups[1].Value
        $id = "$name-$($entry.Groups[2].Value)"
        $hash = $entry.Groups[3].Value
        $archive = Join-Path $root "$id.crate"
        Get-VerifiedFile "https://static.crates.io/crates/$name/$id.crate" $archive $hash
        Expand-Tar $archive $vendor 0
        [IO.File]::WriteAllText("$vendor/$id/.cargo-checksum.json",('{"files":{},"package":"' + $hash + '"}'))
    }
    $directory = $vendor.Replace('\','/')
    [IO.File]::WriteAllText("$cargoHome/config.toml",@"
[source.crates-io]
replace-with = "verified"
[source.verified]
directory = "$directory"
[net]
offline = true
"@)
}

function New-PrivateDirectory([string]$Path) {
    if (Test-Path -LiteralPath $Path) { throw 'Expected a new directory.' }
    $acl = [Security.AccessControl.DirectorySecurity]::new()
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true, $false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new(
        $sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))
    $null = [IO.FileSystemAclExtensions]::CreateDirectory($acl, $Path)
    $check = Get-Acl -LiteralPath $Path
    if ($check.GetOwner([Security.Principal.SecurityIdentifier]) -ne $sid -or
        -not $check.AreAccessRulesProtected -or $check.GetSecurityDescriptorSddlForm('Access') -cne
        $acl.GetSecurityDescriptorSddlForm('Access')) { throw 'Private directory ACL mismatch.' }
}

function Test-Host {
    if (-not $IsWindows -or -not [OperatingSystem]::IsWindowsVersionAtLeast(10,0,19041) -or
        [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64' -or
        [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64' -or
        -not [Security.Principal.WindowsPrincipal]::new($identity).IsInRole(
            [Security.Principal.WindowsBuiltInRole]::Administrator)) { throw 'Ineligible Windows token or host.' }
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($profileRoot))
    if ($drive.DriveType -ne 'Fixed' -or $drive.DriveFormat -cne 'NTFS' -or
        $profileRoot -cnotmatch '^[A-Z]:\\[A-Za-z0-9 ._()\\-]+$') { throw 'Unsupported profile path or drive.' }
    for ($p = [IO.DirectoryInfo]::new($profileRoot); $null -ne $p; $p = $p.Parent) {
        if (-not $p.Exists -or ($p.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Redirected profile.' }
    }
    New-PrivateDirectory $root
    # Test the existing owner capability on a disposable file, never change privileges.
    $file = Join-Path $root 'owner.txt'
    [IO.File]::WriteAllText($file,'probe')
    $acl = [Security.AccessControl.FileSecurity]::new()
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true,$false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid,'FullControl','Allow'))
    Set-Acl -LiteralPath $file -AclObject $acl
    $acl = Get-Acl -LiteralPath $file
    if ($acl.GetOwner([Security.Principal.SecurityIdentifier]) -ne $sid) { throw 'Unexpected initial owner.' }
    $access = $acl.GetSecurityDescriptorSddlForm('Access')
    $admin = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
    $acl.SetOwner($admin)
    Set-Acl -LiteralPath $file -AclObject $acl
    $after = Get-Acl -LiteralPath $file
    if ($after.GetOwner([Security.Principal.SecurityIdentifier]) -ne $admin -or
        $after.GetSecurityDescriptorSddlForm('Access') -cne $access) { throw 'Owner probe failed.' }
    [IO.File]::Delete($file)
    $link = Join-Path $root 'link'
    [IO.File]::WriteAllText($file,'probe')
    $null = [IO.File]::CreateSymbolicLink($link,$file)
    if (-not $file.Equals([IO.File]::ResolveLinkTarget($link,$true).FullName) -or
        -not 'probe'.Equals([IO.File]::ReadAllText($link))) { throw 'Symlink probe failed.' }
    [IO.File]::Delete($link)
    [IO.File]::Delete($file)
}

# The pinned launcher blocks on stdin until assigned to a kill-on-close job.
# A failed assignment never releases the child. Descendants inherit the job.
function Initialize-Containment {
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class HostJob {
    // Windows x64 JOBOBJECT_EXTENDED_LIMIT_INFORMATION and BASIC_ACCOUNTING_INFORMATION.
    [StructLayout(LayoutKind.Explicit, Size=144)]
    struct Limits { [FieldOffset(16)] public uint Flags; }
    [StructLayout(LayoutKind.Explicit, Size=48)]
    struct Accounting { [FieldOffset(40)] public uint Active; }
    [DllImport("kernel32.dll", EntryPoint="CreateJobObjectW")]
    static extern SafeFileHandle Create(IntPtr attributes, IntPtr name);
    [DllImport("kernel32.dll")]
    static extern bool SetInformationJobObject(SafeFileHandle job, int kind, ref Limits info, uint size);
    [DllImport("kernel32.dll")]
    static extern bool AssignProcessToJobObject(SafeFileHandle job, SafeProcessHandle process);
    [DllImport("kernel32.dll")]
    static extern bool QueryInformationJobObject(SafeFileHandle job, int kind, out Accounting info, uint size, IntPtr returned);
    // Only fixed labels and the numeric process exit code can cross into the log.
    // Never include command lines, paths, exception messages or compiler text.
    public static string Status { get; private set; } = "setup";
    public static string Category(byte[] bytes, int count) {
        if (count == 0) return "silent";
        var text = System.Text.Encoding.UTF8.GetString(bytes, 0, count);
        if (text.Contains("unexpected argument") || text.Contains("unknown option")) return "arguments";
        if (text.Contains("linker `link.exe` not found")) return "missing-msvc-linker";
        if (text.Contains("LNK1104")) return "msvc-open-input";
        if (text.Contains("LNK") || text.Contains("linking with")) return "link";
        if (text.Contains("checksum")) return "checksum";
        if (text.Contains("lock file") || text.Contains("lockfile")) return "lockfile";
        if (text.Contains("no matching package") || text.Contains("failed to load source") ||
            text.Contains("failed to get") || text.Contains("--offline")) return "dependency";
        if (text.Contains("manifest")) return "manifest";
        if (text.Contains("Access is denied") || text.Contains("os error 5)")) return "access-denied";
        if (text.Contains("os error 32)")) return "sharing";
        if (text.Contains("could not execute process") || text.Contains("never executed")) return "spawn";
        if (text.Contains("error[E")) return "rust-compile";
        if (text.Contains("could not compile")) return "compile";
        if (text.Contains("warning:")) return "warning";
        return "other";
    }
    [DllImport("kernel32.dll")]
    static extern bool TerminateJobObject(SafeFileHandle job, uint exitCode);
    private static bool WaitForEmpty(Func<uint> activeCount, TimeSpan grace) {
        var elapsed = Stopwatch.StartNew();
        while (activeCount() != 0) {
            if (elapsed.Elapsed >= grace)
                return false;
            System.Threading.Thread.Sleep(25);
        }
        return true;
    }
    public static string NativeCategory(byte[] stdout, int count, byte[] stderr, int errors) {
        var text = System.Text.Encoding.UTF8.GetString(stdout, 0, count);
        var error = System.Text.Encoding.UTF8.GetString(stderr, 0, errors);
        int passed = 0;
        foreach (var expected in new[] { "legacy", "oversize", "weak", "redirect", "abort", "decline", "create", "replace" }) {
            if (!text.Contains(expected + " passed"))
                break;
            passed++;
        }
        var panic = System.Text.RegularExpressions.Regex.Match(error,
            @"panicked at (?:[^\r\n]*[\\/])?(native\.rs|handles\.rs|pins\.rs|proof\.rs):([0-9]{1,4}):[0-9]{1,4}");
        var location = panic.Success ? " panic=" + panic.Groups[1].Value + ":" + panic.Groups[2].Value : "";
        return "case-prefix=" + passed + " stderr=" + (errors == 0 ? "silent" : "present") + location;
    }
    public static byte[] Run(ProcessStartInfo start, int seconds, bool build) {
        if (IntPtr.Size != 8) throw new PlatformNotSupportedException();
        Status = "job-create";
        using var job = Create(IntPtr.Zero, IntPtr.Zero);
        var limits = new Limits { Flags = 0x2000 }; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        if (job.IsInvalid || !SetInformationJobObject(job, 9, ref limits, 144)) throw new IOException();
        Status = "launcher-start";
        using var child = Process.Start(start);
        Status = "job-assign";
        if (!AssignProcessToJobObject(job, child.SafeHandle)) {
            child.Kill(true);
            throw new IOException();
        }
        Status = "pipes";
        var bytes = new byte[8193];
        var diagnostic = new byte[16384];
        var output = child.StandardOutput.BaseStream.ReadAtLeastAsync(bytes, bytes.Length, false).AsTask();
        var error = child.StandardError.BaseStream.ReadAtLeastAsync(diagnostic, diagnostic.Length, false).AsTask();
        child.StandardInput.WriteLine("start");
        child.StandardInput.Close();
        Status = "timeout";
        if (!child.WaitForExit(seconds * 1000)) {
            if (error.IsCompletedSuccessfully && error.Result == diagnostic.Length)
                Status = "timeout stderr-limit";
            throw new IOException();
        }
        // Process exit and the job's active count can become observable at different times.
        // Keep the job alive and require a confirmed zero count before reading results.
        uint ActiveCount() {
            Status = $"exit={child.ExitCode} job-query";
            if (!QueryInformationJobObject(job, 1, out var info, 48, IntPtr.Zero)) throw new IOException();
            Status = $"exit={child.ExitCode} active-descendant";
            return info.Active;
        }

        if (!WaitForEmpty(ActiveCount, TimeSpan.FromSeconds(3))) {
            // Only a completed build may retire residual processes in its unnamed
            // private job. Native test execution still rejects any active child.
            if (!build || child.ExitCode != 0) throw new IOException();
            Status = "build-output-before-cleanup";
            if (!output.Wait(3000) || !error.Wait(3000) || output.Result != 0 || error.Result != 0)
                throw new IOException();
            Status = "build-job-cleanup";
            if (!TerminateJobObject(job, 1) || !WaitForEmpty(ActiveCount, TimeSpan.FromSeconds(3)))
                throw new IOException();
        }
        Status = $"exit={child.ExitCode} pipe-read";
        if (!output.Wait(3000) || !error.Wait(3000)) throw new IOException();
        Status = build
            ? $"exit={child.ExitCode} stderr={Category(diagnostic, error.Result)}"
            : $"exit={child.ExitCode} {NativeCategory(bytes, output.Result, diagnostic, error.Result)}";
        if (child.ExitCode != 0 || error.Result != 0) throw new IOException();
        Status = "stdout-limit";
        if (output.Result == bytes.Length) throw new IOException();
        Status = "return";
        return bytes[..output.Result];
    }
}
'@
}

function Invoke-Contained([string]$Program,[string[]]$Arguments,[int]$Seconds) {
    $start = [Diagnostics.ProcessStartInfo]::new($pwsh)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $crate
    $start.RedirectStandardInput = $true
    $start.StandardInputEncoding = $utf8
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $start.Environment.Clear()
    foreach ($name in 'SystemRoot','windir','USERPROFILE','LOCALAPPDATA','APPDATA','ProgramFiles',
        'ProgramFiles(x86)','ProgramW6432','ProgramData','ComSpec','PATHEXT','PROCESSOR_ARCHITECTURE') {
        $start.Environment[$name] = [Environment]::GetEnvironmentVariable($name)
    }
    foreach ($name in 'TMP','TEMP','TMPDIR') { $start.Environment[$name] = $scratch }
    $start.Environment['PATH'] = "$rust\bin;$runtime;$(Split-Path $git);$env:SystemRoot\System32;$env:SystemRoot"
    $start.Environment['PSModulePath'] = "$runtime\Modules"
    $start.Environment['GIT_CONFIG_NOSYSTEM'] = '1'
    $start.Environment['GIT_CONFIG_GLOBAL'] = 'NUL'
    $start.Environment['GIT_OPTIONAL_LOCKS'] = '0'
    $start.Environment['GIT_TERMINAL_PROMPT'] = '0'
    $start.Environment['POWERSHELL_TELEMETRY_OPTOUT'] = '1'
    $start.Environment['POWERSHELL_UPDATECHECK'] = 'Off'
    $start.Environment['CARGO_HOME'] = $cargoHome
    $start.Environment['CARGO_TARGET_DIR'] = $target
    $start.Environment['RUSTC'] = "$rust\bin\rustc.exe"
    $start.Environment['PROOF_PIM'] = $pim
    $start.Environment['PROOF_PWSH'] = $pwsh
    $start.Environment['PROOF_GIT'] = $git
    $start.Environment['PROGRAM_PATH'] = $Program
    $start.Environment['PROGRAM_ARGS'] = ConvertTo-Json -InputObject $Arguments -Compress

    # Forward bytes unchanged. Never echo child output to the workflow log.
    $launcher = @'
$ErrorActionPreference = 'Stop'
if ([Console]::ReadLine() -cne 'start' -or $PSVersionTable.PSVersion.ToString() -cne '7.6.6' -or
    -not $env:PROOF_PWSH.Equals([Environment]::ProcessPath) -or
    -not $env:PROOF_GIT.Equals((Get-Command git).Source) -or
    [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64') { exit 1 }
$start = [Diagnostics.ProcessStartInfo]::new($env:PROGRAM_PATH)
$start.UseShellExecute = $false
$start.RedirectStandardOutput = $true
$start.RedirectStandardError = $true
foreach ($item in (ConvertFrom-Json -InputObject $env:PROGRAM_ARGS)) { $start.ArgumentList.Add($item) }
$child = [Diagnostics.Process]::Start($start)
$out = $child.StandardOutput.BaseStream.CopyToAsync([Console]::OpenStandardOutput())
$err = $child.StandardError.BaseStream.CopyToAsync([Console]::OpenStandardError())
$child.WaitForExit()
[Threading.Tasks.Task]::WaitAll([Threading.Tasks.Task[]]@($out,$err))
exit $child.ExitCode
'@
    foreach ($arg in '-NoLogo','-NoProfile','-NonInteractive','-Command',$launcher) { $start.ArgumentList.Add($arg) }
    return ,([HostJob]::Run($start,$Seconds,$Program.Equals("$rust\bin\cargo.exe")))
}

function Get-CheckedResult([byte[]]$Bytes) {
    # Rust 1.94 pretty format, single test thread. Its first marker shares
    # the parent line. Match the entire transcript including the final newline.
    if (-not $Bytes -or $Bytes.Length -gt 8192) { throw 'Missing or excessive test output.' }
    $markers = ($cases | ForEach-Object { "$_ passed" }) -join "`n"
    $header = "`nrunning 1 test`ntest native::offline_windows_host ... $markers`nok`n`n"
    $summary = 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in '
    $pattern = '\A' + [regex]::Escape($header + $summary) + '(?:0|[1-9][0-9]{0,2})\.[0-9]{2}s\n\n\z'
    $text = $utf8.GetString($Bytes)
    if ($text.Contains("`r")) {
        if ($text.Replace("`r`n",'').IndexOfAny([char[]]"`r`n") -ge 0) { throw 'Mixed line endings.' }
        $text = $text.Replace("`r`n","`n")
    }
    if (-not [regex]::IsMatch($text,$pattern)) { throw 'Unexpected test transcript.' }
    [ordered]@{
        parent = 'native::offline_windows_host'
        passed = 1
        failed = 0
        skipped = 0
        filtered = 7
        passedCases = $cases
        stdoutSha256 = Get-Hash $Bytes
        stderrSha256 = Get-Hash ([byte[]]@())
    }
}

function Initialize-Sources {
    $env:GIT_CONFIG_NOSYSTEM = '1'
    $env:GIT_CONFIG_GLOBAL = 'NUL'
    $env:GIT_OPTIONAL_LOCKS = '0'
    $env:GIT_TERMINAL_PROMPT = '0'
    Invoke-LocalGit clone --quiet --no-checkout --no-tags --no-local -- $env:GITHUB_WORKSPACE $gui
    Invoke-LocalGit -C $gui remote remove origin
    Invoke-LocalGit -C $gui config core.autocrlf false
    Invoke-LocalGit -C $gui checkout --quiet --detach $guiCommit

    # Anonymous public read. Require both the published supervisor and its sole parent.
    Invoke-LocalGit init --quiet $pim
    Invoke-LocalGit -C $pim config core.autocrlf false
    Invoke-LocalGit -C $pim -c credential.helper= -c http.sslBackend=schannel fetch --quiet --no-tags --depth=2 https://github.com/nathanmcnulty/azd-pim.git refs/heads/codex/pim-windows-558036d
    if (-not $pimSupervisor.Equals((Invoke-LocalGit -C $pim rev-parse FETCH_HEAD)) -or
        -not $pimCommit.Equals((Invoke-LocalGit -C $pim show -s --format=%P FETCH_HEAD))) { throw 'Unexpected public source.' }
    Invoke-LocalGit -C $pim checkout --quiet --detach $pimCommit
    Assert-Inputs
}

function Protect-Binary($Path,$Hash) {
    $locks.Add([IO.File]::Open($Path,'Open','Read','Read'))
    if (-not $Hash.Equals((Get-Digest $Path))) { throw 'Unexpected executable.' }
}

# Disposable runner entry
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$sid = $identity.User
$profileRoot = [Environment]::GetFolderPath('UserProfile')
$root = Join-Path $profileRoot ('gui-' + [guid]::NewGuid().ToString('N'))
$gui = Join-Path $root 'gui'
$pim = Join-Path $root 'pim'
$crate = Join-Path $gui 'tools\windows-host-proof'
$runtime = Join-Path $root 'ps'
$pwsh = Join-Path $runtime 'pwsh.exe'
$rust = Join-Path $root 'rust'
$cargoHome = Join-Path $root 'cargo'
$target = Join-Path $root 'target'
$git = Join-Path $env:ProgramFiles 'Git\cmd\git.exe'
$tar = Join-Path $env:SystemRoot 'System32\tar.exe'
$path = Join-Path $env:RUNNER_TEMP 'gui-host-evidence.json'
$locks = [Collections.Generic.List[IO.FileStream]]::new()
$stage = 'runner preflight'
try {
    if ([IO.Path]::Exists($path)) { throw 'Stale evidence.' }
    Test-Host
    Initialize-Containment
    $stage = 'detached sources'
    Initialize-Sources
    $stage = 'pinned tools'
    Install-Tools
    Protect-Binary $pwsh 'bfb46af89433268872ddb43d1ca7a3f433452ee91ed356a9786940f90118e285'
    Protect-Binary "$rust\bin\cargo.exe" 'cbfdfc04b61ba49d184c6d3996502a00391d570cb5cb71a00faeb8c0ce12a4c9'
    Protect-Binary "$rust\bin\rustc.exe" '6a0699e427ee9c1492ef1c9ea967d035dc4660e92c7fe32f2c6a1038116700e5'
    $stage = 'locked dependencies'
    Install-Crates
    $stage = 'build scratch'
    $scratch = Join-Path $root 'build'
    New-PrivateDirectory $scratch
    $stage = 'offline test build'
    $build = Invoke-Contained "$rust\bin\cargo.exe" @('test','--lib','--locked','--offline','--quiet','--no-run') 300
    $stage = 'unexpected build stdout'
    if ($build.Length) { throw 'Unexpected build output.' }
    $stage = 'test binary inventory'
    $files = @(Get-ChildItem -LiteralPath "$target\debug\deps" -File -Filter 'gui_windows_host_proof-*.exe')
    if ($files.Count -ne 1 -or $files[0].Name -cnotmatch '\Agui_windows_host_proof-[a-f0-9]{16}\.exe\z' -or
        ($files[0].Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Ambiguous test binary.' }
    $stage = 'test binary protection'
    $exe = $files[0].FullName
    $binaryHash = Get-Digest $exe
    Protect-Binary $exe $binaryHash
    $stage = 'post-build source verification'
    Assert-Inputs
    $stage = 'native scratch'
    $scratch = Join-Path $root 'qualification'
    New-PrivateDirectory $scratch
    $stage = 'isolated native parent'
    $transcript = Invoke-Contained $exe @('--ignored','--exact','native::offline_windows_host',
        '--nocapture','--color','never','--test-threads=1','--format','pretty') 300
    $stage = 'transcript and final source checks'
    $result = Get-CheckedResult $transcript
    Assert-Inputs
    $stage = 'sanitized receipt'
    $report = [ordered]@{
        scope = 'offline-windows-gui-host-fixture'
        supervisor = $env:GITHUB_SHA
        run = $env:GITHUB_RUN_ID
        attempt = 1
        utc = [DateTimeOffset]::UtcNow.ToString('o')
        gui = @{ commit=$guiCommit; tree=$guiTree; inventorySha256=$guiHash; files=408 }
        pim = @{ commit=$pimCommit; tree=$pimTree; inventorySha256=$pimHash; files=84; supervisor=$pimSupervisor }
        os = [Environment]::OSVersion.Version.ToString()
        architecture = 'X64'
        storage = 'Fixed NTFS'
        ownerProbe = 'verified'
        symbolicLink = 'verified'
        powershell = '7.6.6'
        rust = '1.94.0-x86_64-pc-windows-msvc'
        packageSha256 = $packages
        cargoLockSha256 = $lockHash
        crates = 65
        binarySha256 = $binaryHash
        result = $result
    }
    $bytes = $utf8.GetBytes(($report | ConvertTo-Json -Depth 6))
    $stream = [IO.File]::Open($path,'CreateNew','Write','None')
    try { $stream.Write($bytes,0,$bytes.Length) } finally { $stream.Dispose() }
    Write-Host 'Verified one native parent and eight offline GUI fixture cases.'
} catch {
    if ($stage -cin @('offline test build','isolated native parent')) { $stage += " ($([HostJob]::Status))" }
    throw "Windows GUI qualification failed during $stage. No qualification granted."
} finally {
    foreach ($stream in $locks) { $stream.Dispose() }
    $identity.Dispose()
}
