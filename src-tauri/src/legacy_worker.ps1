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

    # Validate before projection. ConvertFrom-Json alone folds duplicate keys.
    function Assert-Unique($node) {
        if ($node.ValueKind -eq 'Object') {
            $names = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
            foreach ($property in $node.EnumerateObject()) {
                if (-not $names.Add($property.Name)) { throw 'Duplicate field' }
                Assert-Unique $property.Value
            }
        } elseif ($node.ValueKind -eq 'Array') {
            foreach ($item in $node.EnumerateArray()) { Assert-Unique $item }
        }
    }
    function Read-Payload([string]$text) {
        $options = [Text.Json.JsonDocumentOptions]::new()
        $options.MaxDepth = 12
        $doc = [Text.Json.JsonDocument]::Parse($text, $options)
        try { Assert-Unique $doc.RootElement } finally { $doc.Dispose() }
        return ConvertFrom-Json -InputObject $text -AsHashtable -DateKind String -Depth 12 -NoEnumerate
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
        return Read-Payload $line.Substring($prefix.Length)
    }

    $parts = (Read-Frame).Split(' ', 7)
    if ($parts.Count -ne 7 -or $parts[2] -cne "$PID" -or $parts[4] -cne '1' -or $parts[5] -cne 'init' -or
        $parts[3] -cne [Convert]::ToHexStringLower([Security.Cryptography.SHA256]::HashData($utf8.GetBytes($parts[6])))) {
        exit 1
    }
    $binding = $parts[0..3] -join ' '
    $decision = Read-Payload $parts[6]
    if ($decision.approved -isnot [bool] -or -not $decision.approved -or $decision.expectedStateSha256 -cne 'absent') { exit 1 }
    $read = { param($snapshot) Invoke-Owner $snapshot '2 readEvidence' '3 evidence' }
    $guard = { param($snapshot) Invoke-Owner $snapshot '4 recheck' '5 authority' }
    $result = & ([IO.Path]::Combine($PSScriptRoot,'Adopt-Application.Native.ps1')) -LegacyMigration Commit -Decision $decision -ReadEvidence $read -Recheck $guard
    if ($result -isnot [Collections.IDictionary]) { exit 1 }
    Send-Frame '6 result' $result
    exit 0
} catch {
    exit 1
}
