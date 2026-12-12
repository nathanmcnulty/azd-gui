#Requires -Version 7.6
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Pim,
    [ValidatePattern('^[a-f0-9]{32}$')] [string] $Run,
    [switch] $VerifyOnly
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.ToString() -cne '7.6.6') { throw 'Expected PowerShell 7.6.6.' }
function GitOutput([string[]] $Arguments) {
    & git -C $Pim @Arguments
    if ($LASTEXITCODE) { throw 'Git verification failed.' }
}
$pins = Get-Content -Raw -LiteralPath "$PSScriptRoot/fixture.json" | ConvertFrom-Json -AsHashtable
if (-not [IO.Path]::IsPathFullyQualified($Pim) -or
    (GitOutput @('rev-parse','HEAD')) -cne $pins.commit -or
    (GitOutput @('rev-parse','HEAD^{tree}')) -cne $pins.tree -or
    (GitOutput @('status','--porcelain','--untracked-files=all'))) {
    throw 'Expected clean reviewed PIM fixture.'
}
$raw = @{}
foreach ($file in $pins.sha256.Keys) {
    $bytes = [IO.File]::ReadAllBytes([IO.Path]::Combine($Pim,$file))
    if ([Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($bytes)) -cne $pins.sha256[$file]) {
        throw "Fixture byte drift in $file"
    }
    $raw[[IO.Path]::GetFileName($file)] = $bytes
}
$utf8 = [Text.UTF8Encoding]::new($false,$true)
$worker = [IO.File]::ReadAllBytes("$PSScriptRoot/../../src-tauri/src/adoption_worker.ps1")
if ([Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($worker)) -cne
    'ce08514d6f9c3a55d250bd6f7228bc1a882842ab0bc0288f2ffe5e4d53a13ac1') { throw 'Worker drift.' }
$bootstrap = [IO.File]::ReadAllText("$PSScriptRoot/Start-Worker.ps1")
$common = $utf8.GetString($raw['AzdPim.Common.psm1']) + [Environment]::NewLine + $utf8.GetString($raw['FixtureAdapter.ps1'])
foreach ($source in $bootstrap,$common,$utf8.GetString($worker)) {
    $errors = $null
    $null = [Management.Automation.Language.Parser]::ParseInput($source,[ref]$null,[ref]$errors)
    if ($errors.Count) { throw $errors[0] }
}
Add-Type -TypeDefinition $utf8.GetString($raw['AzdPim.WindowsCheckpoint.cs']) -CompilerOptions '/define:AZDPIM_WINDOWS_OFFLINE'
[AzdPim.WindowsCheckpoint]::CheckLayouts()
if ($VerifyOnly) { return }
if (-not $Run -or -not $IsWindows -or -not [OperatingSystem]::IsWindowsVersionAtLeast(10,0,19041) -or
    [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64' -or
    [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64' -or
    $null -ne $env:AZD_PIM_STATE_PATH) { throw 'Unsupported fixture host.' }
$scratch = [IO.Path]::TrimEndingDirectorySeparator([IO.Path]::GetTempPath())
foreach ($name in 'TMP','TEMP','TMPDIR') {
    if (-not $scratch.Equals([Environment]::GetEnvironmentVariable($name))) {
        throw 'TMP, TEMP and TMPDIR must be the same canonical path without a trailing separator.'
    }
}
$gui = [IO.Path]::GetFullPath("$PSScriptRoot/../..")
if ($scratch -eq $gui -or $scratch -eq $Pim -or $scratch.StartsWith($gui + '\',[StringComparison]::OrdinalIgnoreCase) -or
    $scratch -cnotmatch '^[A-Z]:\\' -or $scratch.StartsWith($Pim + '\',[StringComparison]::OrdinalIgnoreCase)) {
    throw 'Use local scratch outside the checkout.'
}
$drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($scratch))
if ($drive.DriveType -ne 'Fixed' -or $drive.DriveFormat -cne 'NTFS') {
    throw 'Qualification requires fixed local NTFS.'
}
for ($parent = [IO.DirectoryInfo]::new($scratch); $null -ne $parent; $parent = $parent.Parent) {
    if (-not $parent.Exists -or ($parent.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Missing or redirected scratch path.'
    }
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
try {
    $sid = $identity.User
    $admin = [Security.Principal.WindowsPrincipal]::new($identity).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $admin) { throw 'Owner test needs a disposable runner already permitted to assign the local Administrators SID.' }
    $acl = Get-Acl -LiteralPath $scratch
    $rules = $acl.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier])
    if (-not $acl.AreAccessRulesProtected -or $acl.GetOwner([Security.Principal.SecurityIdentifier]) -ne $identity.User -or
        $rules.Count -ne 1 -or $rules[0].IdentityReference -ne $identity.User -or
        $rules[0].AccessControlType -ne 'Allow' -or $rules[0].FileSystemRights -ne 'FullControl' -or
        $rules[0].PropagationFlags -ne 'None' -or [int]$rules[0].InheritanceFlags -ne 3) {
        throw 'Expected a private user-owned scratch directory with one protected inheritable full-control rule.'
    }
} finally { $identity.Dispose() }

$null = [AzdPim.WindowsCheckpoint]::Probe($scratch)
$base = Join-Path $scratch $Run
if ([IO.Path]::Exists($base)) { throw 'Scratch collision.' }
$null = New-Item -ItemType Directory -Path $base
foreach ($name in 'Adopt-Application.Native.ps1','AzdPim.Optional.psm1','AzdPim.WindowsCheckpoint.cs') {
    [IO.File]::WriteAllBytes("$base/$name",$raw[$name])
}
[IO.File]::WriteAllText("$base/AzdPim.Common.psm1",$common)
[IO.File]::WriteAllBytes("$base/worker.ps1",$worker)
[IO.File]::WriteAllText("$base/start.ps1",$bootstrap)

function Protect($item) {
    $acl = if ($item -is [IO.DirectoryInfo]) {
        [Security.AccessControl.DirectorySecurity]::new()
    } else { [Security.AccessControl.FileSecurity]::new() }
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true,$false)
    $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid,'FullControl','Allow'))
    [IO.FileSystemAclExtensions]::SetAccessControl($item,$acl)
}
$prior = '{"schemaVersion":"1.1","tenantId":"11111111-1111-4111-8111-111111111111","contexts":{"saved":{}},"conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{}}'
foreach ($case in 'create','replace','decline','abort','legacy','oversize','weak','redirect') {
    $root = Join-Path $base $case
    $folder = "$root\.azure\dev"
    foreach ($path in $root,"$root\.azure",$folder) {
        Protect ([IO.Directory]::CreateDirectory($path))
    }
    $state = "$folder\azd-pim-state.json"
    if ($case -eq 'redirect') {
        $null = [IO.File]::CreateSymbolicLink($state,"$base\replace\.azure\dev\azd-pim-state.json")
        continue
    }
    if ($case -ne 'create') {
        $length = switch ($case) { legacy { 6295552 } oversize { 6295553 } default { 1048576 } }
        [IO.File]::WriteAllText($state,$prior.PadRight($length))
        if ($case -eq 'weak') {
            # Deliberately wrong access mask, without any additional principal.
            $weak = [Security.AccessControl.FileSecurity]::new()
            $weak.SetOwner($sid)
            $weak.SetAccessRuleProtection($true,$false)
            $weak.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid,'Read','Allow'))
            [IO.FileSystemAclExtensions]::SetAccessControl([IO.FileInfo]::new($state),$weak)
            continue
        }
        Protect ([IO.FileInfo]::new($state))
        if ($case -in 'legacy','oversize') { continue }
    }
    # Check ancestor policy and the exact private NTFS chain before handing off.
    $lease = [AzdPim.WindowsCheckpoint]::OpenStandalone($root,'dev',$false)
    try { $null = $lease.Read() } finally { $lease.Dispose() }
}
[Console]::Write($sid.Value)
