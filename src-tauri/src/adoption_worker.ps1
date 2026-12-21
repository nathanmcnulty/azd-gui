#Requires -Version 7.6
# Single invocation. The parent owns both callbacks and every credential.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$WarningPreference = $ProgressPreference = $InformationPreference = 'SilentlyContinue'
$PSModuleAutoLoadingPreference = 'None'
$env:PSModulePath = ''
$env:PATH = ''
try {
    if ($PSVersionTable.PSEdition -cne 'Core') { exit 1 }
    foreach ($name in 'Utility','Management') {
        Import-Module ([IO.Path]::Combine($PSHOME,"Microsoft.PowerShell.Commands.$name.dll")) -Scope Local
    }
    $utf8 = [Text.UTF8Encoding]::new($false,$true)
    [Console]::InputEncoding = [Console]::OutputEncoding = $utf8

    function Read-Frame {
        $line = [Text.StringBuilder]::new()
        while ($line.Length -lt 65536) {
            $ch = [Console]::In.Read()
            if ($ch -lt 0) { throw 'EOF' }
            if ($ch -eq 10) {
                $text = $line.ToString()
                if ($utf8.GetByteCount($text) -ge 65536) { throw 'Limit' }
                return $text
            }
            $null = $line.Append([char]$ch)
        }
        throw 'Limit'
    }

    function Send-Frame($tag, $payload) {
        $json = ConvertTo-Json -InputObject $payload -Depth 12 -Compress
        $line = "$binding $tag $json"
        if ($utf8.GetByteCount($line) -ge 65536) { throw 'Limit' }
        [Console]::Out.Write($line + [char]10)
        [Console]::Out.Flush()
    }

    function Invoke-Owner($snapshot, $tag, $reply) {
        $pairs = [Collections.Generic.List[object]]::new()
        foreach ($key in $snapshot.psbase.Keys) {
            $pairs.Add(@($key,$snapshot[$key]))
        }
        Send-Frame $tag $pairs
        $line = Read-Frame
        $prefix = "$binding $reply "
        if (-not $line.StartsWith($prefix,[StringComparison]::Ordinal)) { throw 'Binding' }
        return ConvertFrom-Json -InputObject $line.Substring($prefix.Length) -DateKind String -Depth 12 -NoEnumerate
    }

    $parts = (Read-Frame).Split(' ', 7)
    if ($parts.Count -ne 7 -or $parts[2] -cne "$PID" -or $parts[4] -cne '1' -or $parts[5] -cne 'init' -or
        $parts[3] -cne [Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($utf8.GetBytes($parts[6])))) {
        exit 1
    }
    $binding = $parts[0..3] -join ' '
    $request = ConvertFrom-Json -InputObject $parts[6] -AsHashtable -DateKind String -Depth 4
    $read = { param($snapshot) Invoke-Owner $snapshot '2 readEvidence' '3 evidence' }
    $check = { param($snapshot) Invoke-Owner $snapshot '4 recheck' '5 authority' }
    $result = & ([IO.Path]::Combine($PSScriptRoot,'Adopt-Application.Native.ps1')) -Decision $request -ReadEvidence $read -Recheck $check
    if ($result -isnot [Collections.IDictionary]) { exit 1 }
    Send-Frame '6 result' $result
    exit 0
} catch {
    exit 1
}
