#Requires -Version 7.6
# Offline bootstrap smoke test. This is a synthetic parent, not GUI admission.
# Windows additionally checks the pinned Linux-only producer refuses before
# either callback. Never answer an actual producer with write authority.
param([string] $PinDirectory = $env:AZD_GUI_TEST_ADOPTION_PIN_DIR)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src-tauri/src'
$utf8 = [Text.UTF8Encoding]::new($false, $true)
$limit = [TimeSpan]::FromSeconds(10)

function Invoke-Fixture([bool]$Synthetic) {
    $dir = [IO.Directory]::CreateTempSubdirectory()
    $child = $null
    try {
        $root = [IO.Directory]::CreateDirectory((Join-Path $dir.FullName 'project'))
        $folder = [IO.Directory]::CreateDirectory((Join-Path $root.FullName '.azure/fixture'))
        Copy-Item -LiteralPath (Join-Path $source 'adoption_worker.ps1') -Destination $dir.FullName
        if ($Synthetic) {
            $peer = @'
param($Decision, $ReadEvidence, $Recheck)
$evidence = & $ReadEvidence $Decision
if ($evidence.fixture -cne 'offline') { throw 'Missing evidence' }
if ((& $Recheck $Decision) -ne $false) { throw 'Expected refusal' }
@{ outcome = 'declined' }
'@
            [IO.File]::WriteAllText((Join-Path $dir.FullName 'Adopt-Application.Native.ps1'),$peer,$utf8)
        } else {
            if (-not $IsWindows -or -not $PinDirectory) { throw 'Windows refusal requires raw pinned assets.' }
            $before = (Get-Acl -LiteralPath $folder.FullName).Sddl
            $rust = Get-Content -Raw -LiteralPath (Join-Path $source 'application_ownership/adoption.rs')
            $pins = [regex]::Matches($rust, '"([A-Za-z0-9.-]+)",\s*(\d+),\s*"([a-f0-9]{64})"')
            if ($pins.Count -ne 4) { throw 'Missing explicit adoption pins' }
            foreach ($pin in $pins) {
                $name = $pin.Groups[1].Value
                $bytes = [IO.File]::ReadAllBytes((Join-Path $PinDirectory $name))
                if ($bytes.Length -ne [int]$pin.Groups[2].Value -or
                    [Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($bytes)) -cne $pin.Groups[3].Value) {
                    throw 'Producer pin mismatch'
                }
                [IO.File]::WriteAllBytes((Join-Path $dir.FullName $name),$bytes)
            }
        }
        $subscription = [guid]::NewGuid().ToString()
        $decision = @{
            projectRoot = $root.FullName
            environment = 'fixture'
            tenantId = [guid]::NewGuid().ToString()
            subscriptionId = $subscription
            operatorAccount = 'operator@example.invalid'
            workflowResourceId = "/subscriptions/$subscription/resourcegroups/rg/providers/microsoft.logic/workflows/example"
            hostname = 'example.logic.azure.com'
            workflowPrincipalId = [guid]::NewGuid().ToString()
            objectId = [guid]::NewGuid().ToString()
            clientId = [guid]::NewGuid().ToString()
            expiresAt = [datetime]::UtcNow.AddMinutes(2).ToString('o')
            approved = $true
            expectedStateSha256 = 'absent'
        }
        $request = ConvertTo-Json -Compress -InputObject $decision
        $hash = [Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($utf8.GetBytes($request)))
        $start = [Diagnostics.ProcessStartInfo]::new([Environment]::ProcessPath)
        $start.UseShellExecute = $false
        $start.WorkingDirectory = $dir.FullName
        $start.Environment.Clear()
        if ($IsWindows) { $start.Environment['SystemRoot'] = $env:SystemRoot }
        foreach ($key in 'HOME','USERPROFILE','TEMP','TMP','TMPDIR','XDG_CACHE_HOME','LOCALAPPDATA','APPDATA') {
            $start.Environment[$key] = $dir.FullName
        }
        $start.Environment['POWERSHELL_TELEMETRY_OPTOUT'] = '1'
        foreach ($arg in '-NoLogo','-NoProfile','-NonInteractive','-File','./adoption_worker.ps1') { $start.ArgumentList.Add($arg) }
        $start.RedirectStandardInput = $start.RedirectStandardOutput = $start.RedirectStandardError = $true
        $start.StandardInputEncoding = $start.StandardOutputEncoding = $utf8
        $child = [Diagnostics.Process]::Start($start)
        $child.StandardInput.NewLine = [char]10
        $binding = "$([guid]::NewGuid()) $([guid]::NewGuid()) $($child.Id) $hash"
        $child.StandardInput.WriteLine("$binding 1 init $request")
        if ($Synthetic) {
            foreach ($exchange in @(
                @{ tag = '2 readEvidence'; answer = '3 evidence {"fixture":"offline"}' }
                @{ tag = '4 recheck'; answer = '5 authority false' }
            )) {
                $line = $child.StandardOutput.ReadLineAsync().WaitAsync($limit).GetAwaiter().GetResult()
                if (-not $line.StartsWith("$binding $($exchange.tag) ",[StringComparison]::Ordinal)) { throw 'Unexpected callback' }
                $child.StandardInput.WriteLine("$binding $($exchange.answer)")
            }
        }
        $result = $child.StandardOutput.ReadLineAsync().WaitAsync($limit).GetAwaiter().GetResult()
        $expected = if ($Synthetic) { 'declined' } else { 'failedBeforeCommit' }
        if ($result -cne ($binding + ' 6 result {"outcome":"' + $expected + '"}')) { throw 'Unexpected result' }
        $child.StandardInput.Close()
        if (-not $child.WaitForExit(10000) -or $child.ExitCode -ne 0 -or $child.StandardOutput.Read() -ne -1) { throw 'Unclean exit' }
        if ($folder.GetFileSystemInfos().Length -ne 0) { throw 'Unexpected state' }
        if (-not $Synthetic -and (Get-Acl -LiteralPath $folder.FullName).Sddl -cne $before) { throw 'ACL changed' }
        "Bootstrap passed (synthetic=$Synthetic, outcome=$expected)"
    } finally {
        if ($child) {
            if (-not $child.HasExited) { $child.Kill($true); $child.WaitForExit() }
            $child.Dispose()
        }
        $dir.Delete($true)
    }
}

Invoke-Fixture $true
if ($IsWindows) { Invoke-Fixture $false }
