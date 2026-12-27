#Requires -Version 7.6
param(
    [Parameter(Mandatory)][string] $Source,
    [Parameter(Mandatory)][string] $From,
    [Parameter(Mandatory)][string] $To,
    [switch] $Apply
)
$ErrorActionPreference = 'Stop'
Get-ChildItem Env: | Where-Object { $_.Name -match '^(GIT_|GCM_)' } | Remove-Item
$env:GIT_CONFIG_NOSYSTEM = '1'
$env:GIT_CONFIG_GLOBAL = if ($IsWindows) { 'NUL' } else { '/dev/null' }
$env:GIT_TERMINAL_PROMPT = '0'
$env:GIT_ALLOW_PROTOCOL = 'file'
& (Join-Path $Source 'scripts/Update-Solution.ps1') -Source $Source -From $From -To $To -Apply:$Apply
